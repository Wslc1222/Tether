use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{LazyLock, RwLock},
};

use gpui_kit::{
    assets::{icon_assets, Assets, IconName, IconNamed},
    AssetSource, Result, SharedString,
};

// 界面、额外嵌入的 SVG 和回归测试共用这份清单。
macro_rules! declare_icons {
    (default: [$($default:ident),* $(,)?], extra: [$($extra:ident),* $(,)?]) => {
        // Lucide 新版把 wrap-text 更名为 text-wrap，插件协议仍支持原名。
        icon_assets!(ExtraIcons, [TextWrap, $($extra),*]);

        #[derive(Clone, Copy, PartialEq, Eq)]
        pub(crate) enum AppIcon {
            $($default,)*
            $($extra,)*
            Bot,
            TetherLogo,
            Trash2,
            WrapText,
        }

        impl AppIcon {
            pub(crate) const ALL: &[Self] = &[$(Self::$default,)* $(Self::$extra,)* Self::Bot, Self::TetherLogo, Self::Trash2, Self::WrapText];
        }

        impl IconNamed for AppIcon {
            fn path(self) -> SharedString {
                match self {
                    $(Self::$default => IconName::$default.path(),)*
                    $(Self::$extra => IconName::$extra.path(),)*
                    Self::Bot => BOT_ICON_PATH.into(),
                    Self::WrapText => IconName::TextWrap.path(),
                    Self::TetherLogo => TETHER_LOGO_PATH.into(),
                    Self::Trash2 => TRASH_ICON_PATH.into(),
                }
            }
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
        Archive,
        Globe,
        Wifi,
        Network,
        Folder,
        FileCode,
        FileCodeCorner,
        Database,
        Eye,
        ChevronLeft,
        Search,
        ChevronUp,
        Undo2,
        TriangleAlert,

        ArrowUpDown,
        Blocks,
        Cable,
        Ellipsis,
        EllipsisVertical,
        FileText,
        FileDiff,
        Maximize2,
        PanelRight,
        Paperclip,
        Columns2,
        Rows2,
        Gauge,
        Clock,
        Layers,
        Info,
        FolderPlus,
        Folders,
        House,
        Image,
        LocateFixed,
        LockKeyhole,
        MessageSquareCode,
        MessagesSquare,
        PanelLeftDashed,
        Pencil,
        Pin,
        PinOff,
        Reply,
        GripVertical,
        RotateCw,
        ScanSearch,
        Smartphone,
        Sparkles,
        SquareKanban,
        SquareTerminal,
        Wrench,
    ]
);

pub(crate) struct AppAssets;

const BOT_ICON_PATH: &str = "icons/bot.svg";
const TETHER_LOGO_PATH: &str = "icons/tether-logo.svg";
const TRASH_ICON_PATH: &str = "icons/trash-2.svg";

static RUNNER_ICONS: LazyLock<RwLock<HashMap<SharedString, Vec<u8>>>> =
    LazyLock::new(RwLock::default);

pub(crate) fn runner_icon_path(runner_id: &str) -> SharedString {
    format!("runner-icons/{runner_id}.svg").into()
}

pub(crate) fn register_runner_icon(runner_id: &str, svg: &str) {
    RUNNER_ICONS
        .write()
        .unwrap()
        .insert(runner_icon_path(runner_id), svg.as_bytes().to_vec());
}

pub(crate) fn has_runner_icon(runner_id: &str) -> bool {
    RUNNER_ICONS
        .read()
        .unwrap()
        .contains_key(&runner_icon_path(runner_id))
}

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            BOT_ICON_PATH => return Ok(Some(Cow::Borrowed(include_bytes!("icons/bot.svg")))),
            TETHER_LOGO_PATH => {
                return Ok(Some(Cow::Borrowed(include_bytes!("icons/tether-logo.svg"))))
            }
            TRASH_ICON_PATH => return Ok(Some(Cow::Borrowed(include_bytes!("icons/trash-2.svg")))),
            _ => {}
        }
        if let Some(bytes) = RUNNER_ICONS.read().unwrap().get(path).cloned() {
            return Ok(Some(Cow::Owned(bytes)));
        }
        // 默认资源包遇到未知路径会返回错误，先查额外嵌入的图标。
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        for icon in [BOT_ICON_PATH, TETHER_LOGO_PATH, TRASH_ICON_PATH] {
            if icon.starts_with(path) {
                paths.push(icon.into());
            }
        }
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::SvgRenderer;
    use tether_core::{SqliteStore, TetherRuntime};

    use super::*;

    #[test]
    fn default_runner_brand_icons_rasterize_at_ui_size() {
        let runtime =
            TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap();
        let brands = runtime.runner_brands();
        assert!(!brands.is_empty());
        let assets = Arc::new(AppAssets);
        let renderer = SvgRenderer::new(assets.clone());
        for (id, brand) in brands {
            register_runner_icon(&id, &brand.icon_svg);
            let path = runner_icon_path(&id);
            assert!(has_runner_icon(&id));
            let bytes = assets.load(&path).unwrap().unwrap();
            let svg = std::str::from_utf8(&bytes).unwrap();
            for attribute in [
                r#"width="24""#,
                r#"height="24""#,
                r#"viewBox="0 0 24 24""#,
                r#"stroke="currentColor""#,
            ] {
                assert!(svg.contains(attribute), "{path} 缺少 {attribute}");
            }
            let image = renderer
                .render_single_frame(&bytes, 13.5 / 24.)
                .unwrap_or_else(|error| panic!("{path} 光栅化失败：{error}"));
            let (pixels, _) = image.as_bytes(0).expect("图标应有一帧").as_chunks::<4>();
            assert!(
                pixels.iter().any(|pixel| pixel[3] != 0),
                "{path} 没有可见像素"
            );
        }
    }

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
