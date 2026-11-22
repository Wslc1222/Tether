use std::sync::LazyLock;

use super::RichBlockRegistry;

#[path = "../mermaid/mod.rs"]
mod mermaid;

impl RichBlockRegistry {
    pub(in crate::ui::markdown) fn default_registry() -> &'static RichBlockRegistry {
        static REGISTRY: LazyLock<RichBlockRegistry> = LazyLock::new(|| {
            let mut registry = RichBlockRegistry::new();
            registry.register(mermaid::MermaidRenderer);
            registry
        });
        &REGISTRY
    }
}
