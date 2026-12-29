use super::*;
use std::sync::OnceLock;
use windows_sys::Win32::System::Registry::*;

pub const TOOLS: &[(usize, &str, &[u8])] = &[
    (8, "Add books", include_bytes!("../../assets/add_book.png")),
    (
        7,
        "Edit metadata",
        include_bytes!("../../assets/metadata.png"),
    ),
    (
        3,
        "Convert books",
        include_bytes!("../../assets/convert.png"),
    ),
    (2, "View", include_bytes!("../../assets/view.png")),
    (4, "Save to disk", include_bytes!("../../assets/save.png")),
    (
        9,
        "Connect/share",
        include_bytes!("../../assets/connect_share.png"),
    ),
    (18, "Library", include_bytes!("../../assets/book.png")),
    (
        1,
        "Open file",
        include_bytes!("../../assets/document_open.png"),
    ),
    (
        5,
        "Refresh",
        include_bytes!("../../assets/view-refresh.png"),
    ),
    (13, "Preferences", include_bytes!("../../assets/config.png")),
];

pub const GROUPS: [(&str, &[u8]); 7] = [
    ("Authors", include_bytes!("../../assets/user_profile.png")),
    ("Series", include_bytes!("../../assets/series.png")),
    ("Formats", include_bytes!("../../assets/book.png")),
    ("Publishers", include_bytes!("../../assets/publisher.png")),
    ("Rating", include_bytes!("../../assets/tags.png")),
    ("Tags", include_bytes!("../../assets/tags.png")),
    ("Identifiers", include_bytes!("../../assets/document_open.png")),
];

pub const COLUMNS: &[(&str, i32)] = &[
    ("Title", 340),
    ("Author(s)", 175),
    ("Date", 92),
    ("Size (MB)", 76),
    ("Rating", 82),
    ("Tags", 135),
    ("Series", 135),
    ("Publisher", 115),
    ("Published", 92),
    ("Formats", 95),
];

pub fn dark() -> bool {
    static DARK: OnceLock<bool> = OnceLock::new();
    *DARK.get_or_init(|| unsafe {
        let mut light = 1u32;
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut light).cast(),
            &mut 4,
        );
        light == 0
    })
}
pub fn bg() -> u32 {
    if dark() { 0x303030 } else { 0xf0f0f0 }
}
pub fn paper() -> u32 {
    if dark() { 0x232323 } else { 0xffffff }
}
pub fn ink() -> u32 {
    if dark() { 0xededed } else { 0x171717 }
}
pub fn muted() -> u32 {
    if dark() { 0xa8a8a8 } else { 0x606060 }
}
pub fn blue() -> u32 {
    if dark() { 0xffbf79 } else { 0xb05000 }
}
pub fn gold() -> u32 {
    // Win32 COLORREF is 0x00BBGGRR
    if dark() { 0x30c8ff } else { 0x0088cc }
}
pub unsafe fn fill(dc: HDC, r: &RECT, c: u32) {
    SetDCBrushColor(dc, c);
    FillRect(dc, r, GetStockObject(DC_BRUSH));
}
unsafe fn text(dc: HDC, mut rect: RECT, s: &str, c: u32, flags: u32) {
    SetTextColor(dc, c);
    SetBkMode(dc, TRANSPARENT as i32);
    DrawTextW(
        dc,
        wide(s).as_ptr(),
        -1,
        &mut rect,
        flags | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
}
pub struct Picture {
    width: i32,
    height: i32,
    data: Vec<u8>,
}
impl Picture {
    pub fn new(bytes: &[u8], w: u32, h: u32, background: u32) -> Option<Self> {
        let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(12000);
        limits.max_image_height = Some(12000);
        decoder.limits(limits);
        let mut image = decoder.decode().ok()?.thumbnail(w, h).to_rgba8();
        for p in image.pixels_mut() {
            let a = p[3] as u32;
            for i in 0..3 {
                p[i] =
                    ((p[i] as u32 * a + ((background >> (8 * i)) & 255) * (255 - a)) / 255) as u8;
            }
            p.0.swap(0, 2);
        }
        Some(Self {
            width: image.width() as i32,
            height: image.height() as i32,
            data: image.into_raw(),
        })
    }
    unsafe fn paint(&self, dc: HDC, center: i32, y: i32) {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as _,
                biWidth: self.width,
                biHeight: -self.height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        StretchDIBits(
            dc,
            center - self.width / 2,
            y,
            self.width,
            self.height,
            0,
            0,
            self.width,
            self.height,
            self.data.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}
pub unsafe fn layout(h: HWND, width: i32, height: i32) {
    let place = |id, x, y, w: i32, ht: i32| {
        MoveWindow(GetDlgItem(h, id), x, y, w.max(0), ht.max(0), 1);
    };
    let cols = (width / 102).clamp(1, TOOLS.len() as i32);
    let step = (width / cols).min(114);
    for (i, (id, _, _)) in TOOLS.iter().enumerate() {
        let i = i as i32;
        place(*id as i32, i % cols * step, 2 + i / cols * 69, step - 1, 68);
    }
    let y = TOOLS.len().div_ceil(cols as usize) as i32 * 69 + 6;
    place(14, 5, y, 104, 26);
    place(10, 113, y, width - 240, 26);
    place(15, width - 123, y, 36, 26);
    place(16, width - 84, y, 79, 26);
    let y = y + 32;
    let left = if width >= 780 {
        (width / 6).clamp(185, 255)
    } else {
        0
    };
    let right = if width >= 960 { 265 } else { 0 };
    let mid = width - left - right - 10;
    place(17, 3, y, left - 6, height - y - 29);
    place(11, left + 4, y, mid, height - y - 29);
    place(19, width - right + 1, y, right - 5, height - y - 29);
    place(12, 8, height - 24, width - 105, 23);
    place(21, width - 92, height - 24, 90, 23);
}
pub unsafe fn draw(d: &DRAWITEMSTRUCT, state: &State) {
    let dc = d.hDC;
    let mut r = d.rcItem;
    let selected = d.itemState & ODS_SELECTED != 0;
    let c = if selected {
        if dark() { 0x855831 } else { 0xffdfb9 }
    } else {
        bg()
    };
    fill(dc, &r, c);
    let id = d.CtlID as usize;
    if id == 17 {
        let Some((group, value)) = state.browser.get(d.itemID as usize) else {
            return;
        };
        if let Some((label, count)) = value {
            r.left = 34;
            r.right -= 6;
            let text_str = format!("{label} ({count})");
            let color = if *group == 4 { gold() } else { ink() };
            text(dc, r, &text_str, color, DT_SINGLELINE | DT_VCENTER);
        } else {
            let arrow = if state.expanded[*group] { "▼" } else { "▶" };
            r.left = 4;
            text(dc, r, arrow, ink(), DT_SINGLELINE | DT_VCENTER);
            if let Some(icon) = &state.icons[TOOLS.len() + group] {
                icon.paint(dc, 28, r.top + 3);
            }
            r.left = 43;
            text(
                dc,
                r,
                &format!("{} [{}]", GROUPS[*group].0, state.facets[*group].len()),
                ink(),
                DT_SINGLELINE | DT_VCENTER,
            );
        }
    } else if id == 19 {
        let Some(row) = state.selected.and_then(|i| state.rows.get(i)) else {
            return;
        };
        r.left = 8;
        r.right -= 8;
        if let Some(pic) = &state.cover {
            pic.paint(dc, (r.left + r.right) / 2, 6);
            r.top = pic.height + 16;
        } else {
            r.top = 10;
        }
        let rating = crate::library::format_rating(row.rating).to_string();
        let idents = row
            .identifiers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join(", ");
        let items: &[(&str, &str, u32)] = &[
            ("", &row.title, ink()),
            ("Authors", &row.author, blue()),
            ("Formats", &row.formats_display, blue()),
            ("Rating", &rating, gold()),
            ("Series", &row.series_display, blue()),
            ("Tags", &row.tags, blue()),
            ("Publisher", &row.publisher, blue()),
            ("Published", &row.pubdate, muted()),
            ("Added", &row.timestamp, muted()),
            ("Ids", &idents, muted()),
            ("Path", "Click to open folder", blue()),
        ];
        for &(name, value, color) in items {
            if value.is_empty() {
                continue;
            }
            let s = if name.is_empty() {
                value.to_string()
            } else {
                format!("{name}:  {value}")
            };
            let mut measure = r;
            DrawTextW(
                dc,
                wide(&s).as_ptr(),
                -1,
                &mut measure,
                DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
            );
            text(dc, r, &s, color, DT_WORDBREAK);
            r.top = measure.bottom + 7;
            if r.top >= r.bottom - 16 {
                return;
            }
        }
        if !row.comments_plain.is_empty() && r.top < r.bottom - 20 {
            r.top += 4;
            text(dc, r, &row.comments_plain, ink(), DT_WORDBREAK);
        }
    } else if let Some(i) = TOOLS.iter().position(|t| t.0 == id) {
        if let Some(icon) = &state.icons[i] {
            icon.paint(dc, r.right / 2, 4);
        }
        r.top = 46;
        let label = if id == 9 && state.server_url.is_some() {
            "Server: ON"
        } else {
            TOOLS[i].1
        };
        text(dc, r, label, ink(), DT_CENTER | DT_SINGLELINE);
        if d.itemState & ODS_FOCUS != 0 {
            DrawFocusRect(dc, &d.rcItem);
        }
    } else {
        fill(
            dc,
            &r,
            if selected {
                c
            } else if dark() {
                0x444444
            } else {
                0xe3e3e3
            },
        );
        text(
            dc,
            r,
            match id {
                14 => "All books",
                15 => "×",
                _ => "Search",
            },
            ink(),
            DT_CENTER | DT_SINGLELINE | DT_VCENTER,
        );
    }
}

pub unsafe extern "system" fn list_proc(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if m == WM_NOTIFY && (*(l as *const NMHDR)).code == NM_CUSTOMDRAW {
        let cd = &*(l as *const NMCUSTOMDRAW);
        if cd.dwDrawStage == CDDS_PREPAINT {
            return CDRF_NOTIFYITEMDRAW as _;
        }
        if cd.dwDrawStage == CDDS_ITEMPREPAINT {
            let mut r = cd.rc;
            fill(cd.hdc, &r, 0x242424);
            r.right -= 1;
            r.bottom -= 1;
            fill(cd.hdc, &r, 0x414141);
            r.left += 6;
            let mut buf = [0u16; 128];
            let mut col = LVCOLUMNW {
                mask: LVCF_TEXT,
                pszText: buf.as_mut_ptr(),
                cchTextMax: 128,
                ..Default::default()
            };
            SendMessageW(h, LVM_GETCOLUMNW, cd.dwItemSpec, (&raw mut col) as _);
            let label =
                String::from_utf16_lossy(&buf[..buf.iter().position(|&v| v == 0).unwrap_or(128)]);
            text(cd.hdc, r, &label, ink(), DT_SINGLELINE | DT_VCENTER);
            return CDRF_SKIPDEFAULT as _;
        }
    }
    windows_sys::Win32::UI::Shell::DefSubclassProc(h, m, w, l)
}
