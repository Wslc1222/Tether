use std::sync::LazyLock;

use super::RichBlockRegistry;

mod html_widget;
#[path = "../mermaid/mod.rs"]
mod mermaid;

impl RichBlockRegistry {
    pub(in crate::ui::markdown) fn default_registry() -> &'static RichBlockRegistry {
        static REGISTRY: LazyLock<RichBlockRegistry> = LazyLock::new(|| {
            let mut registry = RichBlockRegistry::new();
            registry.register(mermaid::MermaidRenderer);
            registry.register(html_widget::HtmlWidgetRenderer);
            registry
        });
        &REGISTRY
    }
}
