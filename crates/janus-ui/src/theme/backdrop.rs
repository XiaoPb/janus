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
pub fn load(path: &Path) -> Result<Arc<RenderImage>> {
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
    let pixels = decode(&bytes)?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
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
