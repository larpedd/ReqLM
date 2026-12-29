//! Color palette sampled from the OpenCode terminal UI.
//!
//! Near-black background, hairline borders, blue role labels, orange model
//! names, green code, gray metadata.

use ratatui::style::Color;

pub const BG: Color = Color::Rgb(16, 16, 16);
pub const PANEL: Color = Color::Rgb(26, 26, 26);
pub const BORDER: Color = Color::Rgb(46, 46, 46);
pub const TEXT: Color = Color::Rgb(212, 212, 212);
pub const STRONG: Color = Color::Rgb(236, 236, 236);
pub const MUTED: Color = Color::Rgb(138, 138, 138);
pub const FAINT: Color = Color::Rgb(94, 94, 94);
pub const BLUE: Color = Color::Rgb(111, 151, 222);
#[allow(dead_code)]
pub const ORANGE: Color = Color::Rgb(209, 154, 102);
pub const GREEN: Color = Color::Rgb(152, 195, 121);
pub const RED: Color = Color::Rgb(224, 108, 117);
pub const CYAN: Color = Color::Rgb(86, 182, 194);
pub const SELECT: Color = Color::Rgb(35, 35, 35);
pub const PANEL_SELECTED: Color = Color::Rgb(38, 38, 42);
#[allow(dead_code)]
pub const PANEL_MUTED: Color = Color::Rgb(22, 22, 22);
