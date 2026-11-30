use gpui_kit::{AnyElement, App, SharedString, Window};

use super::Palette;

mod builtins;

pub(super) struct RichBlockInput<'a> {
    pub(super) language: &'a str,
    pub(super) code: &'a str,
    pub(super) block_key: u64,
    pub(super) palette: Palette,
}

pub(super) struct RichBlockRender {
    pub(super) label: SharedString,
    pub(super) body: AnyElement,
    pub(super) extra_actions: Vec<AnyElement>,
    pub(super) source_override: Option<SharedString>,
}

impl RichBlockRender {
    pub(super) fn plugin(label: SharedString, body: AnyElement) -> Self {
        Self {
            label,
            body,
            extra_actions: Vec::new(),
            source_override: None,
        }
    }
}

pub(super) trait RichBlockRenderer: Send + Sync {
    /// 判断是否接管该语言标识，匹配时忽略大小写。
    fn matches(&self, language: &str) -> bool;

    /// 返回 None 时，卡片继续显示原始代码。
    fn render(
        &self,
        input: &RichBlockInput<'_>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<RichBlockRender>;
}

pub(super) struct RichBlockRegistry {
    renderers: Vec<Box<dyn RichBlockRenderer>>,
}

impl RichBlockRegistry {
    pub(super) fn new() -> Self {
        Self { renderers: vec![] }
    }

    pub(super) fn register(&mut self, renderer: impl RichBlockRenderer + 'static) {
        self.renderers.push(Box::new(renderer));
    }

    pub(super) fn render(
        &self,
        input: &RichBlockInput<'_>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<RichBlockRender> {
        self.renderers
            .iter()
            .filter(|renderer| renderer.matches(input.language))
            .find_map(|renderer| renderer.render(input, window, cx))
    }
}
