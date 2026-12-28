use std::mem;

use windows_sys::Win32::{
    Foundation::SIZE,
    Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
        GetTextExtentPoint32W, SelectObject, SetBkMode, SetTextColor, TextOutW,
        ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS,
        DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, FF_DONTCARE, FW_BOLD, FW_SEMIBOLD, HBITMAP,
        HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub const WHITE: Self = Self(225, 240, 250, 255);
    #[cfg(debug_assertions)]
    pub const CYAN: Self = Self(72, 211, 255, 255);
    pub const MUTED: Self = Self(126, 149, 169, 255);

    pub fn from_floats(color: [f32; 4]) -> Self {
        let convert = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self(
            convert(color[0]),
            convert(color[1]),
            convert(color[2]),
            convert(color[3]),
        )
    }

    fn with_alpha(self, alpha: f32) -> Self {
        Self(
            self.0,
            self.1,
            self.2,
            (self.3 as f32 * alpha.clamp(0.0, 1.0)) as u8,
        )
    }
}

pub struct Canvas {
    pub width: i32,
    pub height: i32,
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    pixels: *mut u32,
    scratch_dc: HDC,
    scratch_bitmap: HBITMAP,
    old_scratch_bitmap: HGDIOBJ,
    scratch_pixels: *mut u32,
    scratch_width: i32,
    scratch_height: i32,
    font: HFONT,
    bold_font: HFONT,
    small_font: HFONT,
    tiny_font: HFONT,
    old_font: HGDIOBJ,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Result<Self, String> {
        if width <= 0 || height <= 0 || width > 16384 || height > 16384 {
            return Err("invalid overlay dimensions".into());
        }
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let scratch_dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() || scratch_dc.is_null() {
                DeleteDC(dc);
                DeleteDC(scratch_dc);
                return Err("CreateCompatibleDC failed".into());
            }
            let (bitmap, pixels) = match create_dib(dc, width, height) {
                Ok(dib) => dib,
                Err(error) => {
                    DeleteDC(dc);
                    DeleteDC(scratch_dc);
                    return Err(error);
                }
            };
            let (scratch_bitmap, scratch_pixels) = match create_dib(scratch_dc, 1024, 64) {
                Ok(dib) => dib,
                Err(error) => {
                    DeleteObject(bitmap);
                    DeleteDC(dc);
                    DeleteDC(scratch_dc);
                    return Err(error);
                }
            };
            let old_bitmap = SelectObject(dc, bitmap);
            let old_scratch_bitmap = SelectObject(scratch_dc, scratch_bitmap);
            let font = create_font(14, FW_SEMIBOLD);
            let bold_font = create_font(16, FW_BOLD);
            let small_font = create_font(12, FW_SEMIBOLD);
            let tiny_font = create_font(10, FW_SEMIBOLD);
            if old_bitmap.is_null()
                || old_scratch_bitmap.is_null()
                || font.is_null()
                || bold_font.is_null()
                || small_font.is_null()
                || tiny_font.is_null()
            {
                if !old_bitmap.is_null() {
                    SelectObject(dc, old_bitmap);
                }
                if !old_scratch_bitmap.is_null() {
                    SelectObject(scratch_dc, old_scratch_bitmap);
                }
                DeleteObject(bitmap);
                DeleteObject(scratch_bitmap);
                DeleteObject(font);
                DeleteObject(bold_font);
                DeleteObject(small_font);
                DeleteObject(tiny_font);
                DeleteDC(dc);
                DeleteDC(scratch_dc);
                return Err("GDI object creation or selection failed".into());
            }
            let old_font = SelectObject(scratch_dc, font);
            if old_font.is_null() {
                SelectObject(dc, old_bitmap);
                SelectObject(scratch_dc, old_scratch_bitmap);
                DeleteObject(bitmap);
                DeleteObject(scratch_bitmap);
                DeleteObject(font);
                DeleteObject(bold_font);
                DeleteObject(small_font);
                DeleteObject(tiny_font);
                DeleteDC(dc);
                DeleteDC(scratch_dc);
                return Err("SelectObject(font) failed".into());
            }
            SetBkMode(scratch_dc, TRANSPARENT as i32);
            SetTextColor(scratch_dc, 0x00FF_FFFF);
            Ok(Self {
                width,
                height,
                dc,
                bitmap,
                old_bitmap,
                pixels,
                scratch_dc,
                scratch_bitmap,
                old_scratch_bitmap,
                scratch_pixels,
                scratch_width: 1024,
                scratch_height: 64,
                font,
                bold_font,
                small_font,
                tiny_font,
                old_font,
            })
        }
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    /// Top-down premultiplied BGRA pixels, shared by the layered and composition presenters.
    pub fn pixels(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.pixels, (self.width * self.height) as usize) }
    }

    pub fn clear(&mut self) {
        unsafe { std::ptr::write_bytes(self.pixels, 0, (self.width * self.height) as usize) };
    }

    pub fn blend(&mut self, x: i32, y: i32, color: Rgba) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let destination = unsafe { &mut *self.pixels.add((y * self.width + x) as usize) };
        let sa = color.3 as u32;
        let da = (*destination >> 24) & 0xFF;
        let out_a = sa + (da * (255 - sa) + 127) / 255;
        // UpdateLayeredWindow requires premultiplied BGRA, including at partial alpha.
        let source = [color.2 as u32, color.1 as u32, color.0 as u32];
        let mut channels = [0_u32; 3];
        for (index, channel) in channels.iter_mut().enumerate() {
            let source = source[index] * sa;
            let dest = ((*destination >> (index * 8)) & 0xFF) * (255 - sa);
            *channel = ((source + dest + 127) / 255).min(out_a);
        }
        *destination = (out_a << 24) | (channels[2] << 16) | (channels[1] << 8) | channels[0];
    }

    pub fn line(&mut self, start: ScreenPoint, end: ScreenPoint, color: Rgba, thickness: f32) {
        let dx = end.x - start.x;
        let dy = end.y - start.y;
        let count = dx.abs().max(dy.abs()).ceil() as i32;
        if count > 16_384 || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let half = (thickness.max(1.0) / 2.0).floor() as i32;
        for step in 0..=count {
            let fraction = if count == 0 {
                0.0
            } else {
                step as f32 / count as f32
            };
            let x = (start.x + dx * fraction).round() as i32;
            let y = (start.y + dy * fraction).round() as i32;
            for oy in -half..=half {
                for ox in -half..=half {
                    self.blend(x + ox, y + oy, color);
                }
            }
        }
    }

    pub fn rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        color: Rgba,
        thickness: f32,
    ) {
        let a = ScreenPoint { x: left, y: top };
        let b = ScreenPoint { x: right, y: top };
        let c = ScreenPoint {
            x: right,
            y: bottom,
        };
        let d = ScreenPoint { x: left, y: bottom };
        for (start, end) in [(a, b), (b, c), (c, d), (d, a)] {
            self.line(start, end, color, thickness);
        }
    }

    pub fn fill_rounded_rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        color: Rgba,
    ) {
        if !left.is_finite()
            || !top.is_finite()
            || !right.is_finite()
            || !bottom.is_finite()
            || !radius.is_finite()
        {
            return;
        }
        let radius = radius
            .max(0.0)
            .min((right - left).max(0.0) / 2.0)
            .min((bottom - top).max(0.0) / 2.0);
        for y in top.floor().max(0.0) as i32..bottom.ceil().min(self.height as f32) as i32 {
            for x in left.floor().max(0.0) as i32..right.ceil().min(self.width as f32) as i32 {
                if inside_rounded_rect(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    left,
                    top,
                    right,
                    bottom,
                    radius,
                ) {
                    self.blend(x, y, color);
                }
            }
        }
    }

    /// A separate four-coordinate outline primitive, like the existing rect API.
    #[allow(clippy::too_many_arguments)]
    pub fn rounded_rect(
        &mut self,
        left: f32,
        top: f32,
        right: f32,
        bottom: f32,
        radius: f32,
        color: Rgba,
        thickness: f32,
    ) {
        if !left.is_finite()
            || !top.is_finite()
            || !right.is_finite()
            || !bottom.is_finite()
            || !radius.is_finite()
        {
            return;
        }
        let radius = radius
            .max(0.0)
            .min((right - left).max(0.0) / 2.0)
            .min((bottom - top).max(0.0) / 2.0);
        let inner_left = left + thickness.max(0.5);
        let inner_top = top + thickness.max(0.5);
        let inner_right = right - thickness.max(0.5);
        let inner_bottom = bottom - thickness.max(0.5);
        let inner_radius = (radius - thickness.max(0.5)).max(0.0);
        for y in top.floor().max(0.0) as i32..bottom.ceil().min(self.height as f32) as i32 {
            for x in left.floor().max(0.0) as i32..right.ceil().min(self.width as f32) as i32 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                if inside_rounded_rect(px, py, left, top, right, bottom, radius)
                    && !inside_rounded_rect(
                        px,
                        py,
                        inner_left,
                        inner_top,
                        inner_right,
                        inner_bottom,
                        inner_radius,
                    )
                {
                    self.blend(x, y, color);
                }
            }
        }
    }

    pub fn fill_rect(&mut self, left: f32, top: f32, right: f32, bottom: f32, color: Rgba) {
        let min_x = left.floor().max(0.0) as i32;
        let min_y = top.floor().max(0.0) as i32;
        let max_x = right.ceil().min(self.width as f32) as i32;
        let max_y = bottom.ceil().min(self.height as f32) as i32;
        for y in min_y..max_y {
            for x in min_x..max_x {
                self.blend(x, y, color);
            }
        }
    }

    pub fn circle(&mut self, center: ScreenPoint, radius: f32, color: Rgba, thickness: f32) {
        if !center.x.is_finite()
            || !center.y.is_finite()
            || !radius.is_finite()
            || radius <= 0.0
            || radius > 8192.0
        {
            return;
        }
        // Integer midpoint circle: no per-angle gaps and a bounded amount of work.
        let radius = radius.round() as i32;
        let (mut x, mut y, mut error) = (radius, 0_i32, 1_i32 - radius);
        let center_x = center.x.round() as i32;
        let center_y = center.y.round() as i32;
        while x >= y {
            for (dx, dy) in [
                (x, y),
                (y, x),
                (-y, x),
                (-x, y),
                (-x, -y),
                (-y, -x),
                (y, -x),
                (x, -y),
            ] {
                self.blend(center_x + dx, center_y + dy, color);
                if thickness > 1.0 {
                    let direction = if dx.abs() >= dy.abs() { dx.signum() } else { 0 };
                    let vertical = if dy.abs() > dx.abs() { dy.signum() } else { 0 };
                    for step in 1..thickness.round() as i32 {
                        self.blend(
                            center_x + dx - direction * step,
                            center_y + dy - vertical * step,
                            color,
                        );
                    }
                }
            }
            y += 1;
            if error < 0 {
                error += 2 * y + 1;
            } else {
                x -= 1;
                error += 2 * (y - x) + 1;
            }
        }
    }

    pub fn outlined_rect(&mut self, left: f32, top: f32, right: f32, bottom: f32, color: Rgba) {
        self.rect(
            left - 1.0,
            top - 1.0,
            right + 1.0,
            bottom + 1.0,
            Rgba(0, 0, 0, 200),
            1.0,
        );
        self.rect(left, top, right, bottom, color, 1.0);
    }

    pub fn small_text(&mut self, x: f32, y: f32, text: &str, color: Rgba, shadow: bool) {
        self.text_role(x, y, text, color, self.small_font, shadow);
    }

    pub fn small_text_width(&mut self, text: &str) -> f32 {
        self.role_width(text, self.small_font)
    }

    pub fn tiny_text(&mut self, x: f32, y: f32, text: &str, color: Rgba, shadow: bool) {
        self.text_role(x, y, text, color, self.tiny_font, shadow);
    }

    pub fn tiny_text_width(&mut self, text: &str) -> f32 {
        self.role_width(text, self.tiny_font)
    }

    pub fn text(&mut self, x: f32, y: f32, text: &str, color: Rgba, bold: bool, shadow: bool) {
        let font = if bold { self.bold_font } else { self.font };
        self.text_role(x, y, text, color, font, shadow);
    }

    fn text_role(&mut self, x: f32, y: f32, text: &str, color: Rgba, font: HFONT, shadow: bool) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        unsafe {
            SelectObject(self.scratch_dc, font);
            let mut size: SIZE = mem::zeroed();
            if GetTextExtentPoint32W(self.scratch_dc, wide.as_ptr(), wide.len() as i32, &mut size)
                == 0
                || size.cx <= 0
                || size.cy <= 0
            {
                return;
            }
            let width = size.cx.min(self.scratch_width);
            let height = size.cy.min(self.scratch_height);
            std::ptr::write_bytes(
                self.scratch_pixels,
                0,
                (self.scratch_width * self.scratch_height) as usize,
            );
            if TextOutW(self.scratch_dc, 0, 0, wide.as_ptr(), wide.len() as i32) == 0 {
                return;
            }
            if shadow {
                self.copy_text_mask(x + 1.0, y + 1.0, width, height, Rgba(0, 0, 0, color.3));
            }
            self.copy_text_mask(x, y, width, height, color);
        }
    }

    fn copy_text_mask(&mut self, x: f32, y: f32, width: i32, height: i32, color: Rgba) {
        for sy in 0..height {
            for sx in 0..width {
                let pixel = unsafe {
                    *self
                        .scratch_pixels
                        .add((sy * self.scratch_width + sx) as usize)
                };
                let alpha = (pixel & 0xFF)
                    .max((pixel >> 8) & 0xFF)
                    .max((pixel >> 16) & 0xFF) as u8;
                if alpha != 0 {
                    self.blend(
                        x as i32 + sx,
                        y as i32 + sy,
                        color.with_alpha(alpha as f32 / 255.0),
                    );
                }
            }
        }
    }

    pub fn text_width(&mut self, text: &str, bold: bool) -> f32 {
        self.role_width(text, if bold { self.bold_font } else { self.font })
    }

    fn role_width(&mut self, text: &str, font: HFONT) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            SelectObject(self.scratch_dc, font);
            let mut size: SIZE = mem::zeroed();
            if GetTextExtentPoint32W(self.scratch_dc, wide.as_ptr(), wide.len() as i32, &mut size)
                == 0
            {
                0.0
            } else {
                size.cx as f32
            }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old_bitmap);
            SelectObject(self.scratch_dc, self.old_scratch_bitmap);
            SelectObject(self.scratch_dc, self.old_font);
            DeleteObject(self.font);
            DeleteObject(self.bold_font);
            DeleteObject(self.small_font);
            DeleteObject(self.tiny_font);
            DeleteObject(self.bitmap);
            DeleteObject(self.scratch_bitmap);
            DeleteDC(self.dc);
            DeleteDC(self.scratch_dc);
        }
    }
}

fn inside_rounded_rect(
    x: f32,
    y: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> bool {
    if !(left..right).contains(&x) || !(top..bottom).contains(&y) {
        return false;
    }
    let dx = (left + radius - x).max(x - (right - radius)).max(0.0);
    let dy = (top + radius - y).max(y - (bottom - radius)).max(0.0);
    dx * dx + dy * dy <= radius * radius
}

unsafe fn create_dib(dc: HDC, width: i32, height: i32) -> Result<(HBITMAP, *mut u32), String> {
    let mut info: BITMAPINFO = mem::zeroed();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width,
        biHeight: -height,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..mem::zeroed()
    };
    let mut pixels = std::ptr::null_mut();
    let bitmap = CreateDIBSection(
        dc,
        &info,
        DIB_RGB_COLORS,
        &mut pixels,
        std::ptr::null_mut(),
        0,
    );
    if bitmap.is_null() || pixels.is_null() {
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        return Err("CreateDIBSection failed".into());
    }
    Ok((bitmap, pixels.cast()))
}

unsafe fn create_font(size: i32, weight: u32) -> HFONT {
    // Request the family with its real weight instead of naming a face with a mismatched weight.
    let face: Vec<u16> = "Segoe UI".encode_utf16().chain(Some(0)).collect();
    CreateFontW(
        -size,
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
        ANTIALIASED_QUALITY as u32,
        DEFAULT_PITCH as u32 | FF_DONTCARE as u32,
        face.as_ptr(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_conversion_is_bounded() {
        assert_eq!(
            Rgba::from_floats([2.0, -1.0, 0.5, 1.0]),
            Rgba(255, 0, 128, 255)
        );
    }

    #[test]
    fn dib_is_premultiplied_bgra() {
        let mut canvas = Canvas::new(2, 1).unwrap();
        canvas.blend(0, 0, Rgba(200, 100, 50, 128));
        canvas.blend(1, 0, Rgba(255, 255, 255, 0));
        let pixels = unsafe { std::slice::from_raw_parts(canvas.pixels, 2) };
        assert_eq!(pixels[0], 0x8064_3219);
        assert_eq!(pixels[1], 0);
    }

    #[test]
    fn rounded_fill_keeps_corners_transparent() {
        let mut canvas = Canvas::new(20, 20).unwrap();
        canvas.fill_rounded_rect(2.0, 2.0, 18.0, 18.0, 5.0, Rgba(255, 255, 255, 255));
        assert_eq!(canvas.pixels()[2 * 20 + 2], 0);
        assert_ne!(canvas.pixels()[10 * 20 + 10], 0);
        assert!(inside_rounded_rect(4.0, 10.0, 2.0, 2.0, 18.0, 18.0, 5.0));
        assert!(!inside_rounded_rect(2.5, 2.5, 2.0, 2.0, 18.0, 18.0, 5.0));
    }

    #[test]
    fn rounded_border_and_clamped_radius_are_bounded() {
        let mut canvas = Canvas::new(24, 24).unwrap();
        canvas.rounded_rect(2.0, 2.0, 22.0, 22.0, 7.0, Rgba::WHITE, 1.0);
        assert_eq!(canvas.pixels()[2 * 24 + 2], 0);
        assert_ne!(canvas.pixels()[2 * 24 + 12], 0);
        assert_eq!(canvas.pixels()[12 * 24 + 12], 0);

        canvas.clear();
        assert!(!inside_rounded_rect(0.5, 0.5, 0.0, 0.0, 24.0, 24.0, 12.0));
        canvas.fill_rounded_rect(0.0, 0.0, 24.0, 24.0, 0.0, Rgba::WHITE);
        assert!(canvas.pixels().iter().all(|pixel| *pixel != 0));
        canvas.clear();
        canvas.fill_rounded_rect(f32::NAN, 0.0, 2.0, 2.0, 2.0, Rgba::WHITE);
        assert_eq!(canvas.pixels()[0], 0);
    }

    #[test]
    fn blending_respects_source_over_alpha() {
        let mut canvas = Canvas::new(1, 1).unwrap();
        canvas.blend(0, 0, Rgba(100, 50, 25, 128));
        canvas.blend(0, 0, Rgba(0, 0, 0, 128));
        let pixel = unsafe { *canvas.pixels };
        assert_eq!(pixel, 0xC019_0C06);
        canvas.clear();
        assert_eq!(unsafe { *canvas.pixels }, 0);
    }
}
