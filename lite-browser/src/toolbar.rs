//! Black toolbar drawn with plain GDI: no UI framework, no extra memory.
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;

pub const HEIGHT: f64 = 40.0;
const LABELS: [&str; 3] = ["<", ">", "R"];

pub enum Hit { Back, Forward, Reload, Address }

pub fn hit(x: f64, scale: f64) -> Hit {
    match (x / (HEIGHT * scale)) as u32 {
        0 => Hit::Back,
        1 => Hit::Forward,
        2 => Hit::Reload,
        _ => Hit::Address,
    }
}

fn text(dc: HDC, s: &str, mut r: RECT, flags: u32) {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe { DrawTextW(dc, wide.as_ptr(), wide.len() as i32, &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX) };
}

fn fill(dc: HDC, r: &RECT, color: u32) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(dc, r, brush);
        DeleteObject(brush);
    }
}

pub fn paint(hwnd: HWND, width: i32, scale: f64, address: &str, editing: bool) {
    let h = (HEIGHT * scale) as i32;
    let pad = (6.0 * scale) as i32;
    unsafe {
        let dc = GetDC(hwnd);
        fill(dc, &RECT { left: 0, top: 0, right: width, bottom: h }, 0);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, 0x00DDDDDD);
        let old = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        for (i, label) in LABELS.iter().enumerate() {
            let left = i as i32 * h;
            text(dc, label, RECT { left, top: 0, right: left + h, bottom: h }, DT_CENTER);
        }
        let mut bar = RECT { left: 3 * h, top: pad, right: width - pad, bottom: h - pad };
        fill(dc, &bar, if editing { 0x00333333 } else { 0x00181818 });
        bar.left += pad;
        bar.right -= pad;
        let shown = if editing { format!("{address}|") } else { address.to_string() };
        // While typing keep the end of a long address visible.
        text(dc, &shown, bar, if editing && shown.len() > 90 { DT_RIGHT } else { DT_LEFT });
        SelectObject(dc, old);
        ReleaseDC(hwnd, dc);
    }
}
