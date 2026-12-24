use super::*;
use crate::{
    mcp::tests::TestClient, oauth::ACCOUNT, BotConnectionState, BotManager, MemorySecretStore,
};
use reqwest::{header, redirect::Policy, Client, RequestBuilder, StatusCode};
use serde_json::{json, Value};
use std::{fs, path::Path, time::Duration};
use tether_core::SqliteStore;
use tokio::time::timeout;

const ISSUER: &str = "https://mcp.example.com";
const REDIRECT: &str = "https://oauth-redirect-123.googleusercontent.com/r/test?app=1";
const PASSCODE: &str = "synthetic-pairing-passcode";
const WAIT: Duration = Duration::from_secs(5);
// RFC 7636 附录 B，使用独立于实现的测试向量。
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

fn manager(dir: &Path, store: Arc<MemorySecretStore>) -> BotManager {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let adapter: Arc<dyn BotAdapter> = Arc::new(GeminiBotAdapter::new(runtime, store.clone()));
    BotManager::open(dir.join("bots.json"), store, [adapter]).unwrap()
}

fn configure(manager: &BotManager) {
    for (field, value) in [
        ("public_base_url", "https://mcp.example.com/mcp/"),
        ("auth_passcode", PASSCODE),
    ] {
        manager
            .set_config_value("gemini", field, Some(BotConfigValue::Text(value.into())))
            .unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn supervises_gemini_tunnel_and_cleans_descendants() {
    let dir = tempfile::tempdir().unwrap();
    let manager = manager(dir.path(), Arc::default());
    configure(&manager);
    crate::grok::tests::check_tunnel(
        &manager,
        dir.path(),
        "gemini",
        " · 公网 MCP https://mcp.example.com/mcp",
    )
    .await;
}

struct Browser {
    http: Client,
    base: String,
}

impl Browser {
    async fn connect(manager: &BotManager) -> Self {
        manager.connect("gemini").await.unwrap();
        let status = manager.statuses().pop().unwrap();
        assert_eq!(status.state, BotConnectionState::LocalReady);
        let detail = status.detail.unwrap();
        let base = detail
            .strip_prefix("本地 MCP 已监听 ")
            .unwrap()
            .strip_suffix("/mcp · 公网 MCP https://mcp.example.com/mcp")
            .unwrap();
        Self {
            http: Client::builder()
                .no_proxy()
                .timeout(WAIT)
                .redirect(Policy::none())
                .build()
                .unwrap(),
            base: base.to_owned(),
        }
    }

    fn mcp(&self, token: Option<&str>) -> RequestBuilder {
        TestClient::new(format!("{}/mcp", self.base), token)
            .initialization()
            .header(header::HOST, "mcp.example.com")
    }

    fn authorize(&self, id: &str, state: &str) -> RequestBuilder {
        self.http
            .get(format!("{}/oauth/authorize", self.base))
            .query(&[
                ("client_id", id),
                ("state", state),
                ("response_type", "code"),
                ("code_challenge_method", "S256"),
                ("code_challenge", CHALLENGE),
            ])
    }

    async fn approval(&self, id: &str, state: &str, passcode: &str) -> RequestBuilder {
        let page = self
            .authorize(id, state)
            .query(&[("redirect_uri", REDIRECT)])
            .send()
            .await
            .unwrap();
        assert_eq!(page.status(), StatusCode::OK);
        let cookie = page.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let html = page.text().await.unwrap();
        let csrf = html
            .split_once("name=\"csrf_token\" value=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        self.http
            .post(format!("{}/oauth/authorize", self.base))
            .header(header::COOKIE, cookie)
            .form(&[("csrf_token", csrf), ("auth_passcode", passcode)])
    }

    async fn code(&self, id: &str) -> String {
        let state = "x+&=?".repeat(600);
        let approval = self.approval(id, &state, PASSCODE).await;
        let response = approval.try_clone().unwrap().send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(
            approval.send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let url = Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["state"], state);
        assert_eq!(query["app"], "1");
        query["code"].to_string()
    }

    fn token(&self) -> RequestBuilder {
        self.http.post(format!("{}/oauth/token", self.base))
    }

    async fn public_refresh(&self, id: &str, refresh: &str) -> reqwest::Response {
        self.token()
            .json(&json!({
                "grant_type": "refresh_token", "client_id": id, "refresh_token": refresh,
            }))
            .send()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn discovery_public_pkce_rotation_restart_and_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemorySecretStore::default());
    let first = manager(dir.path(), store.clone());
    configure(&first);
    let browser = Browser::connect(&first).await;
    for token in [None, Some("wrong")] {
        let response = browser.mcp(token).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers()[header::WWW_AUTHENTICATE],
            format!(
                "Bearer resource_metadata=\"{ISSUER}/.well-known/oauth-protected-resource/mcp\""
            )
        );
    }
    for suffix in ["", "/mcp"] {
        let resource: Value = browser
            .http
            .get(format!(
                "{}/.well-known/oauth-protected-resource{suffix}",
                browser.base
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            resource,
            json!({
                "resource":format!("{ISSUER}/mcp"), "authorization_servers":[ISSUER], "bearer_methods_supported":["header"],
            })
        );
    }
    let metadata: Value = browser
        .http
        .get(format!(
            "{}/.well-known/oauth-authorization-server",
            browser.base
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(metadata["issuer"], ISSUER);
    assert_eq!(metadata["token_endpoint"], format!("{ISSUER}/oauth/token"));
    assert_eq!(
        metadata["code_challenge_methods_supported"],
        json!(["S256"])
    );
    let register = || {
        browser
            .http
            .post(format!("{}/oauth/register", browser.base))
    };
    let bad = register()
        .json(&json!({"redirect_uris":[REDIRECT, "https://evil.example/"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let registered = register()
        .json(&json!({"redirect_uris":[REDIRECT], "token_endpoint_auth_method":"none"}))
        .send()
        .await
        .unwrap();
    assert_eq!(registered.status(), StatusCode::CREATED);
    let registered: Value = registered.json().await.unwrap();
    assert!(registered.get("client_secret").is_none());
    let id = registered["client_id"].as_str().unwrap();
    assert_eq!(
        browser
            .authorize(id, "")
            .query(&[("redirect_uri", "http://localhost:3000/")])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        browser
            .approval(id, "", "wrong")
            .await
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let exchange = |code: &str, verifier: &str| {
        browser.token().form(&[
            ("grant_type", "authorization_code"),
            ("client_id", id),
            ("redirect_uri", REDIRECT),
            ("code", code),
            ("code_verifier", verifier),
        ])
    };
    let bad_code = browser.code(id).await;
    assert_eq!(
        exchange(&bad_code, &"a".repeat(43))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let code = browser.code(id).await;
    let tokens: Value = exchange(&code, VERIFIER)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tokens["token_type"], "Bearer");
    assert!(tokens["expires_in"].as_u64().unwrap() > 0);
    assert_eq!(
        exchange(&code, VERIFIER).send().await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );
    let access = tokens["access_token"].as_str().unwrap();
    let refresh = tokens["refresh_token"].as_str().unwrap();
    assert_eq!(first.statuses()[0].state, BotConnectionState::LocalReady);
    let saved = store.get(ACCOUNT).unwrap().unwrap();
    let config = fs::read_to_string(dir.path().join("bots.json")).unwrap();
    for secret in [access, refresh, PASSCODE] {
        assert!(!saved.contains(secret) && !config.contains(secret));
    }
    first.disconnect_all_for_shutdown().await;
    drop(first);
    let runtime = crate::mcp::tests::events::runtime();
    let adapter: Arc<dyn BotAdapter> =
        Arc::new(GeminiBotAdapter::new(runtime.clone(), store.clone()));
    let reopened =
        BotManager::open(dir.path().join("bots.json"), store.clone(), [adapter]).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    reopened
        .subscriptions
        .test_receiver
        .set(
            format!("http://{}", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        )
        .unwrap();
    let (tx, mut receipts) = tokio::sync::mpsc::channel(4);
    let route = axum::Router::new().route(
        "/",
        axum::routing::post(
            move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
                let tx = tx.clone();
                async move {
                    if body["type"] != "verification" {
                        tx.send(
                            headers["x-mcp-subscription-id"]
                                .to_str()
                                .unwrap()
                                .to_owned(),
                        )
                        .await
                        .unwrap();
                    }
                    axum::Json(json!({"challenge":body["challenge"]}))
                }
            },
        ),
    );
    let receiver = tokio::spawn(async move { axum::serve(listener, route).await.unwrap() });
    let browser = Browser::connect(&reopened).await;
    let mut status = reopened.subscribe_status("gemini").unwrap();
    assert_eq!(
        browser
            .mcp(Some(access))
            .header(header::ORIGIN, "https://mcp.example.com:444")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(status.borrow().state, BotConnectionState::LocalReady);
    assert_eq!(
        browser
            .mcp(Some(access))
            .header(header::ORIGIN, ISSUER)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    timeout(
        WAIT,
        status.wait_for(|s| s.state == BotConnectionState::Connected),
    )
    .await
    .unwrap()
    .unwrap();
    let other: Value = browser
        .http
        .post(format!("{}/oauth/register", browser.base))
        .json(&json!({"redirect_uris":[REDIRECT], "token_endpoint_auth_method":"none"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let other_id = other["client_id"].as_str().unwrap();
    assert_eq!(
        browser.public_refresh(other_id, refresh).await.status(),
        StatusCode::BAD_REQUEST
    );
    let updated: Value = browser
        .public_refresh(id, refresh)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(updated["refresh_token"], refresh);
    assert_ne!(updated["access_token"], access);
    let new_access = updated["access_token"].as_str().unwrap();
    let new_refresh = updated["refresh_token"].as_str().unwrap();
    assert_eq!(
        browser.mcp(Some(new_access)).send().await.unwrap().status(),
        StatusCode::OK
    );

    // 同一客户端再次授权应获得独立的令牌族。换码省略回调地址。
    let independent: Value = browser
        .token()
        .json(&json!({
            "grant_type":"authorization_code", "client_id":id, "code":browser.code(id).await,
            "code_verifier":VERIFIER, "resource":format!("{ISSUER}/mcp"),
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let independent_access = independent["access_token"].as_str().unwrap();

    // 同一授权刷新后保持订阅归属，独立授权即使使用完全相同的参数也不共享订阅。
    let mut ids = Vec::new();
    for token in [access, new_access, independent_access] {
        let mut client = TestClient::new(format!("{}/mcp", browser.base), Some(token));
        client.initialize().await;
        let result=client.rpc("events/subscribe",json!({
            "name":"probe.done","delivery":{"mode":"webhook","url":"https://hooks.example.com/callback","secret":"whsec_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}
        })).await;
        ids.push(result["id"].as_str().unwrap().to_owned());
    }
    assert_eq!(ids[0], ids[1]);
    assert_ne!(ids[0], ids[2]);
    // 重放记录与撤销都要跨重启生效，其他客户端不能触发本客户端的撤销。
    reopened.disconnect("gemini").await.unwrap();
    let browser = Browser::connect(&reopened).await;
    assert_eq!(
        browser.public_refresh(other_id, refresh).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        browser.mcp(Some(new_access)).send().await.unwrap().status(),
        StatusCode::OK
    );
    let replay = browser.public_refresh(id, refresh).await;
    assert_eq!(replay.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        replay.json::<Value>().await.unwrap()["error"],
        "invalid_grant"
    );
    let path = dir.path().join("mcp-event-subscriptions.json");
    let remaining: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(remaining.as_object().unwrap().len(), 1);
    assert!(remaining.get(&ids[2]).is_some());
    crate::mcp::tests::events::emit(&runtime, "after-revoke", "ok");
    assert_eq!(
        timeout(WAIT, receipts.recv()).await.unwrap().unwrap(),
        ids[2]
    );
    receiver.abort();
    for token in [access, new_access] {
        assert_eq!(
            browser.mcp(Some(token)).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }
    reopened.disconnect("gemini").await.unwrap();
    let browser = Browser::connect(&reopened).await;
    assert_eq!(
        browser.public_refresh(id, new_refresh).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        browser.mcp(Some(new_access)).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        browser
            .mcp(Some(independent_access))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        browser
            .public_refresh(id, independent["refresh_token"].as_str().unwrap())
            .await
            .status(),
        StatusCode::OK
    );
    reopened
        .set_config_value("gemini", "auth_passcode", None)
        .unwrap();
    assert!(store.get(ACCOUNT).unwrap().is_none());
    timeout(WAIT, async {
        while fs::read_to_string(&path).unwrap() != "{}" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(status.borrow().state, BotConnectionState::Disconnected);
    configure(&reopened);
    let fresh = Browser::connect(&reopened).await;
    assert_eq!(
        fresh
            .mcp(Some(independent_access))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    reopened.disconnect("gemini").await.unwrap();
}

#[tokio::test]
async fn static_basic_and_confidential_dcr_post_with_corrupt_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(MemorySecretStore::default());
    let manager = manager(dir.path(), store.clone());
    configure(&manager);
    manager
        .set_config_value(
            "gemini",
            "oauth_client_id",
            Some(BotConfigValue::Text("static".into())),
        )
        .unwrap();
    assert!(manager.connect("gemini").await.is_err());
    manager
        .set_config_value(
            "gemini",
            "oauth_client_secret",
            Some(BotConfigValue::Text("static-secret".into())),
        )
        .unwrap();
    store.set(ACCOUNT, "broken-secret").unwrap();
    let browser = Browser::connect(&manager).await;
    assert!(store.get(ACCOUNT).unwrap().is_none());
    let denied = browser
        .authorize("static", "")
        .query(&[("redirect_uri", "https://evil.example/")])
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        browser
            .authorize("static", "")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let code = browser.code("static").await;
    let exchange = |secret: &str| {
        browser.token().basic_auth("static", Some(secret)).json(&json!({
            "grant_type":"authorization_code", "code":code, "redirect_uri":REDIRECT, "code_verifier":VERIFIER,
        }))
    };
    let failed = exchange("wrong").send().await.unwrap();
    assert_eq!(failed.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        failed.headers()[header::WWW_AUTHENTICATE],
        r#"Basic realm="tether-oauth""#
    );
    let granted = exchange("static-secret")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(granted.headers()[header::PRAGMA], "no-cache");
    assert_eq!(granted.headers()[header::CACHE_CONTROL], "no-store");
    let basic: Value = granted.json().await.unwrap();
    let client: Value = browser
        .http
        .post(format!("{}/oauth/register", browser.base))
        .json(
            &json!({"redirect_uris":[REDIRECT],"token_endpoint_auth_method":"client_secret_post"}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = client["client_id"].as_str().unwrap();
    let secret = client["client_secret"].as_str().unwrap();
    let code = browser.code(id).await;
    let tokens = browser
        .token()
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("client_id", id),
            ("client_secret", secret),
            ("redirect_uri", REDIRECT),
            ("code_verifier", VERIFIER),
        ])
        .send()
        .await
        .unwrap();
    let post: Value = tokens.error_for_status().unwrap().json().await.unwrap();
    assert!(!store.get(ACCOUNT).unwrap().unwrap().contains(secret));

    // 模拟两份即将过期的绑定，避免为验证滑动有效期等待真实时间。
    manager.disconnect("gemini").await.unwrap();
    let mut saved: Value = serde_json::from_str(&store.get(ACCOUNT).unwrap().unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for grant in saved["refresh"].as_object_mut().unwrap().values_mut() {
        grant["expires"] = json!(now + 60);
    }
    store.set(ACCOUNT, &saved.to_string()).unwrap();
    let browser = Browser::connect(&manager).await;
    for (client, tokens) in [("static", basic), (id, post)] {
        let refresh = tokens["refresh_token"].as_str().unwrap();
        let mut access = tokens["access_token"].clone();
        for _ in 0..2 {
            let request = if client == "static" {
                browser
                    .token()
                    .basic_auth(client, Some("static-secret"))
                    .form(&[("grant_type", "refresh_token"), ("refresh_token", refresh)])
            } else {
                browser.token().form(&[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh),
                    ("client_id", client),
                    ("client_secret", secret),
                ])
            };
            let renewed: Value = request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(renewed["refresh_token"], refresh);
            assert_ne!(renewed["access_token"], access);
            access = renewed["access_token"].clone();
        }
    }
    let saved: Value = serde_json::from_str(&store.get(ACCOUNT).unwrap().unwrap()).unwrap();
    let bindings = saved["refresh"].as_object().unwrap();
    assert_eq!(bindings.len(), 2);
    for grant in bindings.values() {
        assert!(grant["expires"].as_u64().unwrap() >= now + 90 * 86400);
    }
    manager.disconnect("gemini").await.unwrap();
}

#[tokio::test]
async fn single_callback_fallback_and_exact_token_redirect() {
    let dir = tempfile::tempdir().unwrap();
    let manager = manager(dir.path(), Arc::default());
    configure(&manager);
    let browser = Browser::connect(&manager).await;
    let register = |uris: &[&str]| {
        browser
            .http
            .post(format!("{}/oauth/register", browser.base))
            .json(&json!({"redirect_uris":uris, "token_endpoint_auth_method":"none"}))
    };
    let single: Value = register(&[REDIRECT])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let page = browser
        .authorize(single["client_id"].as_str().unwrap(), "")
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    assert!(page.text().await.unwrap().contains(REDIRECT));
    let alternate = "https://oauth-redirect-123.googleusercontent.com/r/test?app=2";
    let multi: Value = register(&[REDIRECT, alternate])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = multi["client_id"].as_str().unwrap();
    assert_eq!(
        browser.authorize(id, "").send().await.unwrap().status(),
        StatusCode::BAD_REQUEST
    );

    // 即使第二个回调地址也已登记，换码时仍须精确匹配本次授权。
    for (redirect, expected) in [
        (Some(REDIRECT), StatusCode::OK),
        (Some(alternate), StatusCode::BAD_REQUEST),
        (None, StatusCode::OK),
    ] {
        let code = browser.code(id).await;
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("client_id", id),
            ("code", &code),
            ("code_verifier", VERIFIER),
        ];
        if let Some(uri) = redirect {
            form.push(("redirect_uri", uri));
        }
        let response = browser.token().form(&form).send().await.unwrap();
        assert_eq!(response.status(), expected);
        let body: Value = response.json().await.unwrap();
        if expected == StatusCode::OK {
            assert!(body["access_token"].is_string());
        } else {
            assert_eq!(body["error"], "invalid_grant");
        }
    }
    manager.disconnect("gemini").await.unwrap();
}
