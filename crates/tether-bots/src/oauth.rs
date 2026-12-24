//! 单用户 OAuth 桥。配对表单和授权码只存在于当前监听器，令牌仅保存摘要。
use crate::{
    mcp::{BearerValidator, McpServerOptions},
    BotConfig, BotError, SecretStore,
};
use axum::{
    extract::{FromRequest, Query, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Form, Json, Router,
};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use url::Url;

pub(crate) const ACCOUNT: &str = "gemini.oauth_state";
const ACCESS_SECONDS: u64 = 3600;
const REFRESH_SECONDS: u64 = 90 * 86400;
const METADATA: &str = "/.well-known/oauth-protected-resource/mcp";
const COOKIE: &str = "__Host-tether-csrf";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn random() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| INTERNAL)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn digest(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(value.as_bytes()))
}

fn matches_digest(value: &str, hash: &str) -> bool {
    digest(value).as_bytes().ct_eq(hash.as_bytes()).into()
}

#[derive(Clone, Copy)]
struct Error(StatusCode, &'static str);
const INVALID: Error = Error(StatusCode::BAD_REQUEST, "invalid_request");
const INVALID_CLIENT: Error = Error(StatusCode::UNAUTHORIZED, "invalid_client");
const INVALID_GRANT: Error = Error(StatusCode::BAD_REQUEST, "invalid_grant");
const DENIED: Error = Error(StatusCode::FORBIDDEN, "access_denied");
const INTERNAL: Error = Error(StatusCode::INTERNAL_SERVER_ERROR, "server_error");

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

#[derive(Deserialize, Serialize, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum AuthMethod {
    None,
    #[default]
    ClientSecretBasic,
    ClientSecretPost,
}

#[derive(Deserialize, Serialize, Clone)]
struct Registration {
    redirect_uris: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_method: AuthMethod,
}

#[derive(Serialize, Deserialize, Clone)]
struct Client {
    id: String,
    secret_hash: Option<String>,
    registration: Registration,
}

#[derive(Serialize, Deserialize, Clone)]
struct Grant {
    client_id: String,
    expires: u64,
    #[serde(default)]
    family: String,
}

enum Update {
    Reply(Value),
    Revoked(String),
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Saved {
    binding: String,
    clients: Vec<Client>,
    access: HashMap<String, Grant>,
    refresh: HashMap<String, Grant>,
    // 已轮换的公共客户端刷新令牌摘要 → 同一次授权的令牌族。
    #[serde(default)]
    rotated: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Authorization {
    client_id: String,
    redirect_uri: Option<String>,
    response_type: String,
    code_challenge_method: String,
    code_challenge: String,
    state: Option<String>,
    resource: Option<String>,
}

struct Pending {
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    state: Option<String>,
    expires: u64,
}

#[derive(Default)]
struct Session {
    saved: Saved,
    forms: HashMap<String, Pending>,
    codes: HashMap<String, Pending>,
}

pub(crate) struct OAuth {
    issuer: String,
    resource: String,
    passcode_hash: String,
    static_client: Option<(String, String)>,
    store: Arc<dyn SecretStore>,
    subscriptions: Arc<crate::mcp_events::SubscriptionStore>,
    binding: tokio_util::sync::CancellationToken,
    session: Mutex<Option<Session>>,
}

impl OAuth {
    pub(crate) async fn open(
        config: &BotConfig,
        resource: &Url,
        store: Arc<dyn SecretStore>,
    ) -> Result<Arc<Self>, BotError> {
        let passcode = config
            .secret("auth_passcode")
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| BotError::InvalidConfig("缺少 OAuth 授权配对口令".into()))?;
        let static_client = match (
            config
                .text("oauth_client_id")
                .map(str::trim)
                .filter(|id| !id.is_empty()),
            config.secret("oauth_client_secret"),
        ) {
            (Some(id), Some(secret)) => Some((id.to_owned(), digest(secret))),
            (None, None) => None,
            _ => {
                return Err(BotError::InvalidConfig(
                    "OAuth 静态客户端 ID 和密钥须同时配置".into(),
                ))
            }
        };
        let issuer = resource.origin().ascii_serialization();
        let passcode_hash = digest(passcode);
        let binding = digest(&json!([issuer, passcode_hash, static_client]).to_string());
        let secrets = store.clone();
        let saved = tokio::task::spawn_blocking(move || {
            if let Some(raw) = secrets.get(ACCOUNT)? {
                if let Ok(saved) = serde_json::from_str::<Saved>(&raw) {
                    if saved.binding == binding {
                        return Ok(saved);
                    }
                }
                // 损坏或与当前入口、凭据不符的绑定不可恢复。
                secrets.delete(ACCOUNT)?;
            }
            Ok::<_, BotError>(Saved {
                binding,
                ..Saved::default()
            })
        })
        .await
        .map_err(|_| BotError::SecretStorage("读取 OAuth 状态失败".into()))??;
        Ok(Arc::new(Self {
            issuer,
            resource: resource.to_string(),
            passcode_hash,
            static_client,
            store,
            subscriptions: config.subscriptions.clone(),
            binding: config.binding.clone(),
            session: Mutex::new(Some(Session {
                saved,
                ..Session::default()
            })),
        }))
    }

    pub(crate) fn revoke(&self) {
        *self.session.lock().unwrap() = None;
    }

    pub(crate) fn mount(self: Arc<Self>, options: &mut McpServerOptions) {
        let current = self.clone();
        options.principal_validator = Arc::new(move |p| {
            !current.binding.is_cancelled()
                && current.session.lock().unwrap().as_ref().is_some_and(|s| {
                    s.saved
                        .refresh
                        .values()
                        .chain(s.saved.access.values())
                        .any(|g| {
                            g.expires > now()
                                && !g.family.is_empty()
                                && digest(&g.family) == p.principal_id
                        })
                })
        });
        let oauth = self.clone();
        let bot_id = options.bot_id.clone();
        options.bearer_validator = Some(BearerValidator {
            challenge: format!("Bearer resource_metadata=\"{}{METADATA}\"", self.issuer)
                .parse()
                .expect("规范化 HTTPS Origin 可用于 HTTP 响应头"),
            validate: Arc::new(move |token| {
                oauth
                    .session
                    .lock()
                    .unwrap()
                    .as_ref()
                    .and_then(|s| s.saved.access.get(&digest(token)))
                    .filter(|grant| grant.expires > now() && !oauth.binding.is_cancelled())
                    .map(|grant| crate::mcp_events::SubscriptionPrincipal {
                        bot_id: bot_id.clone(),
                        principal_id: if grant.family.is_empty() {
                            String::new()
                        } else {
                            digest(&grant.family)
                        },
                    })
            }),
        });
        options.extra_routes = Some(
            Router::new()
                .route(
                    "/.well-known/oauth-protected-resource",
                    get(protected_resource),
                )
                .route(METADATA, get(protected_resource))
                .route(
                    "/.well-known/oauth-authorization-server",
                    get(authorization_server),
                )
                .route("/oauth/register", post(register))
                .route("/oauth/authorize", get(authorize).post(approve))
                .route("/oauth/token", post(token))
                .layer(middleware::from_fn(
                    |request: Request, next: Next| async move {
                        let basic = request
                            .headers()
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|v| {
                                v.split_ascii_whitespace()
                                    .next()
                                    .is_some_and(|scheme| scheme.eq_ignore_ascii_case("Basic"))
                            });
                        let mut response = next.run(request).await;
                        if basic && response.status() == StatusCode::UNAUTHORIZED {
                            response.headers_mut().insert(
                                header::WWW_AUTHENTICATE,
                                header::HeaderValue::from_static(r#"Basic realm="tether-oauth""#),
                            );
                        }
                        response
                            .headers_mut()
                            .insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
                        response.headers_mut().insert(
                            header::CACHE_CONTROL,
                            header::HeaderValue::from_static("no-store"),
                        );
                        response
                    },
                ))
                .with_state(self),
        );
    }

    // 串行处理注册与令牌轮换，Keychain 写入成功后才对外发布新状态。
    async fn update(
        self: Arc<Self>,
        change: impl FnOnce(&mut Saved, &mut HashMap<String, Pending>) -> Result<Update, Error>
            + Send
            + 'static,
    ) -> Result<Json<Value>, Error> {
        tokio::task::spawn_blocking(move || {
            let mut guard = self.session.lock().unwrap();
            let session = guard.as_mut().ok_or(DENIED)?;
            let mut saved = session.saved.clone();
            let time = now();
            saved.access.retain(|_, grant| grant.expires > time);
            saved.refresh.retain(|_, grant| grant.expires > time);
            let update = change(&mut saved, &mut session.codes)?;
            // 仅在令牌族仍可续期时保留该族的重放记录。
            let active: HashSet<_> = saved.refresh.values().map(|g| &g.family).collect();
            saved.rotated.retain(|_, family| active.contains(family));
            let data = serde_json::to_string(&saved).map_err(|_| INTERNAL)?;
            self.store.set(ACCOUNT, &data).map_err(|_| INTERNAL)?;
            session.saved = saved;
            // 重放拒绝也必须提交撤销，避免重启后恢复已泄露的授权。
            match update {
                Update::Reply(reply) => Ok(Json(reply)),
                Update::Revoked(principal) => {
                    drop(guard);
                    self.subscriptions
                        .revoke_principal("gemini", &principal)
                        .map_err(|_| INTERNAL)?;
                    Err(INVALID_GRANT)
                }
            }
        })
        .await
        .map_err(|_| INTERNAL)?
    }
}

async fn protected_resource(State(oauth): State<Arc<OAuth>>) -> Json<Value> {
    Json(json!({
        "resource": oauth.resource,
        "authorization_servers": [oauth.issuer],
        "bearer_methods_supported": ["header"],
    }))
}

async fn authorization_server(State(oauth): State<Arc<OAuth>>) -> Json<Value> {
    Json(json!({
        "issuer": oauth.issuer,
        "authorization_endpoint": format!("{}/oauth/authorize", oauth.issuer),
        "token_endpoint": format!("{}/oauth/token", oauth.issuer),
        "registration_endpoint": format!("{}/oauth/register", oauth.issuer),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
    }))
}

fn allowed_redirect(uri: &str) -> bool {
    let Ok(url) = Url::parse(uri) else {
        return false;
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !uri.starts_with(&format!("{}://{}", url.scheme(), url.authority()))
    {
        return false;
    }
    match (url.scheme(), url.host_str()) {
        ("http", Some("127.0.0.1" | "localhost")) => url.port().is_some_and(|port| port != 0),
        ("https", Some(host)) if url.port().is_none() => {
            if host == "vertexaisearch.cloud.google.com" {
                return url.path() == "/oauth-redirect";
            }
            host == "oauth-redirect.googleusercontent.com"
                || host
                    .strip_prefix("oauth-redirect-")
                    .and_then(|s| s.strip_suffix(".googleusercontent.com"))
                    .is_some_and(|label| {
                        !label.is_empty()
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
        }
        _ => false,
    }
}

async fn register(
    State(oauth): State<Arc<OAuth>>,
    request: Request,
) -> Result<impl IntoResponse, Error> {
    let Json(registration) = Json::<Registration>::from_request(request, &())
        .await
        .map_err(|_| Error(StatusCode::BAD_REQUEST, "invalid_client_metadata"))?;
    if registration.redirect_uris.is_empty()
        || !registration
            .redirect_uris
            .iter()
            .all(|uri| allowed_redirect(uri))
    {
        return Err(Error(StatusCode::BAD_REQUEST, "invalid_redirect_uri"));
    }
    let result = oauth
        .update(move |saved, _| {
            // 公开注册入口限制未绑定客户端占用，不挤掉仍有授权的客户端。
            if saved.clients.len() >= 32 {
                let index = saved
                    .clients
                    .iter()
                    .position(|client| {
                        !saved
                            .refresh
                            .values()
                            .chain(saved.access.values())
                            .any(|g| g.client_id == client.id)
                    })
                    .ok_or(Error(
                        StatusCode::TOO_MANY_REQUESTS,
                        "temporarily_unavailable",
                    ))?;
                saved.clients.remove(index);
            }
            let id = random()?;
            let mut response = json!({
                "client_id": id,
                "redirect_uris": registration.redirect_uris,
                "token_endpoint_auth_method": registration.token_endpoint_auth_method,
                "grant_types": ["authorization_code", "refresh_token"],
                "response_types": ["code"],
            });
            let secret_hash = if registration.token_endpoint_auth_method == AuthMethod::None {
                None
            } else {
                let secret = random()?;
                response["client_secret"] = json!(secret);
                response["client_secret_expires_at"] = json!(0);
                Some(digest(&secret))
            };
            saved.clients.push(Client {
                id,
                secret_hash,
                registration,
            });
            Ok(Update::Reply(response))
        })
        .await?;
    Ok((StatusCode::CREATED, result))
}

async fn authorize(
    State(oauth): State<Arc<OAuth>>,
    Query(request): Query<Authorization>,
) -> Result<impl IntoResponse, Error> {
    if request.response_type != "code"
        || request.code_challenge_method != "S256"
        || request.code_challenge.len() != 43
        || URL_SAFE_NO_PAD.decode(&request.code_challenge).is_err()
        || request
            .resource
            .as_ref()
            .is_some_and(|r| r != &oauth.resource)
    {
        return Err(INVALID);
    }
    let mut session = oauth.session.lock().unwrap();
    let session = session.as_mut().ok_or(DENIED)?;
    let redirect_uri = if oauth
        .static_client
        .as_ref()
        .is_some_and(|(id, _)| id == &request.client_id)
    {
        request
            .redirect_uri
            .filter(|uri| allowed_redirect(uri))
            .ok_or(INVALID)?
    } else {
        let client = session
            .saved
            .clients
            .iter()
            .find(|c| c.id == request.client_id)
            .ok_or(INVALID)?;
        let registered = &client.registration.redirect_uris;
        match (request.redirect_uri, registered.as_slice()) {
            (Some(uri), _) if registered.contains(&uri) => uri,
            (None, [only]) => only.clone(),
            _ => return Err(INVALID),
        }
    };
    let time = now();
    session.forms.retain(|_, form| form.expires > time);
    if session.forms.len() >= 128 {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "temporarily_unavailable",
        ));
    }
    let csrf = random()?;
    let destination = redirect_uri
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    session.forms.insert(
        csrf.clone(),
        Pending {
            client_id: request.client_id,
            redirect_uri,
            code_challenge: request.code_challenge,
            state: request.state,
            expires: time + 300,
        },
    );
    Ok((
        [
            (
                header::SET_COOKIE,
                format!("{COOKIE}={csrf}; Secure; HttpOnly; Path=/; SameSite=Lax; Max-Age=300"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; frame-ancestors 'none'; base-uri 'none'".into(),
            ),
            (header::REFERRER_POLICY, "no-referrer".into()),
        ],
        Html(format!(
            r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Tether 授权</title><main><h1>授权访问本机 Tether</h1>
<p>授权后，客户端可查询会话、启动任务、发送指令和取消请求。请确认这是你发起的配对。</p>
<p>回调地址 <code>{destination}</code></p>
<form method="post" action="/oauth/authorize">
<input type="hidden" name="csrf_token" value="{csrf}">
<label>OAuth 授权配对口令 <input type="password" name="auth_passcode" autocomplete="off" required></label>
<button type="submit">确认授权</button></form></main></html>"#
        )),
    ))
}

#[derive(Deserialize)]
struct Approval {
    csrf_token: String,
    auth_passcode: String,
}

async fn approve(
    State(oauth): State<Arc<OAuth>>,
    headers: HeaderMap,
    request: Request,
) -> Result<impl IntoResponse, Error> {
    let Form(form) = Form::<Approval>::from_request(request, &())
        .await
        .map_err(|_| INVALID)?;
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|cookies| {
            cookies
                .split(';')
                .filter_map(|c| c.trim().split_once('='))
                .find(|(key, _)| *key == COOKIE)
        });
    if cookie.map(|(_, token)| token) != Some(form.csrf_token.as_str()) {
        return Err(DENIED);
    }
    let mut session = oauth.session.lock().unwrap();
    let session = session.as_mut().ok_or(DENIED)?;
    let mut pending = session.forms.remove(&form.csrf_token).ok_or(DENIED)?;
    let time = now();
    if pending.expires <= time || !matches_digest(&form.auth_passcode, &oauth.passcode_hash) {
        return Err(DENIED);
    }
    let mut redirect = Url::parse(&pending.redirect_uri).map_err(|_| INVALID)?;
    let code = random()?;
    redirect.query_pairs_mut().append_pair("code", &code);
    if let Some(state) = pending.state.take() {
        redirect.query_pairs_mut().append_pair("state", &state);
    }
    session.codes.retain(|_, code| code.expires > time);
    pending.expires = time + 60;
    session.codes.insert(code, pending);
    Ok((
        StatusCode::FOUND,
        [(header::LOCATION, redirect.to_string())],
    ))
}

#[derive(Deserialize)]
struct TokenRequest {
    grant_type: String,
    client_id: Option<String>,
    client_secret: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

async fn token(State(oauth): State<Arc<OAuth>>, request: Request) -> Result<Json<Value>, Error> {
    let basic = request.headers().get(header::AUTHORIZATION).cloned();
    let body = if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap()
                .trim()
                .eq_ignore_ascii_case("application/json")
        }) {
        Json::<TokenRequest>::from_request(request, &())
            .await
            .map_err(|_| INVALID)?
            .0
    } else {
        Form::<TokenRequest>::from_request(request, &())
            .await
            .map_err(|_| INVALID)?
            .0
    };
    if body.resource.as_ref().is_some_and(|r| r != &oauth.resource) {
        return Err(Error(StatusCode::BAD_REQUEST, "invalid_target"));
    }
    let (client_id, secret, method) = if let Some(header) = basic {
        let (_, encoded) = header
            .to_str()
            .ok()
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Basic"))
            .ok_or(INVALID_CLIENT)?;
        let bytes = STANDARD.decode(encoded).map_err(|_| INVALID_CLIENT)?;
        let (id, secret) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|value| value.split_once(':'))
            .ok_or(INVALID_CLIENT)?;
        // OAuth Basic 的两段凭据分别使用 application/x-www-form-urlencoded 编码。
        let decode = |value: &str| {
            let encoded = format!("v={value}");
            let mut pairs = url::form_urlencoded::parse(encoded.as_bytes());
            let (_, decoded) = pairs.next().ok_or(INVALID_CLIENT)?;
            if pairs.next().is_some() {
                return Err(INVALID_CLIENT);
            }
            Ok(decoded.into_owned())
        };
        let id = decode(id)?;
        if body.client_secret.is_some() || body.client_id.is_some_and(|other| other != id) {
            return Err(INVALID_CLIENT);
        }
        (id, Some(decode(secret)?), AuthMethod::ClientSecretBasic)
    } else {
        let method = if body.client_secret.is_some() {
            AuthMethod::ClientSecretPost
        } else {
            AuthMethod::None
        };
        (
            body.client_id.ok_or(INVALID_CLIENT)?,
            body.client_secret,
            method,
        )
    };
    let static_client = oauth.static_client.clone();
    oauth
        .update(move |saved, codes| {
            let expected = if let Some((_, hash)) =
                static_client.as_ref().filter(|(id, _)| id == &client_id)
            {
                Some(hash)
            } else {
                let client = saved
                    .clients
                    .iter()
                    .find(|c| c.id == client_id)
                    .ok_or(INVALID_CLIENT)?;
                if client.registration.token_endpoint_auth_method != method {
                    return Err(INVALID_CLIENT);
                }
                client.secret_hash.as_ref()
            };
            match (expected, secret) {
                (Some(hash), Some(value)) if matches_digest(&value, hash) => (),
                (None, None) => (),
                _ => return Err(INVALID_CLIENT),
            }
            let time = now();
            let (refresh, family) = match body.grant_type.as_str() {
                "authorization_code" => {
                    let pending = codes
                        .remove(&body.code.ok_or(INVALID_GRANT)?)
                        .ok_or(INVALID_GRANT)?;
                    let verifier = body.code_verifier.ok_or(INVALID_GRANT)?;
                    if pending.expires <= time
                        || pending.client_id != client_id
                        || body
                            .redirect_uri
                            .is_some_and(|uri| uri != pending.redirect_uri)
                        || !(43..=128).contains(&verifier.len())
                        || !verifier
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
                        || !matches_digest(&verifier, &pending.code_challenge)
                    {
                        return Err(INVALID_GRANT);
                    }
                    (random()?, random()?)
                }
                "refresh_token" => {
                    let refresh = body.refresh_token.ok_or(INVALID_GRANT)?;
                    let key = digest(&refresh);
                    if let Some(family) = saved.rotated.get(&key) {
                        if !saved
                            .refresh
                            .values()
                            .any(|g| &g.family == family && g.client_id == client_id)
                        {
                            return Err(INVALID_GRANT);
                        }
                        saved.access.retain(|_, g| &g.family != family);
                        saved.refresh.retain(|_, g| &g.family != family);
                        return Ok(Update::Revoked(digest(family)));
                    }
                    let grant = saved
                        .refresh
                        .remove(&key)
                        .filter(|g| g.client_id == client_id && g.expires > time)
                        .ok_or(INVALID_GRANT)?;
                    let family = if grant.family.is_empty() {
                        // 升级前保存的刷新令牌首次续期时分配独立令牌族。
                        random()?
                    } else {
                        grant.family
                    };
                    if method == AuthMethod::None {
                        saved.rotated.insert(key, family.clone());
                        (random()?, family)
                    } else {
                        // 机密客户端通过密钥认证，保留原刷新令牌以支持丢包重试。
                        (refresh, family)
                    }
                }
                _ => return Err(Error(StatusCode::BAD_REQUEST, "unsupported_grant_type")),
            };
            let access = random()?;
            saved.access.insert(
                digest(&access),
                Grant {
                    client_id: client_id.clone(),
                    family: family.clone(),
                    expires: time + ACCESS_SECONDS,
                },
            );
            saved.refresh.insert(
                digest(&refresh),
                Grant {
                    client_id,
                    family,
                    expires: time + REFRESH_SECONDS,
                },
            );
            Ok(Update::Reply(json!({
                "access_token": access,
                "token_type": "Bearer",
                "expires_in": ACCESS_SECONDS,
                "refresh_token": refresh,
            })))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricts_redirects_to_google_and_test_loopback() {
        for uri in [
            "https://oauth-redirect.googleusercontent.com/r/example",
            "https://oauth-redirect-123.googleusercontent.com/r/example",
            "https://vertexaisearch.cloud.google.com/oauth-redirect",
            "http://localhost:3000/callback",
            "http://127.0.0.1:4000/",
        ] {
            assert!(allowed_redirect(uri), "{uri}");
        }
        for uri in [
            "https://oauth-redirect.googleusercontent.com.evil.example/callback",
            "https://oauth-redirect-a.b.googleusercontent.com/",
            "https://oauth-redirect-.googleusercontent.com/",
            "https://oauth-redirect.googleusercontent.com:8443/",
            "https://example.com@oauth-redirect.googleusercontent.com/",
            "https://vertexaisearch.cloud.google.com/oauth-redirect/extra",
            "http://oauth-redirect.googleusercontent.com/",
            "http://localhost/callback",
            "http://localhost:3000/callback#fragment",
            "http://127.0.0.2:3000/",
            "http://127.1:3000/",
            "http://2130706433:3000/",
        ] {
            assert!(!allowed_redirect(uri), "{uri}");
        }
    }
}
