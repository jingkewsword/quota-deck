//! Draw the full report in memory, including sections outside the viewport.
use super::{GUIDE, NOTE, Section, TITLE};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use std::{io, path::PathBuf, ptr::null_mut};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

const WIDTH: i32 = 1200;
const INK: u32 = 0x151d2c;
const MUTED: u32 = 0x526174;
const ACCENT: u32 = 0x087853;
const PAPER: u32 = 0xf0f3f6;

pub(super) fn save(mut path: PathBuf, data: &[Section]) -> io::Result<PathBuf> {
    let append = path.extension().is_none();
    if append {
        path.set_extension("png");
    } else if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err(io::Error::other("请使用 .png 文件名"));
    }
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("保存路径无效"))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let image = render(data)?;
    PngEncoder::new(file.as_file_mut())
        .write_image(
            &image.bytes()?,
            WIDTH as u32,
            image.height as u32,
            ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
    file.as_file().sync_all()?;
    if append {
        // The dialog never confirmed an overwrite for the appended name.
        file.persist_noclobber(&path)?;
    } else {
        file.persist(&path)?;
    }
    Ok(path)
}

fn render(data: &[Section]) -> io::Result<Canvas> {
    let mut height = 228;
    for section in data {
        height += 234 + section.days.len() as i32 * 62;
        if height > 12_000 {
            return Err(io::Error::other("周报过长，无法生成图片"));
        }
    }
    let canvas = Canvas::new(height)?;
    canvas.fill(0, 0, WIDTH, height, PAPER)?;
    canvas.text(56, 36, 700, 44, INK, TITLE)?;
    canvas.text(950, 48, 230, 28, ACCENT, "Quota Deck")?;
    canvas.text(56, 106, 1100, 24, MUTED, NOTE)?;
    let mut y = 168;
    for section in data {
        let card = 210 + 62 * section.days.len() as i32;
        canvas.fill(40, y, 1120, card, 0xffffff)?;
        canvas.fill(40, y, 8, card, ACCENT)?;
        canvas.text(82, y + 24, 636, 34, INK, &section.title)?;
        canvas.text(750, y + 24, 390, 32, ACCENT, &section.total)?;
        canvas.text(82, y + 82, 1040, 24, MUTED, &section.range)?;
        canvas.text(82, y + 140, 200, 24, MUTED, "日期")?;
        canvas.text(736, y + 140, 160, 24, MUTED, "实耗")?;
        canvas.text(936, y + 140, 200, 24, MUTED, "每小时均耗")?;
        for (index, day) in section.days.iter().enumerate() {
            let top = y + 188 + index as i32 * 62;
            let color = if day.bar.is_some() { INK } else { MUTED };
            canvas.text(82, top, 130, 26, color, &day.date)?;
            if let Some(fraction) = day.bar {
                canvas.fill(225, top + 11, 450, 14, PAPER)?;
                let width = (450. * fraction).round() as i32;
                if width > 0 {
                    canvas.fill(225, top + 11, width, 14, ACCENT)?;
                }
            }
            canvas.text(736, top, 194, 26, color, &day.usage)?;
            canvas.text(936, top, 200, 26, color, &day.rate)?;
        }
        y += card + 24;
    }
    canvas.text(56, y, 1100, 22, MUTED, GUIDE)?;
    Ok(canvas)
}

fn colorref(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    bits: *mut std::ffi::c_void,
    height: i32,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // Deleting our private DC first deselects its bitmap.
        unsafe {
            DeleteDC(self.dc);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
    }
}

impl Canvas {
    fn new(height: i32) -> io::Result<Self> {
        // Top-down 32-bit DIB. Every row has exactly WIDTH * 4 bytes.
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(io::Error::other("无法创建绘图设备"));
            }
            let mut canvas = Self {
                dc,
                bitmap: null_mut(),
                bits: null_mut(),
                height,
            };
            canvas.bitmap =
                CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut canvas.bits, null_mut(), 0);
            if canvas.bitmap.is_null()
                || canvas.bits.is_null()
                || SelectObject(dc, canvas.bitmap).is_null()
                || SetBkMode(dc, TRANSPARENT as i32) == 0
            {
                return Err(io::Error::other("无法创建周报位图"));
            }
            Ok(canvas)
        }
    }

    fn fill(&self, x: i32, y: i32, width: i32, height: i32, color: u32) -> io::Result<()> {
        let rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        };
        unsafe {
            let brush = CreateSolidBrush(colorref(color));
            if brush.is_null() {
                return Err(io::Error::other("无法创建画刷"));
            }
            let result = FillRect(self.dc, &rect, brush);
            DeleteObject(brush);
            if result == 0 {
                return Err(io::Error::other("无法绘制周报"));
            }
        }
        Ok(())
    }

    fn text(
        &self,
        x: i32,
        y: i32,
        width: i32,
        size: i32,
        color: u32,
        label: &str,
    ) -> io::Result<()> {
        let mut rect = RECT {
            left: x,
            top: y,
            right: x + width,
            bottom: y + size + 16,
        };
        let text: Vec<_> = label.encode_utf16().collect();
        unsafe {
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                if size >= 32 { 600 } else { 400 },
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                0,
                0,
                ANTIALIASED_QUALITY.into(),
                0,
                windows_sys::w!("Microsoft YaHei UI"),
            );
            if font.is_null() {
                return Err(io::Error::other("无法创建周报字体"));
            }
            let old = SelectObject(self.dc, font);
            let ok = !old.is_null()
                && SetTextColor(self.dc, colorref(color)) != u32::MAX
                && DrawTextW(
                    self.dc,
                    text.as_ptr(),
                    text.len() as i32,
                    &mut rect,
                    DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                ) != 0;
            if !old.is_null() {
                SelectObject(self.dc, old);
            }
            DeleteObject(font);
            if !ok {
                return Err(io::Error::other("无法绘制周报文字"));
            }
        }
        Ok(())
    }

    fn bytes(&self) -> io::Result<Vec<u8>> {
        // Finish all GDI writes before reading the DIB. No DC or buffer escapes this worker.
        let mut bytes = unsafe {
            if GdiFlush() == 0 {
                return Err(io::Error::other("无法读取周报位图"));
            }
            std::slice::from_raw_parts(self.bits.cast::<u8>(), (WIDTH * self.height * 4) as usize)
                .to_vec()
        };
        for pixel in bytes.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        Ok(bytes)
    }
}
