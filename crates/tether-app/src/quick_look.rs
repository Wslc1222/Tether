//! Quick Look 从主窗口的响应链选择控制器。面板不持有数据源，窗口负责其生命周期。
use objc2::{class, define_class, msg_send, rc::Retained, DefinedClass, MainThreadOnly};
use objc2_app_kit::{NSPanel, NSResponder, NSWindow};
use objc2_foundation::{NSObjectProtocol, NSString, NSURL};
use std::{cell::RefCell, path::Path};
use tether_plugins::RpcError;

#[link(name = "QuickLookUI", kind = "framework")]
extern "C" {}

define_class!(
    #[unsafe(super(NSResponder))]
    #[name = "TetherQuickLookController"]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Retained<NSURL>>]
    struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    impl Controller {
        #[unsafe(method(acceptsPreviewPanelControl:))]
        fn accepts(&self, _: &NSPanel) -> bool { true }

        #[unsafe(method(beginPreviewPanelControl:))]
        fn begin(&self, panel: &NSPanel) {
            unsafe { let _: () = msg_send![panel, setDataSource: self]; }
        }

        #[unsafe(method(endPreviewPanelControl:))]
        fn end(&self, panel: &NSPanel) {
            unsafe { let _: () = msg_send![panel, setDataSource: std::ptr::null::<Controller>()]; }
        }

        #[unsafe(method(numberOfPreviewItemsInPreviewPanel:))]
        fn count(&self, _: &NSPanel) -> isize { 1 }

        #[unsafe(method_id(previewPanel:previewItemAtIndex:))]
        fn item(&self, _: &NSPanel, _: isize) -> Retained<NSURL> {
            self.ivars().borrow().clone()
        }
    }
);

pub(crate) struct QuickLook {
    window: Retained<NSWindow>,
    controller: Retained<Controller>,
}

impl QuickLook {
    pub(crate) fn show(
        state: &mut Option<Self>,
        window: Retained<NSWindow>,
        path: &Path,
    ) -> Result<(), RpcError> {
        let path = path
            .to_str()
            .filter(|_| path.is_file())
            .ok_or_else(|| RpcError::invalid_params("预览文件不可用"))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        // SAFETY: 由 AppKit 主线程调用，数据源先接入响应链，再让系统选择面板控制器。
        unsafe {
            let state = state.get_or_insert_with(|| {
                let this = Controller::alloc(window.mtm()).set_ivars(RefCell::new(url.clone()));
                let controller: Retained<Controller> = msg_send![super(this), init];
                controller.setNextResponder(window.nextResponder().as_deref());
                window.setNextResponder(Some(&controller));
                Self { window, controller }
            });
            state.controller.ivars().replace(url);
            let panel: Option<Retained<NSPanel>> =
                msg_send![class!(QLPreviewPanel), sharedPreviewPanel];
            let panel = panel.ok_or_else(|| RpcError::unavailable("系统快速查看不可用"))?;
            if !state.window.isMainWindow() && !state.window.isKeyWindow() {
                return Err(RpcError::unavailable("快速查看需要活跃的桌面窗口"));
            }
            let _: () = msg_send![&panel, updateController];
            panel.makeKeyAndOrderFront(None);
            let controller: *const Controller = msg_send![&panel, currentController];
            if !std::ptr::eq(controller, &*state.controller) {
                return Err(RpcError::unavailable("当前窗口无法控制快速查看"));
            }
            let _: () = msg_send![&panel, reloadData];
        }
        Ok(())
    }
}

impl Drop for QuickLook {
    fn drop(&mut self) {
        // SAFETY: 在释放控制器前恢复原窗口的响应链。
        unsafe {
            if self.window.nextResponder().as_deref() == Some(&*self.controller) {
                self.window
                    .setNextResponder(self.controller.nextResponder().as_deref());
            }
            let panel: Retained<NSPanel> = msg_send![class!(QLPreviewPanel), sharedPreviewPanel];
            let _: () = msg_send![&panel, updateController];
        }
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn panel_data_source_tracks_selected_file() {
    let window = crate::webview::tests::native_test_window(objc2::MainThreadMarker::new().unwrap());
    window.makeKeyAndOrderFront(None);
    let directory = tempfile::tempdir().unwrap();
    let mut state = None;
    // 命令行测试可能没有前台激活权。始终验证真实响应链与数据源，前台时再检查面板。
    let active = window.isMainWindow() || window.isKeyWindow();
    let panel: Retained<NSPanel> = unsafe { msg_send![class!(QLPreviewPanel), sharedPreviewPanel] };
    for name in ["first.txt", "second.txt"] {
        let path = directory.path().join(name);
        std::fs::write(&path, name).unwrap();
        let result = QuickLook::show(&mut state, window.clone(), &path);
        let controller = &state.as_ref().unwrap().controller;
        unsafe {
            assert_eq!(window.nextResponder().as_deref(), Some(&***controller));
            let item: Retained<NSURL> =
                msg_send![controller, previewPanel: &*panel, previewItemAtIndex: 0_isize];
            assert_eq!(item.lastPathComponent().unwrap().to_string(), name);
            if active {
                result.unwrap();
                let current: Retained<NSURL> = msg_send![&panel, currentPreviewItem];
                assert_eq!(current, item);
                assert!(panel.isVisible());
            } else {
                assert_eq!(result.unwrap_err().code, "unavailable");
            }
        }
    }
    if active {
        panel.orderOut(None);
        assert!(!panel.isVisible());
    }
    drop(state);
    window.close();
}
