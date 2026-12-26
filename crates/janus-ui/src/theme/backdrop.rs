//! Decode selected local artwork off the UI thread. Keep image opacity separate
//! from the native window material. Only paint behind opaque content surfaces.
use anyhow::{Result, ensure};
use gpui_kit::RenderImage;
use image::{ImageDecoder, ImageFormat, ImageReader, Limits};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Component, Path},
    sync::Arc,
};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 12_000_000;
pub const DEFAULT_OPACITY: u8 = 20;
// Preserve the first preset's old stable path for saved preferences.
pub(crate) const BUILTIN_ARTWORK: &str = "janus:default-glass";

pub(crate) struct Preset {
    pub path: &'static str,
    pub zh: &'static str,
    pub en: &'static str,
    bytes: &'static [u8],
    thumbnail: &'static [u8],
    preview: std::sync::OnceLock<Arc<gpui_kit::Image>>,
}
impl Preset {
    pub fn title(&self, english: bool) -> &'static str {
        if english { self.en } else { self.zh }
    }

    // Encoded thumbnail only: GPUI caches its small decoded texture independently.
    pub fn preview(&self) -> Arc<gpui_kit::Image> {
        self.preview
            .get_or_init(|| {
                Arc::new(gpui_kit::Image::from_bytes(
                    gpui_kit::ImageFormat::Jpeg,
                    self.thumbnail.to_vec(),
                ))
            })
            .clone()
    }
}
macro_rules! preset {
    ($path:expr, $zh:literal, $en:literal, $file:literal) => {
        Preset {
            path: $path,
            zh: $zh,
            en: $en,
            bytes: include_bytes!(concat!("../../../../assets/backgrounds/", $file, ".jpg")),
            thumbnail: include_bytes!(concat!(
                "../../../../assets/backgrounds/",
                $file,
                "-thumb.jpg"
            )),
            preview: std::sync::OnceLock::new(),
        }
    };
}
pub(crate) static PRESETS: [Preset; 4] = [
    preset!(BUILTIN_ARTWORK, "浅蓝", "Something Blue", "rem-01-powder"),
    preset!("janus:rem-blush", "樱粉", "Love in Bloom", "rem-02-blush"),
    preset!("janus:rem-ink", "深蓝", "After Midnight", "rem-03-ink"),
    preset!("janus:rem-butter", "奶黄", "First Dance", "rem-04-butter"),
];

pub(crate) fn builtin(path: &Path) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| path == Path::new(p.path))
}
pub(crate) fn is_builtin(path: &Path) -> bool {
    builtin(path).is_some()
}

pub fn opacity(percent: u8) -> f32 {
    f32::from(percent.clamp(5, 100)) / 100.
}

fn check_path(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "Expected absolute local path");
    #[cfg(windows)]
    {
        use std::path::Prefix;
        use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            anyhow::bail!("Missing drive")
        };
        let Prefix::Disk(letter) = prefix.kind() else {
            anyhow::bail!("Not a local disk path")
        };
        let root = [letter as u16, 58, 92, 0];
        // SAFETY: root is a live NUL-terminated drive root for this call.
        let drive = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        ensure!(
            matches!(drive, 2 | 3 | 6),
            "Expected removable, fixed or RAM drive"
        );
    }
    for part in path.components() {
        ensure!(
            !matches!(part, Component::ParentDir),
            "Unexpected parent path"
        );
        if let Component::Normal(name) = part {
            ensure!(!name.to_string_lossy().contains(':'), "Unexpected stream");
        }
    }
    Ok(())
}

/// Call via background_spawn on selection or restore; cache the result, not the path as an image URL.
#[derive(Clone)]
pub struct ArtworkImages {
    pub original: Arc<RenderImage>,
    pub original_bounds: [u32; 2],
    pub(crate) blurred: Arc<image::RgbaImage>,
    pub light: Arc<RenderImage>,
    pub dark: Arc<RenderImage>,
    pub light_bounds: [u32; 2],
    pub dark_bounds: [u32; 2],
    pub sigma: u8,
    pub mix: u8,
}

const GLASS_MAX_EDGE: u32 = 1920;
pub const DEFAULT_BLUR: u8 = 4;
pub const DEFAULT_RIM: u8 = 50;
pub const DEFAULT_MIX: u8 = 20;

fn frost(pixels: &image::RgbaImage, sigma: u8) -> image::RgbaImage {
    let (w, h) = pixels.dimensions();
    let scale = (GLASS_MAX_EDGE as f32 / w.max(h) as f32).min(1.);
    let (w, h) = (
        (w as f32 * scale).round().max(1.) as u32,
        (h as f32 * scale).round().max(1.) as u32,
    );
    let image = image::imageops::resize(pixels, w, h, image::imageops::FilterType::Triangle);
    image::imageops::blur(&image, f32::from(sigma.clamp(4, 48)))
}

/// Tone the cached blur itself rather than making the whole image disappear.
/// Per-channel linear tint retains hue and detail without introducing black or
/// white extremes that would wash out under the shell contrast limit.
fn toned(mut image: image::RgbaImage, dark: bool, mix: u8) -> image::RgbaImage {
    let mix = u16::from(mix.min(100));
    let original = 100 - mix;
    for pixel in image.pixels_mut() {
        for c in &mut pixel.0[..3] {
            let value = u16::from(*c);
            *c = if dark {
                ((value * original + 50) / 100) as u8
            } else {
                ((value * original + 255 * mix + 50) / 100) as u8
            };
        }
    }
    image
}

/// GPUI input pixels are BGRA. RGB extrema conservatively bound every
/// bilinearly sampled pixel as well as every channel after resizing.
fn rgb_bounds(image: &image::RgbaImage) -> [u32; 2] {
    let mut lo = [255u8; 3];
    let mut hi = [0u8; 3];
    for pixel in image.pixels().filter(|p| p.0[3] != 0) {
        for i in 0..3 {
            lo[i] = lo[i].min(pixel.0[2 - i]);
            hi[i] = hi[i].max(pixel.0[2 - i]);
        }
    }
    let pack = |v: [u8; 3]| (u32::from(v[0]) << 16) | (u32::from(v[1]) << 8) | u32::from(v[2]);
    if lo[0] > hi[0] {
        [0, 0xffffff]
    } else {
        [pack(lo), pack(hi)]
    }
}

/// The drawable image's extrema are cached, never scanned in render. Include
/// the underlying tint to bound transparent pixels and image interpolation.
/// A luminance interval containing a foreground cannot satisfy the floor.
pub fn glass_opacity(percent: u8, t: crate::ui::Tokens, stops: [u32; 2], bounds: [u32; 2]) -> f32 {
    use crate::ui::{contrast, luminance, mix_rgb};
    let max = u32::from(percent.clamp(5, 100));
    let safe = (0..=max)
        .rev()
        .find(|&amount| {
            let mut lo = 1.0f64;
            let mut hi = 0.0f64;
            let mut darkest = 0;
            let mut lightest = 0;
            for base in stops {
                for bg in [
                    base,
                    mix_rgb(base, bounds[0], amount),
                    mix_rgb(base, bounds[1], amount),
                ] {
                    let l = luminance(bg);
                    if l <= lo {
                        lo = l;
                        darkest = bg;
                    }
                    if l >= hi {
                        hi = l;
                        lightest = bg;
                    }
                }
            }
            [t.ink, t.ink_muted, t.accent].into_iter().all(|ink| {
                let l = luminance(ink);
                if l < lo {
                    contrast(ink, darkest) >= 4.5
                } else if l > hi {
                    contrast(ink, lightest) >= 4.5
                } else {
                    false
                }
            })
        })
        .unwrap_or(0);
    safe as f32 / 100.
}

pub fn load(path: &Path, sigma: u8, mix: u8) -> Result<ArtworkImages> {
    if let Some(preset) = builtin(path) {
        return load_bytes(preset.bytes, sigma, mix);
    }
    check_path(path)?;
    for parent in path
        .ancestors()
        .filter(|p| p.file_name().is_some())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let meta = parent.symlink_metadata()?;
        ensure!(!meta.is_symlink(), "Unexpected symlink");
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "Unexpected reparse point"
            );
        }
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_BYTES,
        "Expected image file up to 16 MiB"
    );
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Image too large");
    load_bytes(&bytes, sigma, mix)
}
fn load_bytes(bytes: &[u8], sigma: u8, mix: u8) -> Result<ArtworkImages> {
    let pixels = decode(bytes)?;
    let original_bounds = rgb_bounds(&pixels);
    let blurred = Arc::new(frost(&pixels, sigma));
    Ok(tone_assets(
        Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
        original_bounds,
        blurred,
        sigma,
        mix,
    ))
}

impl ArtworkImages {
    /// Tint edits reuse the bounded blur and original edge texture; no decoding or blur.
    pub(crate) fn retone(&self, mix: u8) -> Self {
        tone_assets(
            self.original.clone(),
            self.original_bounds,
            self.blurred.clone(),
            self.sigma,
            mix,
        )
    }
}

fn tone_assets(
    original: Arc<RenderImage>,
    original_bounds: [u32; 2],
    blurred: Arc<image::RgbaImage>,
    sigma: u8,
    mix: u8,
) -> ArtworkImages {
    let light = toned((*blurred).clone(), false, mix);
    let dark = toned((*blurred).clone(), true, mix);
    let light_bounds = rgb_bounds(&light);
    let dark_bounds = rgb_bounds(&dark);
    ArtworkImages {
        original,
        original_bounds,
        blurred,
        light: Arc::new(RenderImage::new(vec![image::Frame::new(light)])),
        dark: Arc::new(RenderImage::new(vec![image::Frame::new(dark)])),
        light_bounds,
        dark_bounds,
        sigma,
        mix,
    }
}

fn decode(bytes: &[u8]) -> Result<image::RgbaImage> {
    let format = image::guess_format(bytes)?;
    ensure!(
        matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
        ),
        "Expected PNG, JPEG or WebP"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(96 * 1024 * 1024);

    let mut input = ImageReader::with_format(Cursor::new(bytes), format);
    input.limits(limits);
    let decoder = input.into_decoder()?;
    let (w, h) = decoder.dimensions();
    ensure!(
        w <= MAX_EDGE && h <= MAX_EDGE && u64::from(w) * u64::from(h) <= MAX_PIXELS,
        "Image dimensions exceed limit"
    );
    let mut pixels = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
    // GPUI expects BGRA frames.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frost_is_bounded_and_changes_high_contrast_pixels() {
        let mut source = image::RgbaImage::from_pixel(2304, 16, image::Rgba([0, 0, 0, 255]));
        for x in 1152..2304 {
            for y in 0..16 {
                source.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let blurred = frost(&source, DEFAULT_BLUR);
        assert_eq!(blurred.width(), 1920);
        assert!(blurred.get_pixel(960, 8).0[0] > 0 && blurred.get_pixel(960, 8).0[0] < 255);
        assert_eq!(blurred.get_pixel(960, 8).0[3], 255);
        for t in [crate::ui::Tokens::LIGHT, crate::ui::Tokens::DARK] {
            let stops = crate::theme::material::glass_stops(&t, 100);
            assert!(glass_opacity(100, t, stops, [0, 0xffffff]) <= 1.0);
            assert!(glass_opacity(100, t, stops, [0, 0xffffff]) > 0.);
        }
    }
    #[test]
    fn actual_light_image_allows_more_than_extreme_image() {
        let t = crate::ui::Tokens::LIGHT;
        let stops = crate::theme::material::glass_stops(&t, 100);
        let sample = image::RgbaImage::from_pixel(4, 4, image::Rgba([239, 230, 220, 255]));
        assert_eq!(rgb_bounds(&sample), [0xdce6ef, 0xdce6ef]);
        let safe = glass_opacity(100, t, stops, rgb_bounds(&sample));
        assert!(safe > glass_opacity(100, t, stops, [0, 0xffffff]));
        assert!(safe > 0.8);
    }
    #[test]
    fn theme_tint_preserves_wallpaper_color_and_contrast() {
        let mut image = image::RgbaImage::from_pixel(2, 1, image::Rgba([0, 0, 0, 255]));
        image.put_pixel(1, 0, image::Rgba([220, 90, 40, 255]));
        for (dark, t) in [
            (false, crate::ui::Tokens::LIGHT),
            (true, crate::ui::Tokens::DARK),
        ] {
            let output = toned(image.clone(), dark, DEFAULT_MIX);
            assert_ne!(output.get_pixel(0, 0), output.get_pixel(1, 0));
            assert_eq!(output.get_pixel(1, 0).0[3], 255);
            let stops = crate::theme::material::glass_stops(&t, 100);
            assert!(
                glass_opacity(100, t, stops, rgb_bounds(&output))
                    > glass_opacity(100, t, stops, [0, 0xffffff])
            );
        }
    }
    #[test]
    fn first_layer_visibility_preserves_colour_and_is_monotonic() {
        let image = image::RgbaImage::from_fn(2, 1, |x, _| {
            image::Rgba(if x == 0 {
                [0, 0, 0, 255]
            } else {
                [255, 255, 255, 255]
            })
        });
        for (dark, t, mix, expected_span) in [
            (false, crate::ui::Tokens::LIGHT, 50, 127),
            (true, crate::ui::Tokens::DARK, 50, 128),
            (false, crate::ui::Tokens::LIGHT, DEFAULT_MIX, 204),
            (true, crate::ui::Tokens::DARK, DEFAULT_MIX, 204),
        ] {
            let texture = toned(image.clone(), dark, mix);
            let span = texture.get_pixel(1, 0).0[0] - texture.get_pixel(0, 0).0[0];
            assert_eq!(span, expected_span);
            let stops = crate::theme::material::glass_stops(&t, 100);
            let bounds = rgb_bounds(&texture);
            let low = glass_opacity(5, t, stops, bounds);
            let mid = glass_opacity(50, t, stops, bounds);
            let high = glass_opacity(100, t, stops, bounds);
            assert!(0.0 < low && low <= mid && mid <= high);
            for base in stops {
                for endpoint in bounds {
                    let bg = crate::ui::mix_rgb(base, endpoint, (high * 100.).round() as u32);
                    for ink in [t.ink, t.ink_muted, t.accent] {
                        assert!(crate::ui::contrast(ink, bg) >= 4.5);
                    }
                }
            }
        }
    }
    #[test]
    fn new_glass_keeps_more_wallpaper_after_contrast_protection() {
        use crate::ui::{Tokens, mix_rgb};
        let pixels = image::RgbaImage::from_fn(2, 1, |x, _| {
            let c = x as u8 * 255;
            image::Rgba([c, c, c, 255])
        });
        for (dark, t) in [(false, Tokens::LIGHT), (true, Tokens::DARK)] {
            let old = [
                mix_rgb(t.surface, if dark { 0 } else { 0xffffff }, 45),
                mix_rgb(t.surface, t.background, 70),
            ];
            let current = crate::theme::material::glass_stops(&t, 100);
            let visible_span = |mix, stops| {
                let texture = toned(pixels.clone(), dark, mix);
                let span = texture.get_pixel(1, 0)[0] - texture.get_pixel(0, 0)[0];
                f32::from(span) * glass_opacity(100, t, stops, rgb_bounds(&texture))
            };
            assert!(visible_span(DEFAULT_MIX, current) > visible_span(50, old));
        }
    }
    #[test]
    fn mix_endpoints_and_midpoint_preserve_alpha() {
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([20, 100, 220, 180]));
        for dark in [false, true] {
            assert_eq!(toned(image.clone(), dark, 0), image);
            let mid = toned(image.clone(), dark, 50);
            assert_eq!(
                mid.get_pixel(0, 0).0,
                if dark {
                    [10, 50, 110, 180]
                } else {
                    [138, 178, 238, 180]
                }
            );
            assert_eq!(
                toned(image.clone(), dark, 100).get_pixel(0, 0).0,
                if dark {
                    [0, 0, 0, 180]
                } else {
                    [255, 255, 255, 180]
                }
            );
        }
    }
    #[test]
    fn embedded_default_decodes_without_machine_path() {
        let a = load(Path::new(BUILTIN_ARTWORK), DEFAULT_BLUR, DEFAULT_MIX).unwrap();
        assert_eq!((a.sigma, a.mix), (DEFAULT_BLUR, DEFAULT_MIX));
        assert!(a.blurred.width() > 1 && a.blurred.height() > 1);
        assert!(PRESETS[0].bytes.len() < MAX_BYTES as usize);
        assert!(!is_builtin(Path::new("janus:other")));
    }
    #[test]
    fn all_presets_are_distinct_and_have_bounded_cached_previews() {
        let mut ids = std::collections::HashSet::new();
        let mut fingerprints = std::collections::HashSet::new();
        for p in &PRESETS {
            assert!(ids.insert(p.path));
            assert!(fingerprints.insert(p.bytes));
            assert!(p.bytes.len() < 2 * 1024 * 1024);
            let preview = decode(p.thumbnail).unwrap();
            assert_eq!(preview.dimensions(), (256, 144));
            assert!(Arc::ptr_eq(&p.preview(), &p.preview()));
            let artwork = load(Path::new(p.path), DEFAULT_BLUR, DEFAULT_MIX).unwrap();
            assert_eq!(artwork.blurred.dimensions(), (1920, 1080));
            assert_eq!(artwork.sigma, DEFAULT_BLUR);
            assert_eq!(artwork.mix, DEFAULT_MIX);
        }
        assert_eq!(
            builtin(Path::new(BUILTIN_ARTWORK)).unwrap().en,
            "Something Blue"
        );
        assert!(!is_builtin(Path::new("janus:unknown")));
    }
    #[test]
    fn retone_reuses_original_and_blur_cache() {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([20, 80, 140, 255]));
        let original = Arc::new(RenderImage::new(vec![image::Frame::new(pixels.clone())]));
        let blurred = Arc::new(pixels);
        let cached = tone_assets(original, rgb_bounds(&blurred), blurred, 8, 50);
        let updated = cached.retone(0);
        assert!(Arc::ptr_eq(&cached.original, &updated.original));
        assert!(Arc::ptr_eq(&cached.blurred, &updated.blurred));
        assert_eq!((updated.mix, updated.sigma), (0, 8));
        assert_ne!(cached.light_bounds, updated.light_bounds);
    }
    #[test]
    fn channels_and_limits() {
        let png = |width| {
            let mut buf = Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(width, 1, image::Rgba([1, 2, 3, 4]))
                .write_to(&mut buf, ImageFormat::Png)
                .unwrap();
            buf.into_inner()
        };
        assert_eq!(decode(&png(1)).unwrap().as_raw(), &[3, 2, 1, 4]);
        assert!(decode(&png(MAX_EDGE + 1)).is_err());
        assert!(decode(b"GIF89a").is_err());
        assert!(decode(b"<svg/>").is_err());
    }
    #[test]
    fn local_only() {
        assert!(check_path(Path::new("pic.png")).is_err());
        assert!(check_path(Path::new("https://example.org/a.png")).is_err());
        #[cfg(windows)]
        assert!(check_path(Path::new(r"\\host\dir\a.png")).is_err());
    }
    #[test]
    fn independent_opacity() {
        assert_eq!(
            (opacity(0), opacity(DEFAULT_OPACITY), opacity(255)),
            (0.05, 0.2, 1.)
        );
    }
}
