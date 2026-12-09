//! Rasterizes menu text with Windows GDI into a coverage mask (one byte per pixel, top row
//! first) for the headset's text panel.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, FW_NORMAL, FW_SEMIBOLD, FillRect, GdiFlush,
    GetStockObject, GetTextExtentPoint32W, GetTextMetricsW, HFONT, OUT_DEFAULT_PRECIS,
    SelectObject, SetBkMode, SetTextColor, TEXTMETRICW, TRANSPARENT, TextOutW, WHITE_BRUSH,
};

/// Mask size; the panel keeps this aspect ratio.
pub const WIDTH: i32 = 1200;
pub const HEIGHT: i32 = 880;
const MARGIN: i32 = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Title,
    Item,
    /// Highlighted menu row: inverted.
    Selected,
    /// Smaller secondary text.
    Hint,
}

impl Style {
    /// Font em height and row height in pixels.
    fn metrics(self) -> (i32, i32) {
        match self {
            Style::Title => (60, 96),
            Style::Item | Style::Selected => (44, 72),
            Style::Hint => (34, 56),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub style: Style,
}

impl Line {
    pub fn new(style: Style, text: impl Into<String>) -> Self {
        Line {
            text: text.into(),
            style,
        }
    }
}

/// Draws `lines` top to bottom as one block, centered both ways in the mask (the panel sits
/// straight ahead, so the block does too); lines keep a shared left edge. Rows that do not
/// fit are dropped; lines too wide for the mask are drawn smaller.
pub fn rasterize(lines: &[Line]) -> Vec<u8> {
    let mut mask = vec![0u8; (WIDTH * HEIGHT) as usize];
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH,
                // Negative: top-down rows.
                biHeight: -HEIGHT,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            },
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(dc);
            return mask;
        }
        let old_bitmap = SelectObject(dc, bitmap);
        SetBkMode(dc, TRANSPARENT as i32);
        let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
        let make_font = |em: i32, style: Style| {
            let weight = if style == Style::Title {
                FW_SEMIBOLD
            } else {
                FW_NORMAL
            };
            CreateFontW(
                -em,
                0,
                0,
                0,
                weight as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                // Grey antialiasing: ClearType would put colour fringes in the mask.
                ANTIALIASED_QUALITY as u32,
                DEFAULT_PITCH as u32,
                face.as_ptr(),
            )
        };

        // Pass 1: pick each line's font (shrunk to fit) and measure the block.
        struct Laid {
            font: HFONT,
            text: Vec<u16>,
            width: i32,
            row: i32,
            style: Style,
        }
        let mut laid: Vec<Laid> = Vec::new();
        let mut height = 0;
        for line in lines {
            let (size, row) = line.style.metrics();
            if height + row > HEIGHT - MARGIN {
                break;
            }
            let text: Vec<u16> = line.text.encode_utf16().collect();
            let mut em = size;
            let mut extent = SIZE { cx: 0, cy: 0 };
            let font = loop {
                let font = make_font(em, line.style);
                let old = SelectObject(dc, font);
                GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut extent);
                SelectObject(dc, old);
                if extent.cx <= WIDTH - 2 * MARGIN || em <= size / 2 {
                    break font;
                }
                DeleteObject(font);
                em -= 2;
            };
            height += row;
            laid.push(Laid {
                font,
                text,
                width: extent.cx,
                row,
                style: line.style,
            });
        }
        let block = laid.iter().map(|l| l.width).max().unwrap_or(0);
        let x = (WIDTH - block) / 2;
        let mut y = (HEIGHT - height) / 2;

        // Pass 2: draw; selected rows are a filled bar padded around the block.
        for l in &laid {
            let old_font = SelectObject(dc, l.font);
            if l.style == Style::Selected {
                let rect = RECT {
                    left: (x - 24).max(0),
                    top: y,
                    right: (x + block + 24).min(WIDTH),
                    bottom: y + l.row - 6,
                };
                FillRect(dc, &rect, GetStockObject(WHITE_BRUSH));
                SetTextColor(dc, 0x0000_0000);
            } else {
                SetTextColor(dc, 0x00FF_FFFF);
            }
            // Center the font's full cell (ascent + descent) in the row's box.
            let mut tm: TEXTMETRICW = std::mem::zeroed();
            GetTextMetricsW(dc, &mut tm);
            TextOutW(
                dc,
                x,
                y + (l.row - 6 - tm.tmHeight) / 2,
                l.text.as_ptr(),
                l.text.len() as i32,
            );
            SelectObject(dc, old_font);
            DeleteObject(l.font);
            y += l.row;
        }
        GdiFlush();
        let pixels = std::slice::from_raw_parts(bits as *const u8, mask.len() * 4);
        for (dst, px) in mask.iter_mut().zip(pixels.as_chunks::<4>().0) {
            // Grey text: every channel holds the coverage.
            *dst = px[1];
        }
        SelectObject(dc, old_bitmap);
        DeleteObject(bitmap);
        DeleteDC(dc);
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centers_the_block_and_inverts_selected_rows() {
        let mask = rasterize(&[
            Line::new(Style::Title, "VR FOV"),
            Line::new(Style::Selected, "Measure straight-ahead FOV only"),
            Line::new(Style::Hint, "Up / Down: choose"),
        ]);
        let ink = |x: i32, y: i32| mask[(y * WIDTH + x) as usize] > 128;
        let (mut left, mut right, mut top, mut bottom) = (WIDTH, 0, HEIGHT, 0);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if ink(x, y) {
                    (left, right) = (left.min(x), right.max(x));
                    (top, bottom) = (top.min(y), bottom.max(y));
                }
            }
        }
        // The selected bar is the widest ink, padded evenly around the block.
        assert!((left + right - WIDTH).abs() <= 2, "{left}..{right}");
        // Rows sit around the middle; glyph shapes make it slightly uneven.
        assert!((top + bottom - HEIGHT).abs() <= 40, "{top}..{bottom}");
        let selected_y = (HEIGHT - 96 - 72 - 56) / 2 + 96 + 30;
        assert!(ink(left + 2, selected_y) && ink(right - 2, selected_y));
    }
}
