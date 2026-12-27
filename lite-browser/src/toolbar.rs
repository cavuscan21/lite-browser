//! Black toolbar drawn with plain GDI: no UI framework, no extra memory.
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;

pub const TAB: f64 = 32.0;
pub const ROW: f64 = 40.0;
pub const HEIGHT: f64 = TAB + ROW;

pub enum Hit { Tab(usize), Back, Forward, Reload, Address, New, Close, Sleep, None }

fn tab_width(width: f64, scale: f64, count: usize) -> f64 {
    ((width - 120.0 * scale) / count.max(1) as f64).clamp(1.0, 200.0 * scale)
}

pub fn hit(x: f64, y: f64, width: f64, scale: f64, count: usize) -> Hit {
    let h = ROW * scale;
    if y < TAB * scale {
        let i = (x / tab_width(width, scale, count)) as usize;
        return if i < count { Hit::Tab(i) } else { Hit::None };
    }
    let from_right = ((width - x) / h) as u32;
    match ((x / h) as u32, from_right) {
        (0, _) => Hit::Back,
        (1, _) => Hit::Forward,
        (2, _) => Hit::Reload,
        (_, 0) => Hit::Sleep,
        (_, 1) => Hit::Close,
        (_, 2) => Hit::New,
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

/// `tabs` holds (title, sleeping) pairs.
pub fn paint(hwnd: HWND, width: i32, scale: f64, tabs: &[(String, bool)], active: usize,
             address: &str, editing: bool, ram: &str) {
    let px = |v: f64| (v * scale) as i32;
    let (top, bottom, h, pad) = (px(TAB), px(HEIGHT), px(ROW), px(6.0));
    let tw = tab_width(width as f64, scale, tabs.len());
    unsafe {
        let dc = GetDC(hwnd);
        fill(dc, &RECT { left: 0, top: 0, right: width, bottom }, 0);
        SetBkMode(dc, TRANSPARENT as _);
        let old = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        for (i, (title, asleep)) in tabs.iter().enumerate() {
            let mut r = RECT { left: (i as f64 * tw) as i32, top: 0, right: ((i + 1) as f64 * tw) as i32 - 1, bottom: top };
            if i == active { fill(dc, &r, 0x00282828); }
            r.left += pad;
            r.right -= pad;
            SetTextColor(dc, if *asleep { 0x00707070 } else { 0x00DDDDDD });
            let label = if *asleep { format!("zz {title}") } else { title.clone() };
            text(dc, &label, r, DT_LEFT | DT_END_ELLIPSIS);
        }
        SetTextColor(dc, 0x00909090);
        text(dc, ram, RECT { left: width - px(115.0), top: 0, right: width - pad, bottom: top }, DT_RIGHT);
        SetTextColor(dc, 0x00DDDDDD);
        let button = |label: &str, left: i32| text(dc, label, RECT { left, top, right: left + h, bottom }, DT_CENTER);
        for (i, label) in ["<", ">", "R"].iter().enumerate() { button(label, i as i32 * h); }
        for (i, label) in ["Zz", "X", "+"].iter().enumerate() { button(label, width - (i as i32 + 1) * h); }
        let mut bar = RECT { left: 3 * h, top: top + pad, right: width - 3 * h, bottom: bottom - pad };
        fill(dc, &bar, if editing { 0x00333333 } else { 0x00181818 });
        bar.left += pad;
        bar.right -= pad;
        let shown = if editing { format!("{address}|") } else { address.to_string() };
        text(dc, &shown, bar, if editing && shown.len() > 90 { DT_RIGHT } else { DT_LEFT });
        SelectObject(dc, old);
        ReleaseDC(hwnd, dc);
    }
}
