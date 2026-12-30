//! Terminal image thumbnails with automatic Sixel and Kitty protocol detection.

use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat};
use ratatui::layout::Rect;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::StatefulProtocol;
use std::collections::HashMap;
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
    Kitty,
    Sixel,
    ITerm2,
    Halfblocks,
    None,
}

/// Initialize and return the graphics picker for this terminal.
/// Returns None if no graphics protocol is available.
pub fn get_picker() -> Option<Picker> {
    PICKER
        .get_or_init(|| {
            // ratatui-image auto-detects the best protocol.
            match Picker::from_query_stdio() {
                Ok(picker) => Some(picker),
                Err(_) => {
                    // Fall back to a font-size picker with halfblocks.
                    Some(Picker::from_fontsize((8, 16)))
                }
            }
        })
        .clone()
}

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

pub struct DecodedImage {
    pub image: DynamicImage,
    /// Original image width in pixels.
    #[allow(dead_code)]
    pub width: u32,
    /// Original image height in pixels.
    #[allow(dead_code)]
    pub height: u32,
}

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
        // Unknown MIME types fall back to magic-byte detection.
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

/// A cache for decoded thumbnails and their terminal protocols. Re-encoding a
/// protocol on every frame is expensive (notably under Kitty/Sixel), so both
/// the decode and the encoded protocol are reused until the cell area changes.
#[derive(Default)]
pub struct ThumbnailCache {
    entries: HashMap<String, Option<CachedThumbnail>>,
}

struct CachedThumbnail {
    decoded: DecodedImage,
    protocol: Option<StatefulProtocol>,
    area: (u16, u16),
}

impl ThumbnailCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return a cached decode, decoding and caching on first use.
    #[allow(dead_code)]
    pub fn get_decoded(
        &mut self,
        filename: &str,
        base64_data: &str,
        mime_type: &str,
    ) -> Option<&DecodedImage> {
        self.entry(filename, base64_data, mime_type)
            .map(|c| &c.decoded)
    }

    /// Return a cached protocol sized for `area`, rebuilding it when the cell
    /// area changes. `picker` is only used when a rebuild is needed.
    pub fn get_protocol(
        &mut self,
        filename: &str,
        base64_data: &str,
        mime_type: &str,
        area: Rect,
        mut picker: Picker,
    ) -> Option<&mut StatefulProtocol> {
        let cached = self.entry(filename, base64_data, mime_type)?;
        let cell_area = (area.width, area.height);
        if cached.protocol.is_none() || cached.area != cell_area {
            let max_w = ((area.width as u32) * 10).max(1);
            let max_h = ((area.height as u32) * 20).max(1);
            let thumb = cached.decoded.image.thumbnail(max_w, max_h);
            cached.protocol = Some(picker.new_resize_protocol(thumb));
            cached.area = cell_area;
        }
        cached.protocol.as_mut()
    }

    fn entry(
        &mut self,
        filename: &str,
        base64_data: &str,
        mime_type: &str,
    ) -> Option<&mut CachedThumbnail> {
        // Key by filename and the first 32 data characters.
        let key = format!(
            "{}:{}",
            filename,
            &base64_data[..base64_data.len().min(32)]
        );
        self.entries
            .entry(key)
            .or_insert_with(|| {
                decode_image(base64_data, mime_type).map(|decoded| CachedThumbnail {
                    decoded,
                    protocol: None,
                    area: (0, 0),
                })
            })
            .as_mut()
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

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

#[allow(dead_code)]
pub fn format_dimensions(width: u32, height: u32) -> String {
    format!("{}×{}", width, height)
}
