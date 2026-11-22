use std::borrow::Cow;

use gpui_kit::{
    assets::{icon_assets, Assets, IconName, IconNamed},
    AssetSource, Result, SharedString,
};

// 界面、额外嵌入的 SVG 和回归测试共用这份清单。
macro_rules! declare_icons {
    (default: [$($default:ident),* $(,)?], extra: [$($extra:ident),* $(,)?]) => {
        icon_assets!(ExtraIcons, [$($extra),*]);

        #[derive(Clone, Copy)]
        pub(crate) enum AppIcon {
            $($default,)*
            $($extra,)*
        }

        impl IconNamed for AppIcon {
            fn path(self) -> SharedString {
                match self {
                    $(Self::$default => IconName::$default.path(),)*
                    $(Self::$extra => IconName::$extra.path(),)*
                }
            }
        }

        #[cfg(test)]
        impl AppIcon {
            const ALL: &[Self] = &[$(Self::$default,)* $(Self::$extra,)*];
        }
    };
}

declare_icons!(
    default: [
        ArrowLeft,
        ArrowRight,
        ArrowUp,
        Check,
        ChevronDown,
        ChevronRight,
        CircleAlert,
        CircleCheck,
        Copy,
        ExternalLink,
        FolderClosed,
        FolderOpen,
        PanelLeft,
        PanelLeftClose,
        PanelLeftOpen,
        Plus,
        RefreshCw,
        Settings,
        Square,
        Close,
    ],
    extra: [
        Blocks,
        Brain,
        Cable,
        Ellipsis,
        FileText,
        FolderPlus,
        Image,
        LockKeyhole,
        MessageSquareCode,
        PanelLeftDashed,
        RotateCw,
        ScanSearch,
        Sparkles,
        SquareTerminal,
        Wrench,
    ]
);

pub(crate) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // 默认资源包遇到未知路径会返回错误，先查额外嵌入的图标。
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::SvgRenderer;

    use super::*;

    #[test]
    fn app_icons_render_visible_lucide_svgs() {
        let assets = Arc::new(AppAssets);
        let renderer = SvgRenderer::new(assets.clone());
        for &icon in AppIcon::ALL {
            let path = icon.path();
            let bytes = assets
                .load(&path)
                .unwrap_or_else(|error| panic!("{path} 加载失败：{error}"))
                .unwrap_or_else(|| panic!("{path} 缺少 SVG 资源"));
            assert!(!bytes.is_empty(), "{path} 的 SVG 资源为空");

            let svg = std::str::from_utf8(&bytes)
                .unwrap_or_else(|error| panic!("{path} 编码无效：{error}"));
            assert!(
                svg.trim_start().starts_with("<svg"),
                "{path} 缺少 SVG 根元素"
            );
            assert!(
                [
                    "<path",
                    "<circle",
                    "<rect",
                    "<line",
                    "<polyline",
                    "<polygon",
                    "<ellipse"
                ]
                .into_iter()
                .any(|element| svg.contains(element)),
                "{path} 缺少绘制元素"
            );
            assert!(
                [
                    r#"width="24""#,
                    r#"height="24""#,
                    r#"viewBox="0 0 24 24""#,
                    r#"stroke="currentColor""#,
                    r#"stroke-width="2""#,
                ]
                .into_iter()
                .all(|attribute| svg.contains(attribute)),
                "{path} 的尺寸或描边与图标规范不一致"
            );

            let image = renderer
                .render_single_frame(&bytes, 14. / 24.)
                .unwrap_or_else(|error| panic!("{path} 光栅化失败：{error}"));
            let (pixels, _) = image.as_bytes(0).expect("图标应有一帧").as_chunks::<4>();
            assert!(
                pixels.iter().any(|pixel| pixel[3] != 0),
                "{path} 光栅化后没有可见像素"
            );
        }
    }
}
