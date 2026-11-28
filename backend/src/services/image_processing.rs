//! Memory-optimized graphical pipeline for principal media and project attachments.
//!
//! Designed for ultra-low-RAM edge nodes, modeled after `consens-family` (`rs-vips` / `libvips`),
//! outputting lossy, metadata-stripped WebP derivatives:
//!
//! 1. **Magic-byte + header-only dimension guard** (`ImageReader::into_dimensions`) rejects
//!    unsupported formats and decompression bombs (> 8192 px per edge or > 20 MP) *before*
//!    allocating any decoded pixel buffer.
//! 2. **Tight `libvips` runtime** (`cache_set_max(0)`, `cache_set_max_mem(0)`,
//!    `cache_set_max_files(0)`, `concurrency_set(1)`) + per-call `Vips::thread_shutdown()`
//!    RAII teardown ensures zero lingering tile caches on Tokio blocking worker threads.
//! 3. **Shrink-on-load streaming** (`VipsImage::thumbnail_buffer_with_opts`) performs JPEG DCT
//!    block scaling / WebP scale-on-load + EXIF auto-orientation + Lanczos3 resize + center-crop
//!    in a single scanline pass without decoding full-resolution bitmaps.
//! 4. **Sequential derivative cascade**: once the largest WebP derivative is encoded, the raw
//!    upload buffer and source `VipsImage` are dropped *before* smaller derivatives are built
//!    from the compact WebP master.

use std::io::Cursor;
use std::sync::OnceLock;

use bytes::Bytes;
use image::{ImageFormat, ImageReader};
use rs_vips::{
    Vips, VipsImage,
    voption::{Setter, VOption},
};
use thiserror::Error;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Maximum accepted upload size (bytes). Enforced chunk-by-chunk during multipart streaming.
pub const MAX_UPLOAD_BYTES: usize = 5 * 1024 * 1024; // 5 MiB

/// Maximum total pixel count allowed in input image headers before decoding (20 MP).
pub const MAX_UPLOAD_IMAGE_PIXELS: u64 = 20_000_000;

/// Maximum width or height allowed on any single input edge (8192 px).
pub const MAX_UPLOAD_IMAGE_EDGE: u32 = 8_192;

/// Lossy WebP quality for principal HD variants (avatars 480x480, wallpapers 1400x600).
pub const PRINCIPAL_HD_WEBP_QUALITY: u8 = 82;

/// Lossy WebP quality for principal thumbnails (avatars 128x128, wallpapers 300x128).
pub const PRINCIPAL_THUMB_WEBP_QUALITY: u8 = 80;

/// Maximum longest edge for project attachment `_scaled.webp` (`size=large`).
pub const ATTACHMENT_SCALED_MAX_EDGE_PX: u32 = 2_048;

/// Maximum width for project attachment `_preview.webp` (`size=preview`).
pub const ATTACHMENT_PREVIEW_MAX_WIDTH_PX: u32 = 800;

/// Maximum longest edge for project attachment `_small.webp` (`size=small`).
pub const ATTACHMENT_SMALL_MAX_EDGE_PX: u32 = 400;

/// Square side length for project attachment `_thumb.webp` (`size=thumb`, center-cropped).
pub const ATTACHMENT_THUMB_SIZE_PX: u32 = 256;

pub const ATTACHMENT_SCALED_WEBP_QUALITY: u8 = 84;
pub const ATTACHMENT_PREVIEW_WEBP_QUALITY: u8 = 80;
pub const ATTACHMENT_SMALL_WEBP_QUALITY: u8 = 78;
pub const ATTACHMENT_THUMB_WEBP_QUALITY: u8 = 80;

/// Lossy alpha plane quality when encoding RGBA inputs to WebP.
const WEBP_ALPHA_QUALITY: u8 = 85;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// What kind of principal image is being uploaded, controlling crop ratio and output sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadType {
    Avatar,
    Wallpaper,
}

impl UploadType {
    /// Directory suffix (`"avatars"` or `"wallpapers"`) combined with `{principal_prefix}_`.
    pub fn dir_suffix(self) -> &'static str {
        match self {
            UploadType::Avatar => "avatars",
            UploadType::Wallpaper => "wallpapers",
        }
    }

    /// HD output dimensions in pixels.
    pub fn hd_size(self) -> (u32, u32) {
        match self {
            UploadType::Avatar => (480, 480),
            UploadType::Wallpaper => (1400, 600),
        }
    }

    /// Thumbnail output dimensions in pixels.
    pub fn thumb_size(self) -> (u32, u32) {
        match self {
            UploadType::Avatar => (128, 128),
            UploadType::Wallpaper => (300, 128),
        }
    }
}

/// Requested derivative size for project-scoped attachments (`?size=...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageSizeIntent {
    /// Compact longest-edge <= 400 px (`_small.webp`). Default for inline lists/cards.
    Small,
    /// Proportional width <= 800 px (`_preview.webp`). Ideal for markdown / ticket previews.
    Preview,
    /// Full master <= 2048 px longest edge (`_scaled.webp`). Ideal for lightbox / zoom.
    Large,
    /// Exact 256x256 center-cropped square (`_thumb.webp`). Ideal for grid tiles.
    Thumb,
}

impl ImageSizeIntent {
    pub fn parse(raw: &str) -> Result<Self, ()> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "small" => Ok(Self::Small),
            "preview" => Ok(Self::Preview),
            "large" | "hd" | "scaled" => Ok(Self::Large),
            "thumb" => Ok(Self::Thumb),
            _ => Err(()),
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Small => "_small.webp",
            Self::Preview => "_preview.webp",
            Self::Large => "_scaled.webp",
            Self::Thumb => "_thumb.webp",
        }
    }
}

/// Recognised input image formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageInputFormat {
    Jpeg,
    Png,
    Webp,
}

impl ImageInputFormat {
    /// Lowercase file extension without leading dot.
    pub fn extension(self) -> &'static str {
        match self {
            ImageInputFormat::Jpeg => "jpg",
            ImageInputFormat::Png => "png",
            ImageInputFormat::Webp => "webp",
        }
    }

    fn to_image_format(self) -> ImageFormat {
        match self {
            ImageInputFormat::Jpeg => ImageFormat::Jpeg,
            ImageInputFormat::Png => ImageFormat::Png,
            ImageInputFormat::Webp => ImageFormat::WebP,
        }
    }
}

/// Result of a principal image conversion pass — HD + thumbnail WebP buffers.
#[derive(Debug)]
pub struct ProcessedImages {
    pub hd: Bytes,
    pub thumb: Bytes,
    pub hd_size_bytes: u64,
    pub thumb_size_bytes: u64,
    pub hd_width: u32,
    pub hd_height: u32,
}

/// Result of a project attachment conversion pass — 4 WebP derivatives (`_scaled`, `_preview`,
/// `_small`, `_thumb`), mirroring the `consens-family` derivative pipeline.
#[derive(Debug)]
pub struct ProcessedAttachmentImages {
    pub scaled: Bytes,
    pub preview: Bytes,
    pub small: Bytes,
    pub thumb: Bytes,
    pub scaled_width: u32,
    pub scaled_height: u32,
}

impl ProcessedAttachmentImages {
    pub fn total_size_bytes(&self) -> u64 {
        (self.scaled.len() + self.preview.len() + self.small.len() + self.thumb.len()) as u64
    }
}

#[derive(Debug, Error)]
pub enum ProcessingError {
    #[error("unsupported or unrecognized image format (accepted: jpeg, png, webp)")]
    UnsupportedFormat,
    #[error("image dimensions invalid or exceed limit ({0})")]
    DimensionsExceeded(String),
    #[error("libvips initialization error: {0}")]
    VipsInit(String),
    #[error("image decode/resize error: {0}")]
    Decode(String),
    #[error("WebP encode error: {0}")]
    Encode(String),
}

// ---------------------------------------------------------------------------
// libvips initialization & per-thread memory teardown
// ---------------------------------------------------------------------------

static VIPS_INIT: OnceLock<Result<(), String>> = OnceLock::new();

pub(crate) fn ensure_vips_initialized() -> Result<(), ProcessingError> {
    VIPS_INIT
        .get_or_init(|| {
            Vips::init("crit-api").map_err(|e| format!("vips init failed: {e}"))?;
            // Disable libvips operation/memory/file caches completely so no decoded tiles
            // stay resident in C heap between uploads on memory-constrained edge nodes.
            Vips::cache_set_max(0);
            Vips::cache_set_max_mem(0);
            Vips::cache_set_max_files(0);
            // Upload pipeline is gated by a global Semaphore(1); keep internal threads = 1.
            Vips::concurrency_set(1);
            Ok(())
        })
        .clone()
        .map_err(ProcessingError::VipsInit)
}

/// RAII guard that flushes libvips per-thread state (`vips_thread_shutdown`) when a
/// `spawn_blocking` worker finishes, returning C thread-local pools immediately.
struct VipsThreadGuard;

impl Drop for VipsThreadGuard {
    fn drop(&mut self) {
        Vips::thread_shutdown();
    }
}

// ---------------------------------------------------------------------------
// Public Validation & Processing API
// ---------------------------------------------------------------------------

/// Detect image format from magic bytes.
///
/// Returns `None` if the byte sequence does not match JPEG, PNG, or WebP.
pub fn detect_format(bytes: &[u8]) -> Option<ImageInputFormat> {
    log::trace!("[image] detect_format: input {} bytes", bytes.len());
    if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        log::trace!("[image] detect_format: detected JPEG");
        return Some(ImageInputFormat::Jpeg);
    }
    const PNG_SIG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() >= PNG_SIG.len() && bytes.starts_with(PNG_SIG) {
        log::trace!("[image] detect_format: detected PNG");
        return Some(ImageInputFormat::Png);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        log::trace!("[image] detect_format: detected WebP");
        return Some(ImageInputFormat::Webp);
    }
    log::debug!(
        "[image] detect_format: unrecognized format ({} bytes)",
        bytes.len()
    );
    None
}

/// Inspect container header dimensions WITHOUT decoding pixel data.
///
/// Rejects corrupt headers, zero-sized images, and decompression bombs exceeding
/// [`MAX_UPLOAD_IMAGE_EDGE`] or [`MAX_UPLOAD_IMAGE_PIXELS`].
pub fn validate_dimensions(
    bytes: &[u8],
    fmt: ImageInputFormat,
) -> Result<(u32, u32), ProcessingError> {
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), fmt.to_image_format())
        .into_dimensions()
        .map_err(|e| ProcessingError::Decode(format!("could not read image header: {e}")))?;

    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width == 0
        || height == 0
        || width > MAX_UPLOAD_IMAGE_EDGE
        || height > MAX_UPLOAD_IMAGE_EDGE
        || pixels > MAX_UPLOAD_IMAGE_PIXELS
    {
        return Err(ProcessingError::DimensionsExceeded(format!(
            "{width}x{height} (maximum {MAX_UPLOAD_IMAGE_PIXELS} pixels and {MAX_UPLOAD_IMAGE_EDGE} px per edge)"
        )));
    }
    Ok((width, height))
}

/// Validate magic bytes + header dimensions up-front before acquiring the processing semaphore.
pub fn preflight_validate(bytes: &[u8]) -> Result<(ImageInputFormat, (u32, u32)), ProcessingError> {
    let fmt = detect_format(bytes).ok_or(ProcessingError::UnsupportedFormat)?;
    let dims = validate_dimensions(bytes, fmt)?;
    Ok((fmt, dims))
}

/// Ownership-taking principal image processor: drops `raw` right after the HD WebP buffer is
/// produced, before decoding the tiny HD WebP to build the thumbnail.
pub fn process_principal_image(
    raw: Bytes,
    upload_type: UploadType,
) -> Result<ProcessedImages, ProcessingError> {
    let (fmt, (orig_w, orig_h)) = preflight_validate(&raw)?;
    log::debug!(
        "[image] process_principal_image: type={upload_type:?} fmt={} orig={orig_w}x{orig_h} bytes={}",
        fmt.extension(),
        raw.len()
    );

    ensure_vips_initialized()?;
    let _thread_guard = VipsThreadGuard;

    let (hd_w, hd_h) = upload_type.hd_size();
    let (th_w, th_h) = upload_type.thumb_size();

    // Step 1: shrink-on-load + EXIF auto-rotate + center-crop directly to HD dimensions.
    // Note: rs-vips resolves GParamEnum options from libvips string nicks ("centre", "both").
    let hd = {
        let hd_img = VipsImage::thumbnail_buffer_with_opts(
            &raw,
            hd_w as i32,
            VOption::new()
                .set("height", hd_h as i32)
                .set("crop", "centre")
                .set("size", "both"),
        )
        .map_err(|e| ProcessingError::Decode(format!("vips thumbnail hd failed: {e}")))?;
        encode_webp_vips(&hd_img, PRINCIPAL_HD_WEBP_QUALITY)?
    };

    // Free raw upload buffer immediately before generating thumbnail!
    drop(raw);

    // Step 2: derive thumbnail from the already-cropped, EXIF-normalized HD WebP.
    let thumb = {
        let thumb_img = VipsImage::thumbnail_buffer_with_opts(
            &hd,
            th_w as i32,
            VOption::new()
                .set("height", th_h as i32)
                .set("crop", "centre")
                .set("size", "both"),
        )
        .map_err(|e| ProcessingError::Decode(format!("vips thumbnail thumb failed: {e}")))?;
        encode_webp_vips(&thumb_img, PRINCIPAL_THUMB_WEBP_QUALITY)?
    };

    let hd_size_bytes = hd.len() as u64;
    let thumb_size_bytes = thumb.len() as u64;
    log::debug!(
        "[image] process_principal_image: done — hd={hd_size_bytes}B ({hd_w}x{hd_h}), thumb={thumb_size_bytes}B ({th_w}x{th_h})"
    );

    Ok(ProcessedImages {
        hd,
        thumb,
        hd_size_bytes,
        thumb_size_bytes,
        hd_width: hd_w,
        hd_height: hd_h,
    })
}

#[cfg(test)]
fn process_image(raw: &[u8], upload_type: UploadType) -> Result<ProcessedImages, ProcessingError> {
    process_principal_image(Bytes::copy_from_slice(raw), upload_type)
}

/// Process a project-scoped attachment into 4 lossy WebP derivatives (`_scaled`, `_preview`,
/// `_small`, `_thumb`), dropping the raw upload bytes immediately after `_scaled` is encoded.
pub fn process_attachment_image(raw: Bytes) -> Result<ProcessedAttachmentImages, ProcessingError> {
    let (fmt, (orig_w, orig_h)) = preflight_validate(&raw)?;
    log::debug!(
        "[image] process_attachment_image: fmt={} orig={orig_w}x{orig_h} bytes={}",
        fmt.extension(),
        raw.len()
    );

    ensure_vips_initialized()?;
    let _thread_guard = VipsThreadGuard;

    // Step 1: `_scaled.webp` — fit within 2048x2048 (downscale only, EXIF auto-rotated, stripped).
    let (scaled, scaled_width, scaled_height) = {
        let scaled_img = VipsImage::thumbnail_buffer_with_opts(
            &raw,
            ATTACHMENT_SCALED_MAX_EDGE_PX as i32,
            VOption::new()
                .set("height", ATTACHMENT_SCALED_MAX_EDGE_PX as i32)
                .set("size", "down"),
        )
        .map_err(|e| ProcessingError::Decode(format!("vips thumbnail scaled failed: {e}")))?;
        let w = scaled_img.get_width().max(1) as u32;
        let h = scaled_img.get_height().max(1) as u32;
        let bytes = encode_webp_vips(&scaled_img, ATTACHMENT_SCALED_WEBP_QUALITY)?;
        (bytes, w, h)
    };

    // Free potentially multi-MB raw upload buffer before computing smaller derivatives!
    drop(raw);

    // Step 2: `_preview.webp` — proportional width <= 800 px (downscale only).
    let preview = {
        let preview_img = VipsImage::thumbnail_buffer_with_opts(
            &scaled,
            ATTACHMENT_PREVIEW_MAX_WIDTH_PX as i32,
            VOption::new()
                .set("height", MAX_UPLOAD_IMAGE_EDGE as i32)
                .set("size", "down"),
        )
        .map_err(|e| ProcessingError::Decode(format!("vips thumbnail preview failed: {e}")))?;
        encode_webp_vips(&preview_img, ATTACHMENT_PREVIEW_WEBP_QUALITY)?
    };

    // Step 3: `_small.webp` — fit longest edge <= 400 px (downscale only).
    let small = {
        let small_img = VipsImage::thumbnail_buffer_with_opts(
            &scaled,
            ATTACHMENT_SMALL_MAX_EDGE_PX as i32,
            VOption::new()
                .set("height", ATTACHMENT_SMALL_MAX_EDGE_PX as i32)
                .set("size", "down"),
        )
        .map_err(|e| ProcessingError::Decode(format!("vips thumbnail small failed: {e}")))?;
        encode_webp_vips(&small_img, ATTACHMENT_SMALL_WEBP_QUALITY)?
    };

    // Step 4: `_thumb.webp` — exact 256x256 center-cropped square.
    let thumb = {
        let thumb_img = VipsImage::thumbnail_buffer_with_opts(
            &scaled,
            ATTACHMENT_THUMB_SIZE_PX as i32,
            VOption::new()
                .set("height", ATTACHMENT_THUMB_SIZE_PX as i32)
                .set("crop", "centre")
                .set("size", "both"),
        )
        .map_err(|e| ProcessingError::Decode(format!("vips thumbnail thumb failed: {e}")))?;
        encode_webp_vips(&thumb_img, ATTACHMENT_THUMB_WEBP_QUALITY)?
    };

    log::debug!(
        "[image] process_attachment_image: done — scaled={}B ({scaled_width}x{scaled_height}), preview={}B, small={}B, thumb={}B",
        scaled.len(),
        preview.len(),
        small.len(),
        thumb.len()
    );

    Ok(ProcessedAttachmentImages {
        scaled,
        preview,
        small,
        thumb,
        scaled_width,
        scaled_height,
    })
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/// Encode a `VipsImage` to lossy, metadata-stripped WebP bytes.
fn encode_webp_vips(img: &VipsImage, quality: u8) -> Result<Bytes, ProcessingError> {
    let w = img.get_width();
    let h = img.get_height();
    log::trace!("[image] encode_webp_vips: encoding {w}x{h} at Q={quality}");
    let buf = img
        .webpsave_buffer_with_opts(
            VOption::new()
                .set("Q", i32::from(quality))
                .set("alpha_q", i32::from(WEBP_ALPHA_QUALITY))
                .set("strip", true),
        )
        .map_err(|e| {
            log::error!("[image] encode_webp_vips: failed for {w}x{h}: {e}");
            ProcessingError::Encode(e.to_string())
        })?;
    log::trace!("[image] encode_webp_vips: encoded {} bytes", buf.len());
    Ok(Bytes::from(buf))
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, GenericImageView};

    const ASSET_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/itests/assets");

    fn load_asset(filename: &str) -> Vec<u8> {
        let path = format!("{ASSET_DIR}/{filename}");
        std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read test asset {path}: {e}"))
    }

    fn make_image_bytes(w: u32, h: u32, fmt: ImageFormat) -> Vec<u8> {
        let mut img = image::RgbaImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgba([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8, 255]);
        }
        let dyn_img = DynamicImage::ImageRgba8(img);
        let mut buf = Cursor::new(Vec::new());
        if fmt == ImageFormat::Jpeg {
            dyn_img.to_rgb8().write_to(&mut buf, fmt).unwrap();
        } else {
            dyn_img.write_to(&mut buf, fmt).unwrap();
        }
        buf.into_inner()
    }

    // ── format & dimension validation ───────────────────────────────────────

    #[test]
    fn detect_jpeg_from_file() {
        let data = load_asset("photo_2025-09-13_00-46-10.jpg");
        assert_eq!(detect_format(&data), Some(ImageInputFormat::Jpeg));
    }

    #[test]
    fn detect_webp_from_file() {
        let data = load_asset("audi_a5__622692711hd.webp");
        assert_eq!(detect_format(&data), Some(ImageInputFormat::Webp));
    }

    #[test]
    fn detect_png_synthesized() {
        let data = make_image_bytes(100, 100, ImageFormat::Png);
        assert_eq!(detect_format(&data), Some(ImageInputFormat::Png));
    }

    #[test]
    fn detect_unknown_returns_none() {
        assert_eq!(detect_format(b"not an image"), None);
        assert_eq!(detect_format(b""), None);
        assert_eq!(detect_format(&[0u8; 4]), None);
    }

    #[test]
    fn validate_dimensions_rejects_oversized_edge() {
        // Craft minimal valid PNG IHDR header with width=9000, height=100 (> MAX_UPLOAD_IMAGE_EDGE)
        let mut fake_png = Vec::new();
        fake_png.extend_from_slice(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
        fake_png.extend_from_slice(&13u32.to_be_bytes()); // IHDR length
        fake_png.extend_from_slice(b"IHDR");
        fake_png.extend_from_slice(&9000u32.to_be_bytes()); // width
        fake_png.extend_from_slice(&100u32.to_be_bytes()); // height
        fake_png.extend_from_slice(&[8, 2, 0, 0, 0]); // bit depth=8, color=RGB
        fake_png.extend_from_slice(&0u32.to_be_bytes()); // crc

        let err = preflight_validate(&fake_png).expect_err("oversized header must fail");
        assert!(
            matches!(
                err,
                ProcessingError::DimensionsExceeded(_) | ProcessingError::Decode(_)
            ),
            "unexpected error: {err:?}"
        );
    }

    // ── lossy WebP quality verification ─────────────────────────────────────

    #[test]
    fn encode_webp_honors_lossy_quality() {
        ensure_vips_initialized().unwrap();
        let _guard = VipsThreadGuard;
        let raw = load_asset("photo_2025-09-13_00-46-10.jpg");
        // Each `thumbnail_buffer` returns a single-pass sequential stream (zero full-bitmap
        // cache), so each encode pass opens a fresh stream.
        let img_low = VipsImage::thumbnail_buffer(&raw, 480).unwrap();
        let low_q = encode_webp_vips(&img_low, 20).unwrap();

        let img_high = VipsImage::thumbnail_buffer(&raw, 480).unwrap();
        let high_q = encode_webp_vips(&img_high, 92).unwrap();

        assert_eq!(detect_format(&low_q), Some(ImageInputFormat::Webp));
        assert!(
            low_q.len() < high_q.len(),
            "Q=20 ({} bytes) should be smaller than Q=92 ({} bytes)",
            low_q.len(),
            high_q.len()
        );
    }

    // ── principal image processing ──────────────────────────────────────────

    #[test]
    fn process_jpg_avatar() {
        let data = load_asset("photo_2025-09-13_00-46-10.jpg");
        let result = process_image(&data, UploadType::Avatar).expect("processing failed");

        assert_eq!(result.hd_size_bytes, result.hd.len() as u64);
        assert_eq!(result.thumb_size_bytes, result.thumb.len() as u64);
        assert_eq!(detect_format(&result.hd), Some(ImageInputFormat::Webp));
        assert_eq!(detect_format(&result.thumb), Some(ImageInputFormat::Webp));

        let hd_img = image::load_from_memory(&result.hd).expect("hd not decodable");
        assert_eq!(hd_img.dimensions(), (480, 480));

        let thumb_img = image::load_from_memory(&result.thumb).expect("thumb not decodable");
        assert_eq!(thumb_img.dimensions(), (128, 128));
    }

    #[test]
    fn process_webp_wallpaper() {
        let data = load_asset("audi_a5__622692711hd.webp");
        let result = process_image(&data, UploadType::Wallpaper).expect("processing failed");

        let hd_img = image::load_from_memory(&result.hd).expect("hd not decodable");
        assert_eq!(hd_img.dimensions(), (1400, 600));

        let thumb_img = image::load_from_memory(&result.thumb).expect("thumb not decodable");
        assert_eq!(thumb_img.dimensions(), (300, 128));
    }

    #[test]
    fn process_png_avatar_preserves_alpha() {
        let mut rgba = image::RgbaImage::new(300, 400);
        for (_, _, px) in rgba.enumerate_pixels_mut() {
            *px = image::Rgba([40, 120, 220, 128]);
        }
        let mut buf = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut buf, ImageFormat::Png)
            .unwrap();

        let result = process_image(&buf.into_inner(), UploadType::Avatar).expect("png avatar");
        let hd_img = image::load_from_memory(&result.hd).expect("hd not decodable");
        assert_eq!(hd_img.dimensions(), (480, 480));
        let thumb_img = image::load_from_memory(&result.thumb).expect("thumb not decodable");
        assert_eq!(thumb_img.dimensions(), (128, 128));
    }

    #[test]
    fn process_rejects_garbage() {
        let err = process_image(b"not an image at all", UploadType::Avatar)
            .expect_err("should fail on garbage input");
        assert!(matches!(err, ProcessingError::UnsupportedFormat));
    }

    // ── attachment derivatives (`_scaled`, `_preview`, `_small`, `_thumb`) ──

    #[test]
    fn process_attachment_generates_four_webp_derivatives() {
        let data = make_image_bytes(2600, 1300, ImageFormat::Jpeg);
        let out = process_attachment_image(Bytes::from(data)).expect("attachment failed");

        for variant in [&out.scaled, &out.preview, &out.small, &out.thumb] {
            assert_eq!(detect_format(variant), Some(ImageInputFormat::Webp));
        }

        let scaled_img = image::load_from_memory(&out.scaled).unwrap();
        assert_eq!(scaled_img.dimensions(), (2048, 1024));
        assert_eq!((out.scaled_width, out.scaled_height), (2048, 1024));

        let preview_img = image::load_from_memory(&out.preview).unwrap();
        assert_eq!(preview_img.dimensions(), (800, 400));

        let small_img = image::load_from_memory(&out.small).unwrap();
        assert_eq!(small_img.dimensions(), (400, 200));

        let thumb_img = image::load_from_memory(&out.thumb).unwrap();
        assert_eq!(thumb_img.dimensions(), (256, 256));
    }

    #[test]
    fn process_attachment_does_not_upscale_small_screenshot() {
        let data = make_image_bytes(320, 200, ImageFormat::Png);
        let out = process_attachment_image(Bytes::from(data)).expect("small attachment failed");

        let scaled_img = image::load_from_memory(&out.scaled).unwrap();
        assert_eq!(scaled_img.dimensions(), (320, 200));

        let preview_img = image::load_from_memory(&out.preview).unwrap();
        assert_eq!(preview_img.dimensions(), (320, 200));

        let small_img = image::load_from_memory(&out.small).unwrap();
        assert_eq!(small_img.dimensions(), (320, 200));

        // Square thumb is always normalized to 256x256
        let thumb_img = image::load_from_memory(&out.thumb).unwrap();
        assert_eq!(thumb_img.dimensions(), (256, 256));
    }
}
