use super::*;
use std::{
    borrow::Cow,
    sync::{
        OnceLock,
        atomic::{AtomicI32, AtomicUsize, Ordering::Relaxed},
    },
};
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
    ("Rating", include_bytes!("../../assets/rating.png")),
    ("Tags", include_bytes!("../../assets/tags.png")),
    (
        "Identifiers",
        include_bytes!("../../assets/identifiers.png"),
    ),
];

pub const COLUMNS: &[(&str, i32)] = &[
    ("Title", 320),
    ("Author(s)", 185),
    ("Date", 108),
    ("Size (MB)", 88),
    ("Rating", 96),
    ("Tags", 160),
    ("Series", 170),
    ("Publisher", 140),
    ("Published", 108),
    ("Formats", 110),
];

pub fn dark() -> bool {
    static DARK: OnceLock<bool> = OnceLock::new();
    *DARK.get_or_init(|| unsafe {
        if let Some(theme) = std::env::var_os("LEAF_THEME") {
            return theme == "dark";
        }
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
/// Converts 0xRRGGBB to a Win32 COLORREF, picking the value for the current theme.
fn shade(light: u32, dark_theme: u32) -> u32 {
    let c = if dark() { dark_theme } else { light };
    c >> 16 | c & 0xff00 | (c & 255) << 16
}
pub fn bg() -> u32 {
    shade(0xf6f7f9, 0x202124)
}
pub fn paper() -> u32 {
    shade(0xffffff, 0x18191b)
}
pub fn ink() -> u32 {
    shade(0x1b1c1f, 0xe8e9eb)
}
pub fn muted() -> u32 {
    shade(0x5f636b, 0xa3a6ad)
}
fn accent() -> u32 {
    shade(0x0b5cbd, 0x7db4ff)
}
fn gold() -> u32 {
    shade(0xb87900, 0xf5b93c)
}
fn line() -> u32 {
    shade(0xe0e2e6, 0x36383c)
}
fn hover() -> u32 {
    shade(0xe8eaee, 0x303236)
}
fn selection() -> u32 {
    shade(0xd6e6fb, 0x24466f)
}

static DPI: AtomicI32 = AtomicI32::new(96);
/// Scales a length designed for 96 DPI to the window's display.
pub fn px(v: i32) -> i32 {
    (v * DPI.load(Relaxed) + 48).div_euclid(96)
}

pub const UI: usize = 0;
pub const SMALL: usize = 1;
const STRONG: usize = 2;
const TITLE: usize = 3;
const GLYPH: usize = 4;
static FONTS: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
pub fn font(i: usize) -> HFONT {
    FONTS[i].load(Relaxed) as _
}
/// Creates the fonts for `dpi`. Returns the old ones, to delete once no control uses them.
pub unsafe fn set_dpi(dpi: u32) -> [usize; 5] {
    DPI.store(dpi as i32, Relaxed);
    let specs = [
        (15, 400, w!("Segoe UI")),
        (13, 400, w!("Segoe UI")),
        (14, 600, w!("Segoe UI")),
        (21, 600, w!("Segoe UI")),
        (12, 400, w!("Segoe MDL2 Assets")),
    ];
    std::array::from_fn(|i| {
        let (size, weight, face) = specs[i];
        let new = CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face);
        FONTS[i].swap(new as usize, Relaxed)
    })
}
pub unsafe fn delete_fonts(fonts: [usize; 5]) {
    for f in fonts {
        if f != 0 {
            DeleteObject(f as _);
        }
    }
}

/// Gives scroll bars and menus the dark style. Windows only exports this by ordinal.
pub unsafe fn enable_dark_controls() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    if let Some(f) = GetProcAddress(LoadLibraryW(w!("uxtheme.dll")), 135 as _) {
        let set_app_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
        set_app_mode(2);
    }
}

pub fn load_icons() -> Vec<Option<Picture>> {
    let (tool, group) = (px(32) as u32, px(18) as u32);
    TOOLS
        .iter()
        .map(|t| Picture::new(t.2, tool, tool))
        .chain(GROUPS.iter().map(|g| Picture::new(g.1, group, group)))
        .collect()
}

/// Applies the current DPI to everything the list and sidebar size themselves.
pub unsafe fn size_lists(h: HWND, old_dpi: Option<i32>) {
    let list = GetDlgItem(h, 11);
    // Report rows take their height from the small image list.
    let images = ImageList_Create(1, px(32), ILC_COLOR32, 1, 1);
    let old = SendMessageW(list, LVM_SETIMAGELIST, LVSIL_SMALL as _, images);
    if old != 0 {
        ImageList_Destroy(old);
    }
    if let Some(old_dpi) = old_dpi {
        for i in 0..COLUMNS.len() {
            let width = SendMessageW(list, LVM_GETCOLUMNWIDTH, i, 0) as i32;
            let width = width * DPI.load(Relaxed) / old_dpi;
            SendMessageW(list, LVM_SETCOLUMNWIDTH, i, width as _);
        }
    }
    SendMessageW(GetDlgItem(h, 17), LB_SETITEMHEIGHT, 0, px(30) as _);
}
pub fn dpi() -> i32 {
    DPI.load(Relaxed)
}

unsafe fn fill(dc: HDC, r: &RECT, c: u32) {
    SetDCBrushColor(dc, c);
    FillRect(dc, r, GetStockObject(DC_BRUSH));
}
fn mix(a: u32, b: u32, amount: f32) -> u32 {
    (0..3).fold(0, |out, i| {
        let (a, b) = ((a >> (8 * i) & 255) as f32, (b >> (8 * i) & 255) as f32);
        out | ((a + (b - a) * amount).round() as u32) << (8 * i)
    })
}
/// GDI has no smooth curves, so the corner pixels are blended with `under` here.
unsafe fn round(dc: HDC, r: &RECT, radius: i32, c: u32, under: u32) {
    let radius = radius
        .min((r.right - r.left) / 2)
        .min((r.bottom - r.top) / 2);
    if radius <= 0 {
        return fill(dc, r, c);
    }
    let middle = RECT {
        top: r.top + radius,
        bottom: r.bottom - radius,
        ..*r
    };
    fill(dc, &middle, c);
    for (top, bottom) in [(r.top, middle.top), (middle.bottom, r.bottom)] {
        let band = RECT {
            left: r.left + radius,
            top,
            right: r.right - radius,
            bottom,
        };
        fill(dc, &band, c);
    }
    for y in 0..radius {
        for x in 0..radius {
            let (dx, dy) = (
                radius as f32 - x as f32 - 0.5,
                radius as f32 - y as f32 - 0.5,
            );
            let cover = (radius as f32 - dx.hypot(dy) + 0.5).clamp(0., 1.);
            let c = mix(under, c, cover);
            for px in [r.left + x, r.right - 1 - x] {
                SetPixelV(dc, px, r.top + y, c);
                SetPixelV(dc, px, r.bottom - 1 - y, c);
            }
        }
    }
}
unsafe fn outlined(dc: HDC, r: &RECT, radius: i32, border: u32, inside: u32, under: u32) {
    round(dc, r, radius, border, under);
    let w = px(1);
    round(dc, &inset(*r, w, w), radius - w, inside, border);
}
fn inset(r: RECT, x: i32, y: i32) -> RECT {
    RECT {
        left: r.left + x,
        top: r.top + y,
        right: r.right - x,
        bottom: r.bottom - y,
    }
}
unsafe fn text(dc: HDC, face: usize, mut rect: RECT, s: &str, c: u32, flags: u32) {
    let old = SelectObject(dc, font(face));
    SetTextColor(dc, c);
    SetBkMode(dc, TRANSPARENT as i32);
    DrawTextW(
        dc,
        wide(s).as_ptr(),
        -1,
        &mut rect,
        flags | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    SelectObject(dc, old);
}
unsafe fn measure(dc: HDC, face: usize, mut rect: RECT, s: &str) -> RECT {
    let old = SelectObject(dc, font(face));
    let flags = DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX;
    DrawTextW(dc, wide(s).as_ptr(), -1, &mut rect, flags);
    SelectObject(dc, old);
    rect
}
/// Draws off screen, then copies the result over `r`, so nothing flickers.
unsafe fn buffered(dc: HDC, r: &RECT, paint: impl FnOnce(HDC, RECT)) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 {
        return;
    }
    let mem = CreateCompatibleDC(dc);
    let bitmap = CreateCompatibleBitmap(dc, w, h);
    let old = SelectObject(mem, bitmap);
    paint(
        mem,
        RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        },
    );
    BitBlt(dc, r.left, r.top, w, h, mem, 0, 0, SRCCOPY);
    SelectObject(mem, old);
    DeleteObject(bitmap);
    DeleteDC(mem);
}
pub struct Picture {
    width: i32,
    height: i32,
    /// Premultiplied BGRA, as AlphaBlend expects.
    data: Vec<u8>,
}
impl Picture {
    pub fn new(bytes: &[u8], w: u32, h: u32) -> Option<Self> {
        let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(12000);
        limits.max_image_height = Some(12000);
        decoder.limits(limits);
        let mut image = decoder.decode().ok()?;
        // A quick pass first keeps large covers fast. The second pass sets the sharpness.
        if image.width() > w * 3 || image.height() > h * 3 {
            image = image.thumbnail(w * 2, h * 2);
        }
        let mut image = image.to_rgba8();
        for p in image.pixels_mut() {
            let a = p[3] as u32;
            for i in 0..3 {
                p[i] = (p[i] as u32 * a / 255) as u8;
            }
            p.0.swap(0, 2);
        }
        let mut image = image::DynamicImage::ImageRgba8(image)
            .resize(w, h, image::imageops::FilterType::CatmullRom)
            .into_rgba8();
        // Sharpening can push a colour above its alpha, which would wrap when blended.
        for p in image.pixels_mut() {
            for i in 0..3 {
                p[i] = p[i].min(p[3]);
            }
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
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(self.data.as_ptr(), bits.cast(), self.data.len());
        let mem = CreateCompatibleDC(dc);
        let old = SelectObject(mem, bitmap);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as _,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as _,
        };
        let (w, h) = (self.width, self.height);
        AlphaBlend(dc, center - w / 2, y, w, h, mem, 0, 0, w, h, blend);
        SelectObject(mem, old);
        DeleteObject(bitmap);
        DeleteDC(mem);
    }
}

struct Geometry {
    columns: i32,
    step: i32,
    gap: i32,
    toolbar: i32,
    search: RECT,
    body: i32,
    left: i32,
    right: i32,
    status: i32,
}
fn geometry(width: i32, height: i32) -> Geometry {
    let count = TOOLS.len() as i32;
    let (pad, step, gap) = (px(8), px(104), px(17));
    let one_row = width >= pad * 2 + step * count + gap * 2;
    let columns = if one_row {
        count
    } else {
        ((width - pad * 2) / px(96)).clamp(1, count)
    };
    let step = if one_row {
        step
    } else {
        (width - pad * 2) / columns
    };
    let rows = (count + columns - 1) / columns;
    let toolbar = pad + rows * px(66) + px(4);
    let top = toolbar + px(9);
    Geometry {
        columns,
        step,
        gap: if one_row { gap } else { 0 },
        toolbar,
        search: RECT {
            left: px(120),
            top,
            right: width - px(12),
            bottom: top + px(34),
        },
        body: top + px(34 + 9),
        left: if width >= px(780) {
            (width / 6).clamp(px(200), px(270))
        } else {
            0
        },
        right: if width >= px(1000) { px(300) } else { 0 },
        status: height - px(28),
    }
}
/// Toolbar gaps follow View and Library, splitting it into books, library and app.
fn gaps_before(i: i32) -> i32 {
    i32::from(i > 3) + i32::from(i > 6)
}
pub unsafe fn layout(h: HWND, width: i32, height: i32) {
    let place = |id, x, y, w: i32, ht: i32| {
        MoveWindow(GetDlgItem(h, id), x, y, w.max(0), ht.max(0), 0);
    };
    let g = geometry(width, height);
    for (i, (id, _, _)) in TOOLS.iter().enumerate() {
        let i = i as i32;
        let x = px(8) + i % g.columns * g.step + gaps_before(i) * g.gap;
        let y = px(6) + i / g.columns * px(66);
        place(*id as i32, x, y, g.step - px(2), px(64));
    }
    let s = g.search;
    let box_height = s.bottom - s.top;
    let icon = box_height - px(6);
    place(14, px(12), s.top, px(98), box_height);
    place(16, s.left + px(3), s.top + px(3), icon, icon);
    place(15, s.right - px(3) - icon, s.top + px(3), icon, icon);
    let x = s.left + icon + px(8);
    place(10, x, s.top + px(7), s.right - x - icon - px(8), px(21));
    let tall = g.status - g.body;
    place(17, px(6), g.body + px(6), g.left - px(12), tall - px(8));
    place(11, g.left, g.body, width - g.left - g.right, tall);
    place(19, width - g.right + 1, g.body, g.right - 1, tall);
    place(12, px(14), g.status + px(6), width - px(140), px(20));
    place(21, width - px(114), g.status + px(6), px(100), px(20));
    // Resized controls keep their old pixels, which would misplace right-aligned text.
    RedrawWindow(h, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
}
/// Everything behind the controls: panel edges and the search box.
pub unsafe fn paint_window(h: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(h, &mut ps);
    let mut client = RECT::default();
    GetClientRect(h, &mut client);
    buffered(dc, &client, |dc, r| {
        let g = geometry(r.right, r.bottom);
        fill(dc, &r, bg());
        let across = |y| RECT {
            left: 0,
            top: y,
            right: r.right,
            bottom: y + 1,
        };
        for y in [g.toolbar, g.body - 1, g.status] {
            fill(dc, &across(y), line());
        }
        for x in [g.left - 1, r.right - g.right] {
            let edge = RECT {
                left: x,
                top: g.body,
                right: x + 1,
                bottom: g.status,
            };
            fill(dc, &edge, line());
        }
        if g.gap > 0 {
            for i in [4, 7] {
                let x = px(8) + i * g.step + gaps_before(i) * g.gap - g.gap / 2 - px(1);
                let edge = RECT {
                    left: x,
                    top: px(16),
                    right: x + 1,
                    bottom: g.toolbar - px(14),
                };
                fill(dc, &edge, line());
            }
        }
        let focused = GetFocus() == GetDlgItem(h, 10);
        let border = if focused { accent() } else { line() };
        outlined(dc, &g.search, px(6), border, paper(), bg());
    });
    EndPaint(h, &ps);
}

/// The button or sidebar row under the mouse. Rows are stored as ROW + index.
static HOT: AtomicUsize = AtomicUsize::new(0);
const ROW: usize = 1 << 20;
pub unsafe extern "system" fn hover_proc(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if m == WM_MOUSEMOVE || m == WM_MOUSELEAVE {
        let new = if m == WM_MOUSELEAVE {
            0
        } else if id == 17 {
            let hit = SendMessageW(h, LB_ITEMFROMPOINT, 0, l) as usize;
            if hit >> 16 == 0 { ROW + hit } else { 0 }
        } else {
            id
        };
        let old = HOT.swap(new, Relaxed);
        if old != new {
            for row in [old, new] {
                if id == 17 && row >= ROW {
                    let mut r = RECT::default();
                    SendMessageW(h, LB_GETITEMRECT, row - ROW, (&raw mut r) as _);
                    InvalidateRect(h, &r, 0);
                }
            }
            if id != 17 {
                InvalidateRect(h, null(), 0);
            }
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut track);
        }
    }
    DefSubclassProc(h, m, w, l)
}

const VCENTER: u32 = DT_SINGLELINE | DT_VCENTER;
pub unsafe fn draw(d: &DRAWITEMSTRUCT, state: &State) {
    let id = d.CtlID as usize;
    buffered(d.hDC, &d.rcItem, |dc, r| {
        let on_paper = matches!(id, 15 | 16);
        fill(dc, &r, if on_paper { paper() } else { bg() });
        match id {
            17 => draw_facet(dc, r, d, state),
            19 => draw_details(dc, r, state),
            _ => draw_button(dc, r, d, state),
        }
    });
}
unsafe fn draw_facet(dc: HDC, r: RECT, d: &DRAWITEMSTRUCT, state: &State) {
    let Some((group, value)) = state.browser.get(d.itemID as usize) else {
        return;
    };
    let pill = inset(r, 0, px(1));
    if d.itemState & ODS_SELECTED != 0 {
        round(dc, &pill, px(5), selection(), bg());
    } else if HOT.load(Relaxed) == ROW + d.itemID as usize {
        round(dc, &pill, px(5), hover(), bg());
    }
    let count = match value {
        Some((_, n)) => *n,
        None => state.facets[*group].len(),
    };
    let mut right = r;
    right.right -= px(10);
    text(
        dc,
        SMALL,
        right,
        &count.to_string(),
        muted(),
        DT_RIGHT | VCENTER,
    );
    let mut label = r;
    label.right -= px(48);
    if let Some((name, _)) = value {
        label.left += px(50);
        let color = if *group == 4 { gold() } else { ink() };
        text(dc, UI, label, name, color, VCENTER);
    } else {
        let mut arrow = r;
        arrow.left += px(7);
        let glyph = if state.expanded[*group] {
            "\u{e70d}"
        } else {
            "\u{e76c}"
        };
        text(dc, GLYPH, arrow, glyph, muted(), VCENTER);
        if let Some(icon) = &state.icons[TOOLS.len() + group] {
            icon.paint(dc, r.left + px(35), (r.bottom - icon.height) / 2);
        }
        label.left += px(50);
        text(dc, UI, label, GROUPS[*group].0, ink(), VCENTER);
    }
}
unsafe fn draw_details(dc: HDC, r: RECT, state: &State) {
    let Some(row) = state.selected.and_then(|i| state.rows.get(i)) else {
        let message = if state.rows.is_empty() {
            ""
        } else {
            "No book selected"
        };
        return text(dc, UI, r, message, muted(), DT_CENTER | VCENTER);
    };
    let mut r = inset(r, px(20), px(20));
    if let Some(pic) = &state.cover {
        let center = (r.left + r.right) / 2;
        let left = center - pic.width / 2;
        let frame = RECT {
            left: left - 1,
            top: r.top - 1,
            right: left + pic.width + 1,
            bottom: r.top + pic.height + 1,
        };
        fill(dc, &frame, line());
        pic.paint(dc, center, r.top);
        r.top += pic.height + px(18);
    }
    for (face, value, color, space) in [
        (TITLE, &row.title, ink(), 4),
        (UI, &row.author, accent(), 14),
    ] {
        if !value.is_empty() && r.top < r.bottom {
            text(dc, face, r, value, color, DT_WORDBREAK);
            r.top = measure(dc, face, r, value).bottom + px(space);
        }
    }
    let idents = row
        .identifiers
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(", ");
    let items: &[(&str, &str, u32)] = &[
        ("Rating", crate::library::format_rating(row.rating), gold()),
        ("Series", &row.series_display, ink()),
        ("Tags", &row.tags, ink()),
        ("Formats", &row.formats_display, ink()),
        ("Publisher", &row.publisher, ink()),
        ("Published", &nice_date(&row.pubdate), ink()),
        ("Added", &nice_date(&row.timestamp), ink()),
        ("Ids", &idents, ink()),
        ("Folder", "Click to open", accent()),
    ];
    for &(name, value, color) in items {
        if value.is_empty() {
            continue;
        }
        if r.top >= r.bottom - px(16) {
            return;
        }
        let column = RECT {
            left: r.left + px(76),
            ..r
        };
        text(dc, UI, r, name, muted(), DT_SINGLELINE);
        text(dc, UI, column, value, color, DT_WORDBREAK);
        r.top = measure(dc, UI, column, value).bottom + px(5);
    }
    if !row.comments_plain.is_empty() && r.top < r.bottom - px(40) {
        r.top += px(9);
        let rule = RECT {
            bottom: r.top + 1,
            ..r
        };
        fill(dc, &rule, line());
        r.top += px(12);
        let flags = DT_WORDBREAK | DT_EDITCONTROL;
        text(dc, UI, r, &row.comments_plain, ink(), flags);
    }
}
unsafe fn draw_button(dc: HDC, r: RECT, d: &DRAWITEMSTRUCT, state: &State) {
    let id = d.CtlID as usize;
    let pressed = d.itemState & ODS_SELECTED != 0;
    let hot = HOT.load(Relaxed) == id;
    let under = if matches!(id, 15 | 16) { paper() } else { bg() };
    let face = if pressed {
        line()
    } else if hot {
        hover()
    } else {
        under
    };
    let empty_search = id == 15 && GetWindowTextLengthW(GetDlgItem(GetParent(d.hwndItem), 10)) == 0;
    if empty_search {
        return;
    }
    if id == 14 {
        let inside = if pressed || hot { face } else { paper() };
        outlined(dc, &r, px(6), line(), inside, under);
    } else {
        round(dc, &r, px(6), face, under);
    }
    if d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0 {
        outlined(dc, &r, px(6), accent(), face, under);
    }
    if let Some(i) = TOOLS.iter().position(|t| t.0 == id) {
        if let Some(icon) = &state.icons[i] {
            icon.paint(dc, r.right / 2, px(6));
        }
        // These open a menu.
        if matches!(id, 3 | 9 | 18) {
            let arrow = RECT {
                left: r.right / 2 + px(22),
                bottom: px(44),
                ..r
            };
            text(dc, GLYPH, arrow, "\u{e70d}", muted(), VCENTER);
        }
        let on = id == 9 && state.server_url.is_some();
        let label = if on { "Server: ON" } else { TOOLS[i].1 };
        let color = if on { accent() } else { ink() };
        let below = RECT { top: px(41), ..r };
        text(dc, SMALL, below, label, color, DT_CENTER | DT_SINGLELINE);
    } else {
        let (font, label, color) = match id {
            14 => (UI, "All books", ink()),
            15 => (GLYPH, "\u{e711}", muted()),
            _ => (GLYPH, "\u{e721}", muted()),
        };
        text(dc, font, r, label, color, DT_CENTER | VCENTER);
    }
}

/// "2026-01-31" becomes "31 Jan 2026". Anything else is returned unchanged.
fn nice_date(s: &str) -> Cow<'_, str> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = s.splitn(3, '-');
    if let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next())
        && let Some(month) = month
            .parse::<usize>()
            .ok()
            .and_then(|m| MONTHS.get(m.wrapping_sub(1)))
        && let Ok(day) = day.parse::<u8>()
    {
        return format!("{day} {month} {year}").into();
    }
    s.into()
}
#[test]
fn dates_are_readable() {
    assert_eq!(nice_date("2026-01-31"), "31 Jan 2026");
    for unchanged in ["", "2026", "2026-13-01", "2026-00-01", "a-b-c"] {
        assert_eq!(nice_date(unchanged), unchanged);
    }
}
pub fn cell(r: &BookRow, column: usize) -> Cow<'_, str> {
    match column {
        0 => (&r.title).into(),
        1 => (&r.author).into(),
        2 => nice_date(&r.timestamp),
        3 if r.size > 0 => format!("{:.2}", r.size as f64 / 1_048_576.0).into(),
        3 => "".into(),
        4 => library::format_rating(r.rating).into(),
        5 => (&r.tags).into(),
        6 => (&r.series_display).into(),
        7 => (&r.publisher).into(),
        8 => nice_date(&r.pubdate),
        _ => (&r.formats_display).into(),
    }
}
pub unsafe fn draw_row(list: HWND, dc: HDC, item: usize, state: &State) {
    let Some(book) = state.indices.get(item).map(|&i| &state.rows[i]) else {
        return;
    };
    let mut row = RECT {
        left: LVIR_BOUNDS as _,
        ..Default::default()
    };
    SendMessageW(list, LVM_GETITEMRECT, item, (&raw mut row) as _);
    let mut client = RECT::default();
    GetClientRect(list, &mut client);
    let mut left = row.left;
    row.left = 0;
    row.right = client.right;
    let flags = SendMessageW(
        list,
        LVM_GETITEMSTATE,
        item,
        (LVIS_SELECTED | LVIS_FOCUSED) as _,
    ) as u32;
    let selected = flags & LVIS_SELECTED != 0;
    let back = if selected {
        selection()
    } else if item % 2 == 1 {
        shade(0xf9fafb, 0x1c1d20)
    } else {
        paper()
    };
    fill(dc, &row, back);
    if flags & LVIS_FOCUSED != 0 && GetFocus() == list {
        let bar = RECT {
            right: px(3),
            ..row
        };
        fill(dc, &bar, accent());
    }
    for column in 0..COLUMNS.len() {
        let width = SendMessageW(list, LVM_GETCOLUMNWIDTH, column, 0) as i32;
        let r = RECT {
            left: left + px(10),
            right: left + width - px(6),
            ..row
        };
        left += width;
        if r.right <= r.left || r.right < 0 || r.left > client.right {
            continue;
        }
        let color = match column {
            4 => gold(),
            0 | 1 => ink(),
            _ if selected => ink(),
            _ => muted(),
        };
        text(dc, UI, r, &cell(book, column), color, VCENTER);
    }
}

pub unsafe extern "system" fn header_proc(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let result = DefSubclassProc(h, m, w, l);
    if m == HDM_LAYOUT && result != 0 {
        let layout = &*(l as *const HDLAYOUT);
        (*layout.pwpos).cy = px(34);
        (*layout.prc).top = px(34);
    }
    result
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
            return (CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT) as _;
        }
        if cd.dwDrawStage == CDDS_POSTPAINT {
            // The part of the header after the last column.
            let mut r = RECT::default();
            let mut last = RECT::default();
            GetClientRect(cd.hdr.hwndFrom, &mut r);
            let i = COLUMNS.len() - 1;
            SendMessageW(cd.hdr.hwndFrom, HDM_GETITEMRECT, i, (&raw mut last) as _);
            r.left = last.right;
            if r.left < r.right {
                fill(cd.hdc, &r, bg());
                r.top = r.bottom - 1;
                fill(cd.hdc, &r, line());
            }
            return 0;
        }
        if cd.dwDrawStage == CDDS_ITEMPREPAINT {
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
            let name = label.trim_end_matches([' ', '▲', '▼']);
            let hot = cd.uItemState & (CDIS_HOT | CDIS_SELECTED) != 0;
            buffered(cd.hdc, &cd.rc, |dc, mut r| {
                fill(dc, &r, if hot { hover() } else { bg() });
                let under = RECT {
                    top: r.bottom - 1,
                    ..r
                };
                fill(dc, &under, line());
                let edge = RECT {
                    left: r.right - 1,
                    top: px(9),
                    right: r.right,
                    bottom: r.bottom - px(9),
                };
                fill(dc, &edge, line());
                r.right -= px(8);
                if name != label {
                    let up = label.ends_with('▲');
                    let glyph = if up { "\u{e70e}" } else { "\u{e70d}" };
                    text(dc, GLYPH, r, glyph, accent(), DT_RIGHT | VCENTER);
                    r.right -= px(16);
                }
                r.left += px(10);
                let color = if name != label { ink() } else { muted() };
                text(dc, STRONG, r, name, color, VCENTER);
            });
            return CDRF_SKIPDEFAULT as _;
        }
    }
    DefSubclassProc(h, m, w, l)
}
