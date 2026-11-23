use std::{cell::RefCell, fs::File, io::Read, sync::LazyLock};

use gpui_kit::{div, px, App, IntoElement, ParentElement, SharedString, Styled, Window};
use regex::Regex;
use url::Url;

use super::super::{RichBlockInput, RichBlockRender, RichBlockRenderer};

const MAX_HTML_BYTES: u64 = 2 * 1024 * 1024;

pub(super) struct HtmlWidgetRenderer;

struct WidgetDocument {
    language: SharedString,
    source: SharedString,
    html: SharedString,
    title: SharedString,
}

impl RichBlockRenderer for HtmlWidgetRenderer {
    fn matches(&self, language: &str) -> bool {
        ["agent-embed", "html-widget", "generative-ui", "html", "htm"]
            .iter()
            .any(|name| language.eq_ignore_ascii_case(name))
    }

    fn render(
        &self,
        input: &RichBlockInput<'_>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<RichBlockRender> {
        let state =
            window.use_keyed_state(("html-widget-document", input.block_key), cx, |_, _| {
                RefCell::new(None::<WidgetDocument>)
            });
        let mut cached = state.read(cx).borrow_mut();
        if cached.as_ref().is_none_or(|cached| {
            cached.source.as_ref() != input.code || cached.language.as_ref() != input.language
        }) {
            let html = widget_source(input.language, input.code)?;
            let title = widget_title(&html);
            *cached = Some(WidgetDocument {
                language: input.language.into(),
                source: input.code.into(),
                html,
                title,
            });
        }
        let document = cached.as_ref()?;
        let html = document.html.clone();
        let title = document.title.clone();
        drop(cached);

        #[cfg(target_os = "macos")]
        if let Some(root) = window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .and_then(|root| {
                root.read(cx)
                    .view()
                    .clone()
                    .downcast::<crate::ui::TetherWindow>()
                    .ok()
            })
        {
            use crate::{embed_webview::EmbedSlot, icons::AppIcon, ui::icon_button};
            use gpui_kit::InteractiveElement;

            let host = root.read(cx).embed_webviews.clone();
            let state =
                window.use_keyed_state(("html-widget-view", input.block_key), cx, |_, _| {
                    EmbedSlot::default()
                });
            let body = state
                .read(cx)
                .preview(host.clone(), html.clone(), input.palette);
            let source = html.clone();
            let caption = title.clone();
            let action = icon_button(
                ("html-widget-expand", input.block_key),
                AppIcon::ExternalLink,
                "独立窗口打开",
            )
            .size(px(20.))
            .text_color(input.palette.text_secondary)
            .on_click(move |_, _, cx| {
                crate::embed_webview::EmbedWebViewHost::open_window(
                    &host,
                    caption.clone(),
                    source.clone(),
                    crate::ui::palette::Palette::current(cx),
                );
            })
            .into_any_element();
            return Some(RichBlockRender {
                label: title,
                body: div()
                    .debug_selector(|| "html-widget-preview".into())
                    .child(body)
                    .into_any_element(),
                extra_actions: vec![action],
                source_override: Some(html),
            });
        }

        #[cfg(target_os = "macos")]
        let notice = "交互式 HTML 预览无法在此视图中打开";
        #[cfg(not(target_os = "macos"))]
        let notice = "交互式 HTML 预览仅在 macOS 上可用";
        Some(RichBlockRender {
            label: title,
            body: div()
                .px(px(11.))
                .pb(px(11.))
                .text_color(input.palette.text_secondary)
                .child(notice)
                .into_any_element(),
            extra_actions: vec![],
            source_override: Some(html),
        })
    }
}

fn widget_source(language: &str, source: &str) -> Option<SharedString> {
    if language.eq_ignore_ascii_case("agent-embed") {
        if !source.get(..7)?.eq_ignore_ascii_case("file://") {
            return None;
        }
        let url = Url::parse(source).ok()?;
        if url.has_host() || url.query().is_some() || url.fragment().is_some() {
            return None;
        }
        let path = url.to_file_path().ok()?.canonicalize().ok()?;
        let extension = path.extension()?.to_str()?;
        if !extension.eq_ignore_ascii_case("html") && !extension.eq_ignore_ascii_case("htm") {
            return None;
        }
        let metadata = path.metadata().ok()?;
        if !metadata.is_file() || metadata.len() > MAX_HTML_BYTES {
            return None;
        }
        let mut html = String::new();
        File::open(path)
            .ok()?
            .take(MAX_HTML_BYTES + 1)
            .read_to_string(&mut html)
            .ok()?;
        return (html.len() as u64 <= MAX_HTML_BYTES).then(|| html.into());
    }
    if source.len() as u64 > MAX_HTML_BYTES {
        return None;
    }
    if language.eq_ignore_ascii_case("html") || language.eq_ignore_ascii_case("htm") {
        static DOCUMENT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)<(?:!doctype\s+html\s*>|html[\s>])").expect("HTML 文档标记有效")
        });
        static INTERACTIVE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:<script[\s>]|tailwindcss)").expect("HTML 交互标记有效")
        });
        if !DOCUMENT.is_match(source) || !INTERACTIVE.is_match(source) {
            return None;
        }
    }
    Some(source.into())
}

fn widget_title(html: &str) -> SharedString {
    // 跳过注释与脚本、样式的原始文本，避免将其中的标签字面量当成文档标题。
    static TITLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?is)<!--.*?-->|<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>|<title\b[^>]*>(.*?)</title\s*>")
            .expect("HTML 标题语法有效")
    });
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(#(?:[xX][0-9a-fA-F]+|[0-9]+)|[a-zA-Z][a-zA-Z0-9]*);")
            .expect("HTML 字符引用语法有效")
    });
    TITLE
        .captures_iter(html)
        .find_map(|matched| matched.get(1))
        .map(|title| {
            ENTITY
                .replace_all(title.as_str(), |captures: &regex::Captures<'_>| {
                    let entity = &captures[1];
                    if let Some(value) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                    {
                        markdown::decode_numeric(value, 16)
                    } else if let Some(value) = entity.strip_prefix('#') {
                        markdown::decode_numeric(value, 10)
                    } else {
                        markdown::decode_named(entity, true)
                            .unwrap_or_else(|| captures[0].to_owned())
                    }
                })
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|title| !title.is_empty())
        .map_or_else(|| "交互组件".into(), SharedString::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_interactive_documents_and_leaves_examples_as_code() {
        for language in ["AGENT-EMBED", "html-widget", "generative-ui", "HTML", "HtM"] {
            assert!(HtmlWidgetRenderer.matches(language));
        }
        assert!(!HtmlWidgetRenderer.matches("xml"));
        assert!(widget_source("html", "<!DOCTYPE HTML><script>draw()</script>").is_some());
        assert!(widget_source("htm", "<HTML lang=en><link href=tailwindcss>").is_some());
        assert!(widget_source("generative-ui", "<button>继续</button>").is_some());
        assert!(widget_source("html-widget", "<button>继续</button>").is_some());
        assert!(widget_source("html", "<div>示例</div>").is_none());
        assert!(widget_source("html", "<html><p>静态示例</p></html>").is_none());
        assert!(widget_source("html", "<div><script>draw()</script></div>").is_none());
    }

    #[test]
    fn loads_only_bounded_local_html_files() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("交互 card.HTM");
        let html = "<title>组件</title>";
        std::fs::write(&good, html).unwrap();
        let url = |path: &std::path::Path| Url::from_file_path(path).unwrap().to_string();
        assert_eq!(
            widget_source("agent-embed", &url(&good)).as_deref(),
            Some(html)
        );

        let wrong = dir.path().join("widget.txt");
        std::fs::write(&wrong, html).unwrap();
        let large = dir.path().join("large.html");
        File::create(&large)
            .unwrap()
            .set_len(MAX_HTML_BYTES + 1)
            .unwrap();
        let directory = dir.path().join("directory.html");
        std::fs::create_dir(&directory).unwrap();
        for invalid in [
            "https://example.test/widget.html".into(),
            good.to_string_lossy().into_owned(),
            "file://example.test/widget.html".into(),
            format!("{}#anchor", url(&good)),
            url(&dir.path().join("missing.html")),
            url(&wrong),
            url(&large),
            url(&directory),
        ] {
            assert!(
                widget_source("agent-embed", &invalid).is_none(),
                "{invalid}"
            );
        }
        #[cfg(unix)]
        {
            let link = dir.path().join("link.html");
            std::os::unix::fs::symlink(wrong, &link).unwrap();
            assert!(widget_source("agent-embed", &url(&link)).is_none());
        }
    }

    #[test]
    fn extracts_the_document_title_with_html_character_references() {
        assert_eq!(
            widget_title(
                r#"<script>const example = "<title>示例</title>"</script><TITLE> A &amp; B &#x56FE; </TITLE>"#
            ),
            "A & B 图"
        );
        assert_eq!(widget_title("<title>  </title>"), "交互组件");
        assert_eq!(widget_title("<div>组件正文</div>"), "交互组件");
    }
}
