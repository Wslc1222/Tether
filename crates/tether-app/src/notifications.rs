//! 系统提醒的触发策略、通知文案及原生交付。

use std::future::Future;

use gpui_kit::base::async_util::{unbounded, Receiver};
use tether_core::{PendingApproval, PendingUserQuestion, SessionEventKind};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotificationTarget {
    Session(String),
    BotWeb(String),
    Plugin(PluginNotification),
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PluginNotification {
    pub plugin_id: String,
    pub action_id: String,
    pub payload: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_session_id: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NotificationPayload {
    pub title: String,
    pub subtitle: Option<String>,
    pub body: String,
    pub target: NotificationTarget,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotificationAction {
    OpenSession(String),
    OpenBotWeb(String),
    Plugin(PluginNotification),
}

#[cfg(any(target_os = "macos", test))]
const SESSION_KIND: &str = "session";
#[cfg(any(target_os = "macos", test))]
const BOT_WEB_KIND: &str = "bot_web";

#[cfg(any(target_os = "macos", test))]
impl NotificationAction {
    fn from_user_info(kind: Option<&str>, id: Option<String>) -> Option<Self> {
        let id = id.filter(|id| !id.trim().is_empty())?;
        match kind? {
            "plugin" => {
                // serde 的结构体反序列化也接受按字段顺序排列的旧三元组。
                let mut callback: PluginNotification = serde_json::from_str(&id).ok()?;
                callback.plugin_id = callback.plugin_id.trim().to_owned();
                if callback.plugin_id.is_empty() || callback.action_id.trim().is_empty() {
                    return None;
                }
                callback.fallback_session_id = callback
                    .fallback_session_id
                    .map(|id| id.trim().to_owned())
                    .filter(|id| !id.is_empty());
                Some(Self::Plugin(callback))
            }
            SESSION_KIND => Some(Self::OpenSession(id)),
            BOT_WEB_KIND | "brain_web" => Some(Self::OpenBotWeb(id)),
            _ => None,
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) struct WebNotificationEvent {
    pub bot_id: String,
    pub title: Option<String>,
    pub body: Option<String>,
}

pub(crate) fn should_notify_session(
    enabled: bool,
    app_active: bool,
    conversation_visible: bool,
    active_session_id: Option<&str>,
    session_id: &str,
) -> bool {
    enabled && (!app_active || !conversation_visible || active_session_id != Some(session_id))
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn should_notify_bot_web(
    enabled: bool,
    app_active: bool,
    bot_web_visible: bool,
    active_bot_id: Option<&str>,
    bot_id: &str,
) -> bool {
    enabled && (!app_active || !bot_web_visible || active_bot_id != Some(bot_id))
}

fn snippet(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(120).collect())
}

pub(crate) fn format_session_notification(
    session_id: &str,
    runner_display_name: &str,
    session_title: &str,
    event: &SessionEventKind,
) -> Option<NotificationPayload> {
    let (status, body) = match event {
        SessionEventKind::Completed {
            summary,
            changed_files,
        } => (
            "已完成",
            snippet(summary).unwrap_or_else(|| {
                if changed_files.is_empty() {
                    "任务已完成".into()
                } else {
                    format!("已改动 {} 个文件", changed_files.len())
                }
            }),
        ),
        SessionEventKind::Failed { message } => (
            "执行失败",
            snippet(message).unwrap_or_else(|| "执行出错，请点击查看详情".into()),
        ),
        _ => return None,
    };
    Some(NotificationPayload {
        title: format!("{runner_display_name} {status}"),
        subtitle: Some(session_title.into()),
        body,
        target: NotificationTarget::Session(session_id.into()),
    })
}

pub(crate) fn format_question_notification(
    session_id: &str,
    runner_display_name: &str,
    session_title: &str,
    question: &PendingUserQuestion,
) -> NotificationPayload {
    NotificationPayload {
        title: format!("{runner_display_name} 等待回答"),
        subtitle: Some(session_title.into()),
        body: question
            .questions
            .first()
            .and_then(|first| snippet(&first.prompt))
            .unwrap_or_else(|| "模型向你提出了问题，点击查看".into()),
        target: NotificationTarget::Session(session_id.into()),
    }
}

pub(crate) fn format_approval_notification(
    runner_display_name: &str,
    session_title: &str,
    approval: &PendingApproval,
) -> NotificationPayload {
    NotificationPayload {
        title: format!("{runner_display_name} 等待确认"),
        subtitle: Some(session_title.into()),
        body: approval.title.clone(),
        target: NotificationTarget::Session(approval.session_id.clone()),
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn format_bot_web_notification(
    bot_id: &str,
    bot_display_name: &str,
    title: Option<&str>,
    body: Option<&str>,
) -> NotificationPayload {
    let title = match title.map(str::trim).filter(|title| !title.is_empty()) {
        Some(title) if title.contains(bot_display_name) => title.into(),
        Some(title) => format!("{bot_display_name} · {title}"),
        None => format!("{bot_display_name} 已完成回复"),
    };
    NotificationPayload {
        title,
        subtitle: None,
        body: body
            .map(str::trim)
            .filter(|body| !body.is_empty())
            .map(|body| body.chars().take(120).collect())
            .unwrap_or_else(|| "Bot 会话已完成，点击查看".into()),
        target: NotificationTarget::BotWeb(bot_id.into()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotificationAccess {
    #[cfg(target_os = "macos")]
    Authorized,
    #[cfg(target_os = "macos")]
    Denied,
    #[cfg(target_os = "macos")]
    Undetermined,
    Unavailable,
}

impl NotificationAccess {
    pub(crate) fn label(self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::Authorized => "已授权",
            #[cfg(target_os = "macos")]
            Self::Denied => "未授权",
            #[cfg(target_os = "macos")]
            Self::Undetermined => "未决定",
            Self::Unavailable => "仅打包应用可用",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum NotificationError {
    Unavailable,
    #[cfg(target_os = "macos")]
    Denied,
    #[cfg(target_os = "macos")]
    DeliveryFailed,
}

impl NotificationError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unavailable if cfg!(target_os = "macos") => "请从 Tether.app 启动后测试系统提醒",
            Self::Unavailable => "系统提醒仅在 macOS 上可用",
            #[cfg(target_os = "macos")]
            Self::Denied => "请在 macOS「系统设置 → 通知 → Tether」中开启通知",
            #[cfg(target_os = "macos")]
            Self::DeliveryFailed => "macOS 未接受测试提醒，请稍后重试",
        }
    }
}

pub(crate) struct NotificationManager {
    enabled: bool,
    #[cfg(test)]
    captured: Option<std::sync::mpsc::Sender<NotificationPayload>>,
    #[cfg(target_os = "macos")]
    native: Option<std::rc::Rc<macos::SystemNotifications>>,
}

impl Default for NotificationManager {
    fn default() -> Self {
        Self {
            enabled: true,
            #[cfg(test)]
            captured: None,
            #[cfg(target_os = "macos")]
            native: None,
        }
    }
}

impl NotificationManager {
    #[cfg(test)]
    pub(crate) fn disabled_for_test() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn capturing_for_test() -> (Self, std::sync::mpsc::Receiver<NotificationPayload>) {
        let (send, receive) = std::sync::mpsc::channel();
        (
            Self {
                captured: Some(send),
                ..Self::default()
            },
            receive,
        )
    }

    pub(crate) fn new() -> (Self, Receiver<NotificationAction>) {
        let (send, receive) = unbounded();
        #[cfg(target_os = "macos")]
        let manager = Self {
            enabled: macos::enabled(),
            #[cfg(test)]
            captured: None,
            native: macos::SystemNotifications::new(send).map(std::rc::Rc::new),
        };
        #[cfg(not(target_os = "macos"))]
        let manager = {
            drop(send);
            Self::default()
        };
        (manager, receive)
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn ensure_delegate(&self) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.ensure_delegate();
        }
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            #[cfg(target_os = "macos")]
            macos::set_enabled(enabled);
            self.request_authorization_if_enabled();
        }
    }

    pub(crate) fn request_authorization_if_enabled(&self) {
        #[cfg(target_os = "macos")]
        if let Some(native) = self.native.as_ref().filter(|_| self.enabled) {
            native.request_authorization();
        }
    }

    pub(crate) fn send(&self, _payload: NotificationPayload) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.deliver(
                &_payload.title,
                _payload.subtitle.as_deref(),
                &_payload.body,
                Some(&_payload.target),
                None,
            );
        }
        #[cfg(test)]
        if let Some(captured) = &self.captured {
            let _ = captured.send(_payload);
        }
    }

    pub(crate) fn permission_status(&self) -> impl Future<Output = NotificationAccess> + 'static {
        #[cfg(target_os = "macos")]
        let native = self.native.clone();
        async move {
            #[cfg(target_os = "macos")]
            if let Some(native) = native {
                if let Some(status) = native.authorization_status().await {
                    return macos::notification_access(status);
                }
            }
            NotificationAccess::Unavailable
        }
    }

    pub(crate) fn test(&self) -> impl Future<Output = Result<(), NotificationError>> + 'static {
        #[cfg(target_os = "macos")]
        let native = self.native.clone();
        async move {
            #[cfg(target_os = "macos")]
            if let Some(native) = native {
                return native.test().await;
            }
            Err(NotificationError::Unavailable)
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ptr::NonNull;

    use block2::{DynBlock, RcBlock};
    use gpui_kit::base::async_util::{unbounded, Sender};
    use objc2::{
        define_class, msg_send, rc::Retained, runtime::ProtocolObject, AnyThread, DefinedClass,
    };
    use objc2_foundation::{
        NSBundle, NSDictionary, NSError, NSObject, NSObjectProtocol, NSString, NSUserDefaults,
    };
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
        UNNotification, UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
        UNNotificationRequest, UNNotificationResponse, UNNotificationSettings, UNNotificationSound,
        UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };
    use tokio::sync::watch;

    use super::{
        NotificationAccess, NotificationAction, NotificationError, NotificationTarget,
        BOT_WEB_KIND, SESSION_KIND,
    };

    const ENABLED_KEY: &str = "SystemNotificationsEnabled";

    pub(super) fn enabled() -> bool {
        let defaults = NSUserDefaults::standardUserDefaults();
        let key = NSString::from_str(ENABLED_KEY);
        defaults.objectForKey(&key).is_none() || defaults.boolForKey(&key)
    }

    pub(super) fn set_enabled(enabled: bool) {
        NSUserDefaults::standardUserDefaults()
            .setBool_forKey(enabled, &NSString::from_str(ENABLED_KEY));
    }

    pub(super) fn notification_access(status: UNAuthorizationStatus) -> NotificationAccess {
        match status {
            UNAuthorizationStatus::NotDetermined => NotificationAccess::Undetermined,
            UNAuthorizationStatus::Denied => NotificationAccess::Denied,
            UNAuthorizationStatus::Authorized
            | UNAuthorizationStatus::Provisional
            | UNAuthorizationStatus::Ephemeral => NotificationAccess::Authorized,
            _ => NotificationAccess::Unavailable,
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[ivars = Sender<NotificationAction>]
        struct TetherNotificationDelegate;

        unsafe impl NSObjectProtocol for TetherNotificationDelegate {}

        unsafe impl UNUserNotificationCenterDelegate for TetherNotificationDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                completion.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List
                    | UNNotificationPresentationOptions::Sound,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive_response(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                completion: &DynBlock<dyn Fn()>,
            ) {
                // SAFETY: 系统提供的静态标识符在框架生命周期内有效。
                if response.actionIdentifier().isEqualToString(unsafe {
                    UNNotificationDefaultActionIdentifier
                }) {
                    let info = response.notification().request().content().userInfo();
                    let string = |key| {
                        info.objectForKey(&NSString::from_str(key))?
                            .downcast::<NSString>()
                            .ok()
                            .map(|value| value.to_string())
                    };
                    if let Some(action) =
                        NotificationAction::from_user_info(string("kind").as_deref(), string("id"))
                    {
                        // 直接唤醒等待中的 GPUI 任务。冷启动期间由同一通道保留动作。
                        let _ = self.ivars().try_send(action);
                    }
                }
                completion.call(());
            }
        }
    );

    pub(super) struct SystemNotifications {
        center: Retained<UNUserNotificationCenter>,
        // 通知中心弱引用委托，窗口持有它直至退出。
        delegate: Retained<TetherNotificationDelegate>,
        authorization: watch::Sender<Option<Result<(), NotificationError>>>,
    }

    impl SystemNotifications {
        pub(super) fn new(actions: Sender<NotificationAction>) -> Option<Self> {
            let bundle = NSBundle::mainBundle();
            if bundle.bundleIdentifier().is_none_or(|id| id.is_empty())
                || bundle
                    .bundleURL()
                    .pathExtension()
                    .is_none_or(|extension| *extension != *NSString::from_str("app"))
            {
                return None;
            }
            let center = UNUserNotificationCenter::currentNotificationCenter();
            // SAFETY: 分配的 NSObject 子类已设置实例字段，使用父类初始化。
            let delegate: Retained<TetherNotificationDelegate> = unsafe {
                msg_send![
                    super(TetherNotificationDelegate::alloc().set_ivars(actions)),
                    init
                ]
            };
            let notifications = Self {
                center,
                delegate,
                authorization: watch::Sender::new(None),
            };
            notifications.ensure_delegate();
            Some(notifications)
        }

        pub(super) fn ensure_delegate(&self) {
            let delegate = ProtocolObject::from_ref(&*self.delegate);
            if !self
                .center
                .delegate()
                .is_some_and(|bound| std::ptr::eq(&*bound, delegate))
            {
                self.center.setDelegate(Some(delegate));
            }
        }

        pub(super) fn request_authorization(
            &self,
        ) -> watch::Receiver<Option<Result<(), NotificationError>>> {
            let receive = self.authorization.subscribe();
            let authorization = self.authorization.clone();
            self.center
                .requestAuthorizationWithOptions_completionHandler(
                    UNAuthorizationOptions::Alert
                        | UNAuthorizationOptions::Sound
                        | UNAuthorizationOptions::Badge,
                    &RcBlock::new(move |granted: objc2::runtime::Bool, error: *mut NSError| {
                        let result = if !error.is_null() {
                            Err(NotificationError::DeliveryFailed)
                        } else if granted.as_bool() {
                            Ok(())
                        } else {
                            Err(NotificationError::Denied)
                        };
                        authorization.send_replace(Some(result));
                    }),
                );
            receive
        }

        pub(super) async fn authorization_status(&self) -> Option<UNAuthorizationStatus> {
            let (send, receive) = unbounded();
            self.center
                .getNotificationSettingsWithCompletionHandler(&RcBlock::new(
                    move |settings: NonNull<UNNotificationSettings>| {
                        // SAFETY: 通知中心保证 settings 在回调期间有效。
                        let status = unsafe { settings.as_ref() }.authorizationStatus();
                        let _ = send.try_send(status);
                    },
                ));
            receive.recv().await.ok()
        }

        pub(super) async fn test(&self) -> Result<(), NotificationError> {
            let mut permission = self.request_authorization();
            permission
                .changed()
                .await
                .map_err(|_| NotificationError::DeliveryFailed)?;
            (*permission.borrow_and_update()).expect("授权回调返回结果")?;

            let status = self
                .authorization_status()
                .await
                .ok_or(NotificationError::DeliveryFailed)?;
            if status == UNAuthorizationStatus::Denied {
                self.authorization
                    .send_replace(Some(Err(NotificationError::Denied)));
                return Err(NotificationError::Denied);
            }

            let (send, receive) = unbounded();
            let completion = RcBlock::new(move |error: *mut NSError| {
                let _ = send.try_send(error.is_null());
            });
            self.deliver(
                "系统提醒测试",
                None,
                "这是一条来自 Tether 的测试通知",
                None,
                Some(&completion),
            );
            match receive.recv().await {
                Ok(true) => Ok(()),
                _ => Err(NotificationError::DeliveryFailed),
            }
        }

        pub(super) fn deliver(
            &self,
            title: &str,
            subtitle: Option<&str>,
            body: &str,
            target: Option<&NotificationTarget>,
            completion: Option<&DynBlock<dyn Fn(*mut NSError)>>,
        ) {
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(title));
            if let Some(subtitle) = subtitle {
                content.setSubtitle(&NSString::from_str(subtitle));
            }
            content.setBody(&NSString::from_str(body));
            content.setSound(Some(&UNNotificationSound::defaultSound()));
            let user_info = match target {
                Some(NotificationTarget::Plugin(callback)) => serde_json::to_string(callback)
                    .ok()
                    .map(|id| ("plugin", id)),
                Some(NotificationTarget::Session(id)) => Some((SESSION_KIND, id.clone())),
                Some(NotificationTarget::BotWeb(id)) => Some((BOT_WEB_KIND, id.clone())),
                Some(NotificationTarget::None) | None => None,
            };
            if let Some((kind, id)) = user_info {
                let info = NSDictionary::from_retained_objects(
                    &[&*NSString::from_str("kind"), &*NSString::from_str("id")],
                    &[NSString::from_str(kind), NSString::from_str(&id)],
                );
                // SAFETY: 擦除字典的泛型参数仅放宽类型。NSString 键值可作为属性列表传递。
                unsafe { content.setUserInfo(&Retained::cast_unchecked::<NSDictionary>(info)) };
            }
            let identifier = NSString::from_str(&uuid::Uuid::new_v4().to_string());
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &identifier,
                &content,
                None,
            );
            self.center
                .addNotificationRequest_withCompletionHandler(&request, completion);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::UserQuestion;

    #[cfg(target_os = "macos")]
    #[test]
    fn native_notification_authorization_maps_to_the_settings_states() {
        use objc2_user_notifications::UNAuthorizationStatus as NativeStatus;
        for (native, expected) in [
            (
                NativeStatus::NotDetermined,
                NotificationAccess::Undetermined,
            ),
            (NativeStatus::Denied, NotificationAccess::Denied),
            (NativeStatus::Authorized, NotificationAccess::Authorized),
            (NativeStatus::Provisional, NotificationAccess::Authorized),
            (NativeStatus::Ephemeral, NotificationAccess::Authorized),
        ] {
            assert_eq!(macos::notification_access(native), expected);
        }
    }

    #[test]
    fn plugin_callbacks_read_legacy_tuples_and_named_objects() {
        let parse = |id: &str| NotificationAction::from_user_info(Some("plugin"), Some(id.into()));
        let mut callback = PluginNotification {
            plugin_id: "owner".into(),
            action_id: " open ".into(),
            payload: serde_json::json!([1]),
            fallback_session_id: None,
        };
        for input in [
            r#"["owner"," open ",[1]]"#,
            r#"{"plugin_id":" owner ","action_id":" open ","payload":[1],"fallback_session_id":" "}"#,
        ] {
            assert_eq!(
                parse(input),
                Some(NotificationAction::Plugin(callback.clone()))
            );
        }
        callback.fallback_session_id = Some("session".into());
        let encoded = serde_json::to_string(&callback).unwrap();
        assert!(encoded.starts_with('{'));
        assert_eq!(parse(&encoded), Some(NotificationAction::Plugin(callback)));
        for invalid in [
            r#"[" ","open",null]"#,
            r#"["owner"," ",null]"#,
            r#"{"plugin_id":"owner","action_id":" ","payload":null}"#,
            "",
        ] {
            assert_eq!(parse(invalid), None);
        }
    }

    #[test]
    fn notification_user_info_accepts_only_known_targets_with_nonblank_ids() {
        for (kind, id, expected) in [
            (
                Some("session"),
                Some("one"),
                Some(NotificationAction::OpenSession("one".into())),
            ),
            (
                Some("bot_web"),
                Some("web"),
                Some(NotificationAction::OpenBotWeb("web".into())),
            ),
            (
                Some("brain_web"),
                Some("web"),
                Some(NotificationAction::OpenBotWeb("web".into())),
            ),
            (Some("Bot_Web"), Some("web"), None),
            (Some("session"), Some(" \n"), None),
            (Some("session"), None, None),
            (None, Some("one"), None),
        ] {
            assert_eq!(
                NotificationAction::from_user_info(kind, id.map(str::to_owned)),
                expected
            );
        }
    }

    #[test]
    fn question_notification_uses_first_prompt_and_opens_the_target_session() {
        let first = UserQuestion {
            id: "first".into(),
            header: None,
            prompt: format!("\n  {}\n第二行", "问".repeat(125)),
            options: Vec::new(),
            multi_select: false,
            allow_custom: true,
            secret: false,
        };
        let mut question = PendingUserQuestion {
            question_id: "question".into(),
            session_id: "session-1".into(),
            request_id: "request".into(),
            message: Some("请求说明".into()),
            questions: vec![
                first.clone(),
                UserQuestion {
                    prompt: "第二题".into(),
                    ..first
                },
            ],
        };
        let format = |question: &PendingUserQuestion| {
            format_question_notification("session-1", "测试执行器", "调整配置", question)
        };
        assert_eq!(
            format(&question),
            NotificationPayload {
                title: "测试执行器 等待回答".into(),
                subtitle: Some("调整配置".into()),
                body: "问".repeat(120),
                target: NotificationTarget::Session("session-1".into()),
            }
        );
        question.questions[0].prompt = " \n  ".into();
        assert_eq!(format(&question).body, "模型向你提出了问题，点击查看");
        question.questions.clear();
        assert_eq!(format(&question).body, "模型向你提出了问题，点击查看");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn unpackaged_test_process_safely_declines_native_notifications() {
        let (notifications, actions) = NotificationManager::new();
        assert!(actions.is_closed());
        assert!(matches!(
            notifications.test().await,
            Err(NotificationError::Unavailable)
        ));
    }

    #[test]
    fn completed_tasks_notify_except_when_disabled_or_the_target_is_in_view() {
        let ids = [Some("target"), Some("other"), None];
        for (enabled, active, visible, expected) in [
            (false, false, false, [false; 3]),
            (false, false, true, [false; 3]),
            (false, true, false, [false; 3]),
            (false, true, true, [false; 3]),
            (true, false, false, [true; 3]),
            (true, false, true, [true; 3]),
            (true, true, false, [true; 3]),
            (true, true, true, [false, true, true]),
        ] {
            assert_eq!(
                ids.map(|id| should_notify_session(enabled, active, visible, id, "target")),
                expected
            );
            assert_eq!(
                ids.map(|id| should_notify_bot_web(enabled, active, visible, id, "target")),
                expected
            );
        }
    }

    #[test]
    fn session_completion_prefers_the_first_nonblank_line_then_falls_back_to_file_count() {
        for (summary, changed_files, body) in [
            (
                "\n  \n 已修复问题 \n 测试已通过",
                vec!["src/main.rs".into()],
                "已修复问题",
            ),
            (" \n ", vec!["a".into(), "b".into()], "已改动 2 个文件"),
            ("", vec![], "任务已完成"),
        ] {
            let payload = format_session_notification(
                "session-1",
                "测试 CLI",
                "检查构建",
                &SessionEventKind::Completed {
                    summary: summary.into(),
                    changed_files,
                },
            )
            .unwrap();
            assert_eq!(
                payload,
                NotificationPayload {
                    title: "测试 CLI 已完成".into(),
                    subtitle: Some("检查构建".into()),
                    body: body.into(),
                    target: NotificationTarget::Session("session-1".into()),
                }
            );
        }
    }

    #[test]
    fn failure_uses_a_unicode_safe_preview_and_cancellation_is_quiet() {
        for (message, expected) in [
            ("错误🚧".repeat(45), "错误🚧".repeat(40)),
            ("  \n".into(), "执行出错，请点击查看详情".into()),
        ] {
            let payload = format_session_notification(
                "session-1",
                "测试 CLI",
                "检查构建",
                &SessionEventKind::Failed { message },
            )
            .unwrap();
            assert_eq!(payload.title, "测试 CLI 执行失败");
            assert_eq!(payload.body, expected);
        }
        assert!(format_session_notification(
            "session-1",
            "测试 CLI",
            "检查构建",
            &SessionEventKind::Cancelled
        )
        .is_none());
    }

    #[test]
    fn web_notifications_name_the_bot_once_and_summarize_the_reply() {
        let long_reply = "答复🧩".repeat(41);
        let payload =
            format_bot_web_notification("bot-1", "Bot A", Some(" 回复就绪 "), Some(&long_reply));
        assert_eq!(
            payload,
            NotificationPayload {
                title: "Bot A · 回复就绪".into(),
                subtitle: None,
                body: "答复🧩".repeat(40),
                target: NotificationTarget::BotWeb("bot-1".into()),
            }
        );
        let payload = format_bot_web_notification("bot-1", "Bot A", Some("Bot A 回复就绪"), None);
        assert_eq!(payload.title, "Bot A 回复就绪");
        assert_eq!(payload.body, "Bot 会话已完成，点击查看");
        let payload = format_bot_web_notification("bot-1", "Bot A", Some("  "), Some("\n"));
        assert_eq!(payload.title, "Bot A 已完成回复");
        assert_eq!(payload.body, "Bot 会话已完成，点击查看");
    }
}
