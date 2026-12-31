//! 桌面插件共享头像。矢量坐标和取样顺序与 agent-group-v2/js/avatars.js 一致。
use std::{
    cell::RefCell,
    fmt::Write,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use gpui_kit::*;
use tether_plugins::ui::{AvatarShape, AvatarVariant};

use super::markdown::RenderCache;

pub(super) fn radius(shape: AvatarShape, size: u8) -> Pixels {
    if shape == AvatarShape::Circle {
        return px(f32::from(size) / 2.);
    }
    px(match size {
        18 => 5.,
        22 => 6.,
        28 => 8.,
        34 => 10.,
        44 => 12.,
        64 => 16.,
        _ => (f32::from(size) * 0.26).round(),
    })
}

pub(super) fn initials(name: &str, small: bool) -> String {
    let mut words = name.split_whitespace();
    let mut first_word = words.next().unwrap_or_default().chars();
    let first = first_word.next();
    let second = words
        .next()
        .and_then(|word| word.chars().next())
        .or_else(|| first_word.next());
    first
        .into_iter()
        .chain(second.filter(|ch| !small || (first.is_some_and(|c| c.is_ascii()) && ch.is_ascii())))
        .flat_map(char::to_uppercase)
        .collect()
}

fn fnv1a(seed: &str) -> u32 {
    seed.bytes().fold(0x811c9dc5, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x01000193)
    })
}

struct Mulberry32(u32);

impl Mulberry32 {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let h = self.0;
        let mut t = (h ^ (h >> 15)).wrapping_mul(1 | h);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t));
        t ^ (t >> 14)
    }

    fn pick(&mut self, n: u32) -> usize {
        ((u64::from(self.next()) * u64::from(n)) >> 32) as usize
    }
}

const COLORS: [(&str, &str); 12] = [
    ("#b9afff", "#8877ee"),
    ("#ffbc90", "#ff855e"),
    ("#85dfc7", "#3ebca5"),
    ("#ffacc8", "#f771a3"),
    ("#ffda78", "#f5a93b"),
    ("#99caff", "#5c99ee"),
    ("#bfdf88", "#8fc053"),
    ("#ffa99d", "#fa736a"),
    ("#8bdce8", "#42b6ce"),
    ("#e6b0f4", "#c87ee0"),
    ("#c1caff", "#8698f6"),
    ("#f6c9a8", "#da937e"),
];
const BAUHAUS: [[&str; 4]; 6] = [
    ["#484ac7", "#ff9c69", "#ffda84", "#242546"],
    ["#126d66", "#ffc451", "#ff917b", "#143744"],
    ["#e76449", "#112c50", "#89c5fa", "#ffc449"],
    ["#8b65cb", "#f9afc6", "#f29445", "#342443"],
    ["#1143a2", "#54c7bb", "#fec25d", "#163357"],
    ["#262342", "#ef6d92", "#b79def", "#466edb"],
];
const INK: &str = "#242039";

fn rect(x: i32, y: i32, w: i32, h: i32, r: i32, color: &str) -> String {
    format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" fill="{color}"/>"#)
}

fn dot(x: i32, y: i32, r: f32, color: &str) -> String {
    format!(r#"<circle cx="{x}" cy="{y}" r="{r}" fill="{color}"/>"#)
}

fn shape(d: &str, color: &str) -> String {
    format!(r#"<path d="{d}" fill="{color}"/>"#)
}

fn line(d: &str, w: u8) -> String {
    format!(
        r#"<path d="{d}" stroke="{INK}" fill="none" stroke-linecap="round" stroke-width="{w}"/>"#
    )
}

fn art(seed: &str, variant: AvatarVariant) -> String {
    let mut rng = Mulberry32(fnv1a(seed));
    // 包豪斯也必须先消费一次基础配色。
    let (base, accent) = COLORS[rng.pick(12)];
    let mut svg = rect(
        0,
        0,
        64,
        64,
        0,
        if variant == AvatarVariant::Bauhaus {
            "#fff1d8"
        } else {
            base
        },
    );
    match variant {
        AvatarVariant::Pixel => {
            for y in 0..5 {
                for x in 0..3 {
                    let v = rng.pick(10);
                    if v < 4 {
                        continue;
                    }
                    let color = if v == 9 { "#fff" } else { INK };
                    svg += &rect(7 + x * 10, 7 + y * 10, 10, 10, 2, color);
                    if x != 2 {
                        svg += &rect(7 + (4 - x) * 10, 7 + y * 10, 10, 10, 2, color);
                    }
                }
            }
        }
        AvatarVariant::Bauhaus => {
            let [a, b, c, d] = BAUHAUS[rng.pick(6)];
            for (x, y, color, other) in [(0, 0, a, c), (32, 0, b, d), (0, 32, d, b), (32, 32, c, a)]
            {
                let angle = 90 * rng.pick(4);
                let tile = match rng.pick(6) {
                    0 => shape("M0 0H32A32 32 0 0 1 0 32Z", color),
                    1 => rect(0, 0, 32, 32, 0, color) + &dot(16, 16, 10., other),
                    2 => dot(16, 16, 16., color),
                    3 => shape("M0 0H32V32Z", color) + &shape("M0 0V32H32Z", other),
                    4 => rect(0, 0, 16, 32, 0, color) + &shape("M16 0A16 16 0 0 1 16 32Z", other),
                    _ => {
                        rect(0, 0, 32, 32, 0, color)
                            + &shape("M0 32A32 32 0 0 1 32 0V14A18 18 0 0 0 14 32Z", other)
                    }
                };
                write!(
                    svg,
                    r#"<g transform="translate({x} {y}) rotate({angle} 16 16)">{tile}</g>"#
                )
                .unwrap();
            }
        }
        AvatarVariant::Face => {
            let decor = match rng.pick(8) {
                0 => dot(6, 2, 21., accent) + &dot(59, 65, 19., accent),
                1 => shape("M0 0H64V12L44 22L31 10L19 21L0 13Z", accent),
                2 => dot(17, 5, 14., accent) + &dot(43, 0, 17., accent) + &dot(64, 8, 14., accent),
                3 => shape("M0 0H44L0 25ZM64 64H21L64 41Z", accent),
                4 => dot(32, 57, 39., accent),
                5 => rect(0, 0, 64, 13, 0, accent) + &dot(52, 13, 6., "#fff7df"),
                6 => dot(7, 7, 12., accent) + &dot(57, 7, 12., accent),
                _ => dot(60, 6, 24., accent),
            };
            let angle = rng.pick(23) as i32 - 11;
            let shift = rng.pick(7) as i32 - 3;
            let gap = 10 + rng.pick(5);
            let eye = match rng.pick(7) {
                0 => format!(
                    r#"<rect x="-3.5" y="-6" width="7" height="12" rx="3.5" fill="{INK}"/>"#
                ),
                1 => dot(0, 0, 4.5, INK),
                2 => line("M-5 1A5 5 0 0 1 5 1", 4),
                3 => line("M-5 0H5", 4),
                4 => dot(0, 0, 8., "#fff") + &dot(2, 1, 4.5, INK),
                5 => dot(0, 0, 6., INK) + &dot(-2, -2, 2., "white"),
                _ => line("M-4 -4L4 0L-4 4", 4),
            };
            let right = if rng.pick(6) == 0 {
                line("M-5 0H5", 4)
            } else {
                eye.clone()
            };
            let mouth = match rng.pick(6) {
                0 => line("M24 43A9 9 0 0 0 40 43", 4),
                1 => line("M28 45H36", 4),
                2 => shape("M23 42H41A9 9 0 0 1 23 42Z", INK),
                3 => dot(32, 45, 4.5, INK),
                4 => line("M26 46A9 9 0 0 0 38 42", 4),
                _ => line("M24 43a4 4 0 0 0 8 0a4 4 0 0 0 8 0", 3),
            };
            let blush = if rng.pick(3) == 0 {
                dot(11, 41, 4., "#ff8881") + &dot(53, 41, 4., "#ff8881")
            } else {
                String::new()
            };
            write!(
                svg,
                r#"{decor}<g transform="translate({shift} 0) rotate({angle} 32 32)">
    <g transform="translate({} 31)">{eye}</g>
    <g transform="translate({} 31) scale(-1 1)">{right}</g>
    {mouth}{blush}</g>"#,
                32 - gap,
                32 + gap
            )
            .unwrap();
        }
    }
    svg
}

fn generated_image(seed: &str, variant: AvatarVariant) -> Image {
    let art = art(seed, variant);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">{art}</svg>"#
    );
    Image::from_bytes(ImageFormat::Svg, svg.into_bytes())
}

// GPUI 的普通路径资源只按路径缓存。把文件版本放入资源键，换图后连解码失败也能重试。
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) enum Portrait {
    Generated(AvatarVariant, Arc<str>),
    File(PathBuf, SystemTime, u64),
}

impl Asset for Portrait {
    type Source = Self;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(source: Self, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let task: Pin<Box<dyn Future<Output = Self::Output> + Send>> = match source {
            Self::File(path, ..) => {
                let fallback = ImageAssetLoader::load(path.clone().into(), cx);
                #[cfg(target_os = "macos")]
                let renderer = cx.svg_renderer();
                Box::pin(async move {
                    #[cfg(target_os = "macos")]
                    if let Some(preview) = crate::attachments::decode_preview(
                        crate::attachments::PreviewSource::File(&path),
                        (128, 128),
                        true,
                        renderer,
                    ) {
                        return Ok(preview.frame(false).0);
                    }
                    fallback.await
                })
            }
            Self::Generated(variant, seed) => {
                let renderer = cx.svg_renderer();
                Box::pin(async move {
                    generated_image(&seed, variant)
                        .to_image_data(renderer)
                        .map_err(Into::into)
                })
            }
        };
        task
    }
}

#[derive(Default)]
struct AvatarEntry {
    accent: Option<Hsla>,
    charged: bool,
}
struct AvatarCache(RenderCache<Portrait, AvatarEntry>);
impl Global for AvatarCache {}
impl Default for AvatarCache {
    fn default() -> Self {
        Self(RenderCache::new(256, 32 * 1024 * 1024))
    }
}

const METADATA_TTL: Duration = Duration::from_secs(3);
thread_local! {
    static METADATA: RefCell<RenderCache<PathBuf, (Instant, Option<Portrait>)>> =
        RefCell::new(RenderCache::new(256, usize::MAX));
}

impl Portrait {
    pub(super) fn file(src: &Path, workspace: Option<&Path>) -> Option<Self> {
        let path = if src.is_absolute() {
            src.to_owned()
        } else {
            workspace?.join(src)
        };
        METADATA.with_borrow_mut(|cache| {
            let now = Instant::now();
            if let Some((checked, file)) = cache.get_mut(&path) {
                if now.duration_since(*checked) < METADATA_TTL {
                    return file.clone();
                }
            }
            let file = path
                .metadata()
                .ok()
                .filter(|meta| meta.is_file() && meta.len() <= 10 << 20)
                .and_then(|meta| Some(Self::File(path.clone(), meta.modified().ok()?, meta.len())));
            cache.insert(path, (now, file.clone()), 0);
            file
        })
    }

    fn asset(&self, window: &mut Window, cx: &mut App) -> Option<<Self as Asset>::Output> {
        let result = window.use_asset::<Portrait>(self, cx);
        let cache = &mut cx.default_global::<AvatarCache>().0;
        let ready = result.as_ref().and_then(|result| result.as_ref().ok());
        if cache
            .get_mut(self)
            .is_some_and(|entry| entry.charged || ready.is_none())
        {
            return result;
        }
        let bytes = ready.map_or(0, |image| crate::attachments::pixel_bytes(image));
        let entry = AvatarEntry {
            accent: None,
            charged: ready.is_some(),
        };
        for (old, _) in cache.insert(self.clone(), entry, bytes) {
            // 加载完成后用实际 BGRA 字节替换占位条目，保留同一个解码资源。
            if &old != self {
                if let Some(Ok(image)) = window.get_asset::<Portrait>(&old, cx) {
                    cx.drop_image(image, Some(window));
                }
                cx.remove_asset::<Portrait>(&old);
            }
        }
        result
    }

    fn image(self, radius: Pixels) -> Img {
        let source = ImageSource::Custom(Arc::new(move |window, cx| self.asset(window, cx)));

        img(source)
            .size_full()
            .aspect_square()
            .rounded(radius)
            .object_fit(ObjectFit::Cover)
    }
}

fn chroma(c: Hsla) -> f32 {
    c.s * (1. - (2. * c.l - 1.).abs())
}

fn image_accent(bytes: &[u8], width: usize, height: usize) -> Hsla {
    // GPUI 解码帧为 BGRA。以色度加权，避免浅色背景和深色轮廓主导取色。
    let mut buckets = [[0_f32; 4]; 24];
    let (pixels, _) = bytes.as_chunks::<4>();
    let mut gray = 0.;
    let mut count = 0;
    for y in (0..height).step_by(height.div_ceil(32)) {
        for x in (0..width).step_by(width.div_ceil(32)) {
            let [b, g, r, a] = pixels[y * width + x];
            if a < 128 {
                continue;
            }
            let c = Hsla::from(rgb(u32::from_be_bytes([0, r, g, b])));
            gray += c.l;
            count += 1;
            let weight = chroma(c);
            if weight < 0.08 {
                continue;
            }
            let bucket = &mut buckets[((c.h * 24.) as usize).min(23)];
            bucket[0] += weight;
            bucket[1] += weight * c.h;
            bucket[2] += weight * c.s;
            bucket[3] += weight * c.l;
        }
    }
    let [weight, h, s, l] = buckets
        .into_iter()
        .max_by(|a, b| a[0].total_cmp(&b[0]))
        .unwrap();
    if weight == 0. {
        return hsla(0., 0., (gray / count.max(1) as f32).clamp(0.42, 0.62), 1.);
    }
    hsla(
        h / weight,
        (s / weight).clamp(0.35, 0.80),
        (l / weight).clamp(0.42, 0.62),
        1.,
    )
}

pub(super) fn accent_color(
    file: Option<&Portrait>,
    seed: Option<&str>,
    variant: Option<AvatarVariant>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Hsla> {
    if let Some(file) = file {
        if let Some(Ok(image)) = file.asset(window, cx) {
            let cached = cx.default_global::<AvatarCache>().0.get_mut(file)?;
            return Some(*cached.accent.get_or_insert_with(|| {
                let size = image.size(0);
                image_accent(
                    image.as_bytes(0).unwrap(),
                    size.width.0 as usize,
                    size.height.0 as usize,
                )
            }));
        }
    }
    let mut rng = Mulberry32(fnv1a(seed?));
    let accent = COLORS[rng.pick(12)].1;
    let parse = |hex: &str| Hsla::from(rgb(u32::from_str_radix(&hex[1..], 16).unwrap()));
    if variant == Some(AvatarVariant::Bauhaus) {
        return BAUHAUS[rng.pick(6)]
            .into_iter()
            .map(parse)
            .max_by(|a, b| chroma(*a).total_cmp(&chroma(*b)));
    }
    Some(parse(accent))
}

pub(super) fn portrait(
    src: Option<&Path>,
    workspace: Option<&Path>,
    seed: Option<&str>,
    variant: Option<AvatarVariant>,
    radius: Pixels,
    fallback: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
    resolved_portrait(
        src.and_then(|path| Portrait::file(path, workspace)),
        seed,
        variant,
        radius,
        fallback,
    )
}

pub(super) fn resolved_portrait(
    file: Option<Portrait>,
    seed: Option<&str>,
    variant: Option<AvatarVariant>,
    radius: Pixels,
    fallback: impl Fn() -> AnyElement + 'static,
) -> AnyElement {
    let generated = seed.map(|seed| Portrait::Generated(variant.unwrap_or_default(), seed.into()));
    let backup = move || match &generated {
        Some(art) => div()
            .debug_selector(|| "avatar-generated".into())
            .size_full()
            .child(art.clone().image(radius))
            .into_any_element(),
        None => fallback(),
    };
    match file {
        Some(file) => file.image(radius).with_fallback(backup).into_any_element(),
        None => backup(),
    }
}

#[cfg(test)]
mod tests {
    use super::{art, fnv1a, generated_image, portrait, AvatarVariant, Mulberry32, Portrait};
    use gpui_kit::{
        div, px, size, Context, DevicePixels, IntoElement, ParentElement, Render, Styled,
        SvgRenderer, SvgSize, TestAppContext, VisualTestContext, Window,
    };
    use std::{
        path::{Path, PathBuf},
        sync::Arc,
        time::SystemTime,
    };

    #[test]
    fn prototype_vectors_match_utf8_picks_art_and_raster_sizes() {
        let renderer = SvgRenderer::new(Arc::new(crate::icons::AppAssets));
        // 哈希取自原型 art() 的完整返回值（不含 svg 外框），可捕获任一象限取样顺序或路径偏差。
        for (seed, hash, words, checksums, base, angle, rects) in [
            (
                "member:lead",
                0x0856dce5,
                [0x4027308d, 0x25f8735e, 0x6d643c05],
                [0xb2c4ce88, 0x397fe64d, 0xae5a3e33],
                "#ffacc8",
                -2,
                13,
            ),
            (
                "规划者",
                0x7d926b9c,
                [0xadc7d4dc, 0x4d6b849e, 0x4a9411c6],
                [0x4059c47f, 0xcda36219, 0x0ca64338],
                "#8bdce8",
                -5,
                14,
            ),
            (
                "🚀协作",
                0xa21bd74a,
                [0xb9722797, 0xf888efd1, 0x247a0485],
                [0x42706e72, 0xd60b3f66, 0x6c065d38],
                "#8bdce8",
                -8,
                16,
            ),
        ] {
            assert_eq!(fnv1a(seed), hash);
            let mut rng = Mulberry32(hash);
            assert_eq!(std::array::from_fn(|_| rng.next()), words);
            for (variant, checksum) in [
                AvatarVariant::Face,
                AvatarVariant::Bauhaus,
                AvatarVariant::Pixel,
            ]
            .into_iter()
            .zip(checksums)
            {
                let body = art(seed, variant);
                assert_eq!(fnv1a(&body), checksum, "{seed} {variant:?}");
                match variant {
                    AvatarVariant::Face => {
                        assert!(body.contains(base));
                        assert!(body.contains(&format!("rotate({angle} 32 32)")));
                        assert_eq!(body.contains("#ff8881"), seed == "规划者");
                    }
                    AvatarVariant::Bauhaus => assert_eq!(body.matches("rotate(").count(), 4),
                    AvatarVariant::Pixel => assert_eq!(body.matches("<rect").count(), rects),
                }
                let image = generated_image(seed, variant);
                let parsed = renderer.parse_svg(image.bytes()).unwrap();
                for side in [18, 34, 44, 64] {
                    let dimensions = size(DevicePixels(side), DevicePixels(side));
                    let frame = renderer
                        .render_parsed(&parsed, SvgSize::ExactSize(dimensions))
                        .unwrap();
                    assert_eq!(frame.size(0), dimensions);
                    let (pixels, _) = frame.as_bytes(0).unwrap().as_chunks::<4>();
                    assert!(pixels.iter().any(|pixel| pixel[3] != 0));
                }
            }
        }
    }

    #[test]
    fn image_accent_reads_bgra_and_ignores_transparent_edges() {
        let red = super::image_accent(&[0, 0, 255, 255], 1, 1);
        assert_eq!(red, gpui_kit::hsla(0., 0.8, 0.5, 1.));
        let mut pixels = [0, 0, 255, 127].repeat(64 * 64);
        for y in 20..44 {
            for x in 20..44 {
                let offset = (y * 64 + x) * 4;
                pixels[offset..offset + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let blue = super::image_accent(&pixels, 64, 64);
        assert!((blue.h - 2. / 3.).abs() < 0.001 && blue.s > 0.7);
        let gray = super::image_accent(&[128, 128, 128, 255], 1, 1);
        assert_eq!(gray.s, 0.);
        assert!((gray.l - 0.5).abs() < 0.01);
    }

    struct Preview(PathBuf, Option<gpui_kit::Hsla>);

    impl Render for Preview {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.1 = super::accent_color(
                Portrait::file(Path::new("member.svg"), Some(&self.0)).as_ref(),
                Some("member:lead"),
                None,
                window,
                cx,
            );
            div().size(px(34.)).child(portrait(
                Some(Path::new("member.svg")),
                Some(&self.0),
                Some("member:lead"),
                None,
                px(10.),
                || panic!("应优先降级到种子"),
            ))
        }
    }

    #[cfg(target_os = "macos")]
    #[gpui_kit::test]
    fn local_avatar_uses_retina_pixels_and_charges_all_bgra_frames(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("animated.gif");
        std::fs::write(&path, crate::attachments::tests::animated_gif()).unwrap();
        let file = Portrait::file(&path, None).unwrap();
        struct LocalAvatar(Portrait);
        impl Render for LocalAvatar {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size(px(64.)).child(self.0.clone().image(px(8.)))
            }
        }
        let window = cx.open_window(size(px(80.), px(80.)), |_, _| LocalAvatar(file.clone()));
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, cx| window.draw(cx).clear(cx));
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        window
            .update(&mut visual, |_, window, cx| {
                let image = window.get_asset::<Portrait>(&file, cx).unwrap().unwrap();
                assert_eq!(image.size(0), size(DevicePixels(128), DevicePixels(128)));
                assert_eq!(image.frame_count(), 25);
                assert_eq!(
                    cx.default_global::<super::AvatarCache>().0.bytes,
                    128 * 128 * 4 * 25
                );
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn broken_avatar_falls_back_and_same_path_reloads_after_replacement(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(super::AvatarCache(super::RenderCache::new(2, usize::MAX))));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("member.svg");
        let window = cx.open_window(size(px(80.), px(80.)), |_, _| {
            Preview(dir.path().to_owned(), None)
        });
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        let draw = |v: &mut VisualTestContext| {
            v.update(|window, cx| window.draw(cx).clear(cx));
            v.run_until_parked();
            v.update(|window, cx| window.draw(cx).clear(cx));
        };
        draw(&mut visual);
        assert!(visual.debug_bounds("avatar-generated").is_some());
        let expire = || {
            super::METADATA.with_borrow_mut(|cache| {
                cache.get_mut(&path).unwrap().0 -= super::METADATA_TTL;
            })
        };
        std::fs::write(&path, b"broken").unwrap();
        assert!(Portrait::file(&path, None).is_none());
        expire();
        draw(&mut visual);
        assert!(visual.debug_bounds("avatar-generated").is_some());
        assert_eq!(
            window.read_with(&visual, |v, _| v.1).unwrap(),
            Some(gpui_kit::rgb(0xf771a3).into())
        );
        visual.update(|w, cx| {
            for variant in [AvatarVariant::Face, AvatarVariant::Pixel] {
                let tint = super::accent_color(None, Some("member:lead"), Some(variant), w, cx);
                assert_eq!(tint, Some(gpui_kit::rgb(0xf771a3).into()));
            }
            assert_eq!(super::accent_color(None, None, None, w, cx), None);
            let bauhaus =
                super::accent_color(None, Some("🚀协作"), Some(AvatarVariant::Bauhaus), w, cx);
            assert_eq!(bauhaus, Some(gpui_kit::rgb(0x466edb).into()));
        });
        let seed = Portrait::Generated(AvatarVariant::Face, "member:lead".into());
        visual.update(|_, cx| assert!(cx.has_asset::<Portrait>(&seed)));

        // 两张图长度相同，仅修改时间和内容不同。
        let mut frames = Vec::new();
        for (index, color) in ["#ff0000", "#0000ff"].into_iter().enumerate() {
            std::fs::write(&path,format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="24"><rect width="16" height="24" fill="{color}"/></svg>"#)).unwrap();
            std::fs::File::open(&path)
                .unwrap()
                .set_modified(
                    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100 + index as u64),
                )
                .unwrap();
            let previous = Portrait::file(&path, None);
            expire();
            assert_ne!(previous, Portrait::file(&path, None));
            draw(&mut visual);
            assert!(visual.debug_bounds("avatar-generated").is_none());
            let key = Portrait::file(&path, None).unwrap();
            let tint = window.read_with(&visual, |v, _| v.1.unwrap()).unwrap();
            frames.push(visual.update(|w, cx| {
                assert!((tint.h - [0., 2. / 3.][index]).abs() < 0.001);
                assert_eq!(
                    cx.default_global::<super::AvatarCache>()
                        .0
                        .get_mut(&key)
                        .map(|entry| entry.accent),
                    Some(Some(tint))
                );
                assert!(cx.has_asset::<Portrait>(&key));
                w.get_asset::<Portrait>(&key, cx).unwrap().unwrap()
            }));
        }
        assert_ne!(frames[0].as_bytes(0), frames[1].as_bytes(0));
        visual.update(|_, cx| assert!(!cx.has_asset::<Portrait>(&seed), "淘汰后应释放解码缓存"));
    }
}
