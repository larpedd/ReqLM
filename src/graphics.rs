//! Terminal graphics protocol support for displaying image thumbnails.
//!
//! Supports Sixel and Kitty graphics protocols with automatic detection.

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat};
use ratatui_image::picker::{Picker, ProtocolType};
use std::sync::OnceLock;

/// Thumbnail dimensions in terminal cells.
pub const THUMBNAIL_WIDTH: u16 = 16;
pub const THUMBNAIL_HEIGHT: u16 = 8;

/// Cached graphics picker, initialized once on first use.
static PICKER: OnceLock<Option<Picker>> = OnceLock::new();

/// Graphics protocol capability detected for this terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum GraphicsProtocol {
    /// Kitty graphics protocol (most capable).
    Kitty,
    /// Sixel graphics (widely supported).
    Sixel,
    /// iTerm2 inline images.
    ITerm2,
    /// Halfblocks fallback (unicode).
    Halfblocks,
    /// No graphics support.
    None,
}

/// Initialize and return the graphics picker for this terminal.
/// Returns None if no graphics protocol is available.
pub fn get_picker() -> Option<Picker> {
    PICKER
        .get_or_init(|| {
            // Try to create a picker with protocol detection.
            // ratatui-image will auto-detect the best protocol.
            match Picker::from_query_stdio() {
                Ok(picker) => Some(picker),
                Err(_) => {
                    // Fallback: try fontsize-based picker with halfblocks
                    Some(Picker::from_fontsize((8, 16)))
                }
            }
        })
        .clone()
}

/// Detect which graphics protocol is available.
#[allow(dead_code)]
pub fn detect_protocol() -> GraphicsProtocol {
    if let Some(picker) = get_picker() {
        match picker.protocol_type() {
            ProtocolType::Kitty => GraphicsProtocol::Kitty,
            ProtocolType::Sixel => GraphicsProtocol::Sixel,
            ProtocolType::Iterm2 => GraphicsProtocol::ITerm2,
            ProtocolType::Halfblocks => GraphicsProtocol::Halfblocks,
        }
    } else {
        GraphicsProtocol::None
    }
}

/// Decoded image ready for rendering.
pub struct DecodedImage {
    /// The decoded image data.
    pub image: DynamicImage,
    /// Original image width in pixels.
    #[allow(dead_code)]
    pub width: u32,
    /// Original image height in pixels.
    #[allow(dead_code)]
    pub height: u32,
}

/// Decode a base64-encoded image attachment.
pub fn decode_image(base64_data: &str, mime_type: &str) -> Option<DecodedImage> {
    let data = STANDARD.decode(base64_data).ok()?;
    let format = match mime_type {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::WebP),
        "image/bmp" => Some(ImageFormat::Bmp),
        "image/ico" | "image/x-icon" => Some(ImageFormat::Ico),
        _ => None,
    };

    let image = if let Some(fmt) = format {
        image::load_from_memory_with_format(&data, fmt).ok()?
    } else {
        // Try to guess format from magic bytes
        image::load_from_memory(&data).ok()?
    };

    let width = image.width();
    let height = image.height();

    Some(DecodedImage {
        image,
        width,
        height,
    })
}

/// A cache for thumbnail images to avoid re-decoding.
#[derive(Default)]
pub struct ThumbnailCache {
    entries: std::collections::HashMap<String, Option<CachedThumbnail>>,
}

struct CachedThumbnail {
    decoded: DecodedImage,
}

impl ThumbnailCache {
    pub fn new() -> Self {
        Self {
            entries: std::collections::HashMap::new(),
        }
    }

    /// Get or create a decoded image for the given attachment.
    pub fn get_decoded(
        &mut self,
        filename: &str,
        base64_data: &str,
        mime_type: &str,
    ) -> Option<&DecodedImage> {
        // Use filename + first 32 chars of data as key
        let key = format!("{}:{}", filename, &base64_data[..base64_data.len().min(32)]);

        self.entries
            .entry(key)
            .or_insert_with(|| {
                decode_image(base64_data, mime_type).map(|decoded| CachedThumbnail { decoded })
            })
            .as_ref()
            .map(|c| &c.decoded)
    }

    /// Clear the cache.
    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Check if a MIME type is a supported image format.
pub fn is_image_mime(mime_type: &str) -> bool {
    mime_type.starts_with("image/")
        && matches!(
            mime_type,
            "image/png"
                | "image/jpeg"
                | "image/jpg"
                | "image/gif"
                | "image/webp"
                | "image/bmp"
                | "image/ico"
                | "image/x-icon"
        )
}

/// Format image dimensions for display.
#[allow(dead_code)]
pub fn format_dimensions(width: u32, height: u32) -> String {
    format!("{}×{}", width, height)
}
