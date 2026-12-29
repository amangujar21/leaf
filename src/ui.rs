#![allow(unsafe_op_in_unsafe_fn)]
mod chrome;
use crate::library::{self, Row};
use anyhow::{Result, ensure};
use chrome::*;
use std::{
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{Dialogs::*, *},
            Input::KeyboardAndMouse::SetFocus,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn message(s: &str) {
    unsafe {
        MessageBoxW(null_mut(), wide(s).as_ptr(), w!("Leaf"), MB_OK);
    }
}
const ACTION: u32 = WM_APP + 10;
struct State {
    rows: Vec<Row>,
    indices: Vec<usize>,
    sort: usize,
    desc: bool,
    jobs: usize,
    icons: Vec<Option<Picture>>,
    selected: Option<usize>,
    cover: Option<Picture>,
    facets: [Vec<String>; 5],
    browser: Vec<(usize, Option<String>)>,
    expanded: Option<usize>,
    filter: Option<(usize, String)>,
}
fn values(row: &Row, group: usize) -> impl Iterator<Item = &str> {
    let (s, sep) = match group {
        0 => (&row.author, " & "),
        1 => (&row.series, ""),
        2 => (&row.format, ""),
        3 => (&row.publisher, ""),
        _ => (&row.tags, ", "),
    };
    s.split(if sep.is_empty() { "\0" } else { sep })
        .filter(|v| !v.is_empty())
}
unsafe fn browser(h: HWND, state: &mut State) {
    let list = GetDlgItem(h, 17);
    SendMessageW(list, WM_SETREDRAW, 0, 0);
    SendMessageW(list, LB_RESETCONTENT, 0, 0);
    state.browser.clear();
    for g in 0..GROUPS.len() {
        state.browser.push((g, None));
        if state.expanded == Some(g) {
            state
                .browser
                .extend(state.facets[g].iter().map(|v| (g, Some(v.clone()))));
        }
    }
    for _ in &state.browser {
        SendMessageW(list, LB_ADDSTRING, 0, 0);
    }
    SendMessageW(list, WM_SETREDRAW, 1, 0);
    InvalidateRect(list, null(), 1);
}
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_CLOSE => {
            let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
            if !ptr.is_null() && (*ptr).jobs > 0 {
                SetWindowTextW(
                    GetDlgItem(h, 12),
                    w!("Please wait for the current jobs to finish."),
                );
            } else {
                DestroyWindow(h);
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_SIZE => {
            let width = l as i32 & 65535;
            let height = (l >> 16) as i32 & 65535;
            layout(h, width, height);
            0
        }
        WM_GETMINMAXINFO => {
            (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 560, y: 410 };
            0
        }
        WM_MEASUREITEM => {
            (*(l as *mut MEASUREITEMSTRUCT)).itemHeight = 25;
            1
        }
        WM_DRAWITEM => {
            let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
            if !state.is_null() {
                draw(&*(l as *const DRAWITEMSTRUCT), &*state);
            }
            1
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let dc = w as HDC;
            let color = if m == WM_CTLCOLOREDIT { paper() } else { bg() };
            SetTextColor(dc, ink());
            SetBkColor(dc, color);
            SetDCBrushColor(dc, color);
            GetStockObject(DC_BRUSH) as isize
        }
        WM_COMMAND => {
            let id = w & 65535;
            if match id {
                10 => w >> 16 == EN_CHANGE as usize,
                17 => w >> 16 == LBN_SELCHANGE as usize,
                _ => w >> 16 == 0,
            } {
                PostMessageW(h, ACTION, id, 0);
            }
            0
        }
        WM_NOTIFY => {
            let hdr = &*(l as *const NMHDR);
            if hdr.idFrom == 11 {
                match hdr.code {
                    LVN_ITEMCHANGED | LVN_ODSTATECHANGED => {
                        PostMessageW(h, ACTION, 22, 0);
                    }
                    NM_CUSTOMDRAW => {
                        let d = &mut *(l as *mut NMLVCUSTOMDRAW);
                        match d.nmcd.dwDrawStage {
                            CDDS_PREPAINT => return CDRF_NOTIFYITEMDRAW as isize,
                            CDDS_ITEMPREPAINT => {
                                d.clrTextBk = if d.nmcd.dwItemSpec % 2 == 0 {
                                    paper()
                                } else if dark() {
                                    0x2c2c2c
                                } else {
                                    0xf5f5f5
                                };
                                d.clrText = ink();
                                if SendMessageW(
                                    hdr.hwndFrom,
                                    LVM_GETITEMSTATE,
                                    d.nmcd.dwItemSpec,
                                    LVIS_SELECTED as _,
                                ) != 0
                                {
                                    d.nmcd.uItemState &= !CDIS_SELECTED;
                                    d.clrTextBk = 0x91572c;
                                    d.clrText = 0xffffff;
                                }
                                return CDRF_NEWFONT as isize;
                            }
                            _ => {}
                        }
                    }
                    NM_DBLCLK | NM_RETURN => {
                        PostMessageW(h, ACTION, 2, 0);
                    }
                    LVN_COLUMNCLICK => {
                        PostMessageW(h, ACTION, 20, (*(l as *const NMLISTVIEW)).iSubItem as isize);
                    }
                    LVN_GETDISPINFOW => {
                        let item = &mut (*(l as *mut NMLVDISPINFOW)).item;
                        let state = GetWindowLongPtrW(h, GWLP_USERDATA) as *const State;
                        if state.is_null() || item.cchTextMax <= 0 || item.pszText.is_null() {
                            return 0;
                        }
                        let state = &*state;
                        if let Some(&idx) = state.indices.get(item.iItem as usize) {
                            let r = &state.rows[idx];
                            let s = match item.iSubItem {
                                0 => &r.title,
                                1 => &r.author,
                                2 => &r.format,
                                3 => &format!("{:.2}", r.size as f64 / 1048576.),
                                _ => &r.id.to_string(),
                            };
                            let out = std::slice::from_raw_parts_mut(
                                item.pszText,
                                item.cchTextMax as usize,
                            );
                            let mut i = 0;
                            for c in s.encode_utf16().take(out.len() - 1) {
                                out[i] = c;
                                i += 1
                            }
                            out[i] = 0;
                        }
                    }
                    _ => {}
                }
            }
            0
        }
        _ => DefWindowProcW(h, m, w, l),
    }
}
pub fn pick_cover() -> Option<PathBuf> {
    unsafe { dialog(null_mut(), None, false, true) }
}
unsafe fn choose(h: HWND, save: Option<&Path>, convert: bool) -> Option<PathBuf> {
    dialog(h, save, convert, false)
}
unsafe fn dialog(h: HWND, save: Option<&Path>, convert: bool, cover: bool) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut dlg: OPENFILENAMEW = std::mem::zeroed();
    dlg.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    dlg.hwndOwner = h;
    dlg.lpstrFile = buf.as_mut_ptr();
    dlg.nMaxFile = buf.len() as u32;
    dlg.Flags = OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_EXPLORER;
    dlg.lpstrFilter = w!(
        "Books\0*.epub;*.pdf;*.mobi;*.azw3;*.txt;*.html;*.htm;*.xhtml;*.fb2;*.docx;*.odt;*.md;*.markdown;*.azw;*.prc;*.cbz\0All files\0*.*\0"
    );
    if cover {
        dlg.lpstrFilter =
            w!("Cover images\0*.jpg;*.jpeg;*.png;*.bmp;*.webp;*.gif\0All files\0*.*\0");
    }
    let ok = if let Some(p) = save {
        let mut name = p.file_name()?.to_os_string();
        if convert {
            let suffix = if crate::ext(p) == "epub" {
                "txt"
            } else {
                "epub"
            };
            name = p.with_extension(suffix).file_name()?.to_os_string();
            dlg.lpstrTitle =
                w!("Convert book — type .epub .pdf .txt .html .docx .odt .fb2 .rtf .azw3 or .mobi");
        }
        dlg.lpstrFilter = w!("Choose format by filename extension\0*.*\0");
        for (slot, c) in buf.iter_mut().zip(name.encode_wide()) {
            *slot = c
        }
        GetSaveFileNameW(&mut dlg)
    } else {
        dlg.Flags |= OFN_FILEMUSTEXIST;
        GetOpenFileNameW(&mut dlg)
    };
    if ok == 0 {
        return None;
    }
    Some(std::ffi::OsString::from_wide(&buf[..buf.iter().position(|c| *c == 0)?]).into())
}
pub fn pick_book() -> Option<PathBuf> {
    unsafe { choose(null_mut(), None, false) }
}
type Pipe = std::process::ChildStdin;
fn prepare() -> Option<Pipe> {
    if std::env::var_os("LEAF_NO_PRELOAD").is_some() {
        return None;
    }
    let mut child = std::process::Command::new(std::env::current_exe().ok()?)
        .arg("--ready")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let pipe = child.stdin.take();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    pipe
}
fn open(p: &Path, ready: &mut Option<Pipe>) -> Result<()> {
    use std::io::Write;
    if !matches!(crate::ext(p).as_str(), "pdf" | "cbz")
        && let Some(mut pipe) = ready.take()
    {
        let sent = writeln!(pipe, "{}", serde_json::to_string(p)?).is_ok();
        *ready = prepare();
        if sent {
            return Ok(());
        }
    }
    std::process::Command::new(std::env::current_exe()?)
        .arg("open")
        .arg(p)
        .spawn()?;
    Ok(())
}
pub fn run(start: Instant, test: bool) -> Result<()> {
    unsafe {
        InitCommonControls();
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hIcon: LoadIconW(instance, 1 as _),
            hbrBackground: CreateSolidBrush(bg()),
            lpszClassName: w!("LeafLibrary"),
            ..Default::default()
        };
        ensure!(RegisterClassW(&class) != 0, "Cannot register window");
        let h = CreateWindowExW(
            0,
            class.lpszClassName,
            w!("Leaf  —  Library"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1360.min(GetSystemMetrics(SM_CXSCREEN)),
            730.min(GetSystemMetrics(SM_CYSCREEN) - 48),
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        ensure!(!h.is_null(), "Cannot create library");
        let font = CreateFontW(-15, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, w!("Segoe UI"));
        let child = |id: usize, cls, label: &str, style, x, width| {
            let c = CreateWindowExW(
                0,
                cls,
                wide(label).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | style,
                x,
                10,
                width,
                36,
                h,
                id as _,
                instance,
                null(),
            );
            SendMessageW(c, WM_SETFONT, font as usize, 1);
            c
        };
        if dark() {
            windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                h,
                20,
                (&1i32 as *const i32).cast(),
                4,
            );
        }
        for &(id, label, _) in TOOLS {
            child(id, w!("BUTTON"), label, BS_OWNERDRAW as _, 0, 0);
        }
        for (id, label) in [(14, "All books"), (15, "Clear search"), (16, "Search")] {
            child(id, w!("BUTTON"), label, BS_OWNERDRAW as _, 0, 0);
        }
        child(
            17,
            w!("LISTBOX"),
            "",
            WS_VSCROLL | (LBS_NOTIFY | LBS_OWNERDRAWFIXED | LBS_NOINTEGRALHEIGHT) as u32,
            0,
            0,
        );
        child(19, w!("STATIC"), "", 13, 0, 0);
        child(21, w!("STATIC"), "Jobs: 0", 0, 0, 0);
        let search = child(10, w!("EDIT"), "", WS_BORDER | ES_AUTOHSCROLL as u32, 0, 0);
        SendMessageW(
            search,
            EM_SETCUEBANNER,
            1,
            w!(" Search title, author, format, tags, publisher, series or identifiers") as isize,
        );
        let list = child(
            11,
            WC_LISTVIEWW,
            "",
            WS_BORDER | LVS_REPORT | LVS_OWNERDATA | LVS_SHOWSELALWAYS,
            0,
            0,
        );
        if dark() {
            windows_sys::Win32::UI::Shell::SetWindowSubclass(list, Some(list_proc), 1, 0);
            SetWindowTheme(list, w!("DarkMode_Explorer"), null());
            SetWindowTheme(
                SendMessageW(list, LVM_GETHEADER, 0, 0) as _,
                w!("DarkMode_ItemsView"),
                null(),
            );
        }
        SendMessageW(list, LVM_SETBKCOLOR, 0, paper() as _);
        SendMessageW(list, LVM_SETTEXTBKCOLOR, 0, paper() as _);
        SendMessageW(list, LVM_SETTEXTCOLOR, 0, ink() as _);
        let status = child(12, w!("STATIC"), "", 0, 0, 0);
        SendMessageW(
            list,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            0,
            (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize,
        );
        for (i, (label, width)) in [
            ("Title", 530),
            ("Author(s)", 180),
            ("Formats", 86),
            ("Size (MB)", 90),
            ("ID", 65),
        ]
        .iter()
        .enumerate()
        {
            let mut label = wide(label);
            let col = LVCOLUMNW {
                mask: LVCF_WIDTH | LVCF_TEXT,
                cx: *width,
                pszText: label.as_mut_ptr(),
                ..Default::default()
            };
            SendMessageW(list, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
        }
        let mut state = Box::new(State {
            rows: vec![],
            indices: vec![],
            sort: 4,
            desc: true,
            jobs: 0,
            icons: TOOLS
                .iter()
                .map(|t| Picture::new(t.2, 40, 40, bg()))
                .chain(GROUPS.iter().map(|t| Picture::new(t.1, 19, 19, bg())))
                .collect(),
            selected: None,
            cover: None,
            facets: Default::default(),
            expanded: None,
            browser: vec![],
            filter: None,
        });
        SetWindowLongPtrW(h, GWLP_USERDATA, (&raw mut *state) as isize);
        let set_status = |s: &str| {
            SetWindowTextW(status, wide(s).as_ptr());
        };
        set_status("Loading library…");
        ShowWindow(h, if test { SW_SHOW } else { SW_SHOWMAXIMIZED });
        let mut rect = RECT::default();
        GetClientRect(h, &mut rect);
        SendMessageW(h, WM_SIZE, 0, (rect.right | (rect.bottom << 16)) as isize);
        UpdateWindow(h);
        SetFocus(search);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        PostMessageW(h, ACTION, 5, 0);

        let (covers, images) = std::sync::mpsc::channel();
        let (requests, queue) = std::sync::mpsc::channel::<PathBuf>();
        let hwnd = h as usize;
        std::thread::spawn(move || {
            while let Ok(mut path) = queue.recv() {
                for newer in queue.try_iter() {
                    path = newer;
                }
                let pic = std::fs::metadata(&path)
                    .ok()
                    .filter(|m| m.len() < 32_000_000)
                    .and_then(|_| std::fs::read(&path).ok())
                    .and_then(|bytes| Picture::new(&bytes, 218, 300, bg()));
                if covers.send((path, pic)).is_err() {
                    break;
                }
                PostMessageW(hwnd as _, ACTION, 23, 0);
            }
        });
        let mut loaded_root = None;
        let mut ready = None;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == ACTION && msg.hwnd == h {
                match msg.wParam {
                    14 | 15 => {
                        if msg.wParam == 14 {
                            state.filter = None;
                            state.expanded = None;
                            browser(h, &mut state);
                        }
                        SetWindowTextW(search, w!(""));
                        PostMessageW(h, ACTION, 10, 0);
                        SetFocus(search);
                    }
                    16 => {
                        SetFocus(search);
                        PostMessageW(h, ACTION, 10, 0);
                    }
                    17 => {
                        let n = SendMessageW(GetDlgItem(h, 17), LB_GETCURSEL, 0, 0) as usize;
                        if let Some((g, v)) = state.browser.get(n).cloned() {
                            if let Some(value) = v {
                                state.filter = Some((g, value));
                                PostMessageW(h, ACTION, 10, 0);
                            } else {
                                state.expanded = (state.expanded != Some(g)).then_some(g);
                                browser(h, &mut state);
                            }
                        }
                    }
                    22 => {
                        let n =
                            SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                        let idx = state.indices.get(n as usize).copied();
                        if idx != state.selected {
                            state.selected = idx;
                            state.cover = None;
                            if let Some(i) = idx {
                                let _ =
                                    requests.send(state.rows[i].path.with_file_name("cover.jpg"));
                            }
                            InvalidateRect(GetDlgItem(h, 19), null(), 1);
                        }
                    }
                    23 => {
                        if let Ok((path, pic)) = images.try_recv()
                            && state.selected.is_some_and(|i| {
                                state.rows[i].path.with_file_name("cover.jpg") == path
                            })
                        {
                            state.cover = pic;
                            InvalidateRect(GetDlgItem(h, 19), null(), 1);
                        }
                    }
                    1 => {
                        if let Some(p) = choose(h, None, false)
                            && let Err(e) = open(&p, &mut ready)
                        {
                            message(&e.to_string())
                        }
                    }
                    7 | 8 => {
                        let Some(root) = &loaded_root else {
                            set_status("Refresh the library first.");
                            continue;
                        };
                        let mut cmd = std::process::Command::new(std::env::current_exe()?);
                        let mut selection = None;
                        if msg.wParam == 7 {
                            let i = SendMessageW(
                                list,
                                LVM_GETNEXTITEM,
                                usize::MAX,
                                LVNI_SELECTED as isize,
                            );
                            let Some(&idx) = state.indices.get(i as usize) else {
                                set_status("Select a book first.");
                                continue;
                            };
                            let id = state.rows[idx].id;
                            let mut next = i;
                            let mut ids = std::collections::BTreeSet::from([id]);
                            loop {
                                next = SendMessageW(
                                    list,
                                    LVM_GETNEXTITEM,
                                    next as usize,
                                    LVNI_SELECTED as isize,
                                );
                                let Some(&j) = state.indices.get(next as usize) else {
                                    break;
                                };
                                ids.insert(state.rows[j].id);
                            }
                            cmd.arg("--edit").arg(root);
                            if ids.len() == 1 {
                                cmd.arg(id.to_string());
                            } else {
                                cmd.arg("-").stdin(std::process::Stdio::piped());
                                selection = Some(ids);
                            }
                        } else {
                            let Some(src) = choose(h, None, false) else {
                                continue;
                            };
                            cmd.arg("--add").arg(root).arg(src);
                        }
                        match cmd.spawn() {
                            Ok(mut child) => {
                                state.jobs += 1;
                                SetWindowTextW(
                                    GetDlgItem(h, 21),
                                    wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                                );
                                let hwnd = h as usize;
                                std::thread::spawn(move || {
                                    if let Some(ids) = selection
                                        && let Some(mut pipe) = child.stdin.take()
                                    {
                                        use std::io::Write;
                                        let _ = pipe.write_all(
                                            serde_json::to_string(&ids).unwrap().as_bytes(),
                                        );
                                    }
                                    let _ = child.wait();
                                    PostMessageW(hwnd as _, ACTION, 31, 0);
                                });
                            }
                            Err(e) => message(&e.to_string()),
                        }
                    }
                    31 => {
                        state.jobs -= 1;
                        SetWindowTextW(
                            GetDlgItem(h, 21),
                            wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                        );
                        PostMessageW(h, ACTION, 5, 0);
                    }
                    13 => {
                        if let Err(e) = std::process::Command::new(std::env::current_exe()?)
                            .arg("--settings")
                            .spawn()
                        {
                            message(&e.to_string())
                        }
                    }
                    2..=4 | 6 | 9 => {
                        let mut remaining = Vec::new();
                        let p = if msg.wParam == 6 {
                            let Some(path) = choose(h, None, false) else {
                                continue;
                            };
                            path
                        } else {
                            let i = SendMessageW(
                                list,
                                LVM_GETNEXTITEM,
                                usize::MAX,
                                LVNI_SELECTED as isize,
                            );
                            let Some(&idx) = state.indices.get(i as usize) else {
                                set_status("Select a book first.");
                                continue;
                            };
                            if matches!(msg.wParam, 3 | 9) {
                                let mut current = i;
                                loop {
                                    current = SendMessageW(
                                        list,
                                        LVM_GETNEXTITEM,
                                        current as usize,
                                        LVNI_SELECTED as isize,
                                    );
                                    let Some(&next) = state.indices.get(current as usize) else {
                                        break;
                                    };
                                    remaining.push(state.rows[next].path.clone());
                                }
                            }
                            state.rows[idx].path.clone()
                        };
                        if msg.wParam == 2 {
                            if let Err(e) = open(&p, &mut ready) {
                                message(&e.to_string())
                            }
                            continue;
                        }
                        if msg.wParam == 9 {
                            let Some(root) = device_folder(h) else {
                                continue;
                            };
                            if loaded_root.as_ref().is_some_and(|library: &PathBuf| {
                                root.canonicalize().is_ok_and(|p| {
                                    library.canonicalize().is_ok_and(|l| p.starts_with(l))
                                })
                            }) {
                                message("Choose a folder outside the Calibre library.");
                                continue;
                            }
                            remaining.insert(0, p);
                            set_status("Syncing books and annotations…");
                            state.jobs += 1;
                            SetWindowTextW(
                                GetDlgItem(h, 21),
                                wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                            );
                            let tx = tx.clone();
                            let hwnd = h as usize;
                            std::thread::spawn(move || {
                                let (ok, report) = crate::device::run(&root, &remaining);
                                if !ok {
                                    message(&report);
                                }
                                let _ = tx.send(report);
                                PostMessageW(hwnd as _, ACTION, 30, 0);
                            });
                            continue;
                        }
                        let convert = msg.wParam != 4;
                        if let Some(dest) = choose(h, Some(&p), convert) {
                            if dest.exists() {
                                message("Choose a new filename. Existing files are kept intact.");
                                continue;
                            }
                            if crate::ext(&dest).is_empty() {
                                message("Include an output extension such as .epub or .txt.");
                                continue;
                            }
                            if !remaining.is_empty() {
                                let prompt = format!(
                                    "Convert {} books to .{} in {}?\n\nThe first book uses your chosen name. The others keep their base names. Existing files will be skipped.",
                                    remaining.len() + 1,
                                    crate::ext(&dest),
                                    dest.parent().unwrap_or(Path::new(".")).display()
                                );
                                if MessageBoxW(
                                    h,
                                    wide(&prompt).as_ptr(),
                                    w!("Batch conversion"),
                                    MB_OKCANCEL | MB_ICONINFORMATION,
                                ) != IDOK
                                {
                                    continue;
                                }
                            }
                            let settings = if convert {
                                match crate::convert::settings::Settings::load() {
                                    Ok(s) => s,
                                    Err(e) => {
                                        message(&format!("{e:#}"));
                                        continue;
                                    }
                                }
                            } else {
                                Default::default()
                            };
                            set_status("Working…");
                            state.jobs += 1;
                            SetWindowTextW(
                                GetDlgItem(h, 21),
                                wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                            );
                            let tx = tx.clone();
                            let hwnd = h as usize;
                            std::thread::spawn(move || {
                                if !remaining.is_empty() {
                                    let mut jobs = vec![(p, dest.clone())];
                                    for book in remaining {
                                        let target = dest
                                            .with_file_name(book.file_name().unwrap_or_default())
                                            .with_extension(crate::ext(&dest));
                                        jobs.push((book, target));
                                    }
                                    let mut errors = Vec::new();
                                    let saved =
                                        crate::convert::batch_with(&settings, &jobs, |path, e| {
                                            errors.push(format!("{} - {e:#}", path.display()))
                                        });
                                    let _ = tx.send(format!(
                                        "Converted {saved} of {}. {}",
                                        jobs.len(),
                                        errors.join(" | ")
                                    ));
                                    PostMessageW(hwnd as _, ACTION, 30, 0);
                                    return;
                                }
                                let result = if convert {
                                    crate::convert::configured(&p, &dest, &settings)
                                } else {
                                    copy_new(&p, &dest)
                                };
                                let _ = tx.send(match result {
                                    Ok(engine) => {
                                        format!("Saved via {engine}   {}", dest.display())
                                    }
                                    Err(e) => format!("{e:#}"),
                                });
                                PostMessageW(hwnd as _, ACTION, 30, 0);
                            });
                        }
                    }
                    30 => {
                        if let Ok(s) = rx.try_recv() {
                            state.jobs -= 1;
                            SetWindowTextW(
                                GetDlgItem(h, 21),
                                wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                            );
                            set_status(&s)
                        }
                    }
                    5 | 10 | 20 => {
                        if msg.wParam == 5 {
                            match library::root().and_then(|root| {
                                let rows = library::load_from(&root)?;
                                loaded_root = Some(root);
                                Ok(rows)
                            }) {
                                Ok(rows) => {
                                    state.rows = rows;
                                    state.selected = None;
                                    state.cover = None;
                                    state.facets = std::array::from_fn(|g| {
                                        state
                                            .rows
                                            .iter()
                                            .flat_map(|r| values(r, g))
                                            .collect::<std::collections::BTreeSet<_>>()
                                            .into_iter()
                                            .map(String::from)
                                            .collect()
                                    });
                                    browser(h, &mut state);
                                    InvalidateRect(GetDlgItem(h, 19), null(), 1);
                                }
                                Err(e) => {
                                    if test {
                                        return Err(e);
                                    }
                                    set_status(&format!("Library unavailable. Use Open file. {e}"));
                                    continue;
                                }
                            }
                        }
                        if msg.wParam == 20 {
                            let col = msg.lParam as usize;
                            state.desc = state.sort == col && !state.desc;
                            state.sort = col;
                        }
                        let mut buf = [0; 1024];
                        let len = GetWindowTextW(search, buf.as_mut_ptr(), 1024);
                        let q = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
                        let rows = &state.rows;
                        let mut indices: Vec<_> = (0..rows.len())
                            .filter(|&i| {
                                state
                                    .filter
                                    .as_ref()
                                    .is_none_or(|(g, v)| values(&rows[i], *g).any(|s| s == v))
                                    && q.split_whitespace()
                                        .all(|word| rows[i].search.contains(word))
                            })
                            .collect();
                        indices.sort_by(|&a, &b| {
                            let (a, b) = (&rows[a], &rows[b]);
                            let order = match state.sort {
                                0 => a.title.cmp(&b.title),
                                1 => a.author.cmp(&b.author),
                                2 => a.format.cmp(&b.format),
                                3 => a.size.cmp(&b.size),
                                _ => a.id.cmp(&b.id),
                            };
                            if state.desc { order.reverse() } else { order }
                        });
                        state.indices = indices;
                        SendMessageW(list, LVM_SETITEMCOUNT, 0, 0);
                        SendMessageW(list, LVM_SETITEMCOUNT, state.indices.len(), 0);
                        if !state.indices.is_empty() {
                            let item = LVITEMW {
                                stateMask: LVIS_SELECTED | LVIS_FOCUSED,
                                state: LVIS_SELECTED | LVIS_FOCUSED,
                                ..Default::default()
                            };
                            SendMessageW(list, LVM_SETITEMSTATE, 0, (&raw const item) as isize);
                            SendMessageW(list, LVM_ENSUREVISIBLE, 0, 0);
                        }
                        PostMessageW(h, ACTION, 22, 0);
                        set_status(&format!(
                            "Leaf   [{} of {} files]   {}   {}",
                            state.indices.len(),
                            state.rows.len(),
                            state.filter.as_ref().map_or("", |(_, v)| v),
                            loaded_root.as_deref().unwrap_or(Path::new("")).display()
                        ));
                        UpdateWindow(list);
                        if !test && msg.wParam == 5 && ready.is_none() {
                            ready = prepare();
                        }
                        if test {
                            println!(
                                "{} rows painted in {:.2} ms",
                                state.indices.len(),
                                start.elapsed().as_secs_f64() * 1000.
                            );
                            DestroyWindow(h);
                        }
                    }
                    _ => {}
                }
            } else if msg.message == WM_KEYDOWN && msg.hwnd == search && msg.wParam == 13 {
                if let Some(&i) = state.indices.first()
                    && let Err(e) = open(&state.rows[i].path, &mut ready)
                {
                    message(&e.to_string())
                }
            } else {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        DeleteObject(font);
    }
    Ok(())
}
unsafe fn device_folder(h: HWND) -> Option<PathBuf> {
    use windows_sys::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
    let mut display = [0u16; 260];
    let info = BROWSEINFOW {
        hwndOwner: h,
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: w!("Sync selected books and notes to a Leaf Books folder here"),
        ulFlags: BIF_RETURNONLYFSDIRS,
        ..Default::default()
    };
    let item = SHBrowseForFolderW(&info);
    if item.is_null() {
        return None;
    }
    let mut path = [0u16; 260];
    let ok = SHGetPathFromIDListW(item, path.as_mut_ptr());
    CoTaskMemFree(item.cast());
    if ok == 0 {
        message("Select a mounted folder.");
        return None;
    }
    Some(std::ffi::OsString::from_wide(&path[..path.iter().position(|&c| c == 0)?]).into())
}
fn copy_new(p: &Path, dest: &Path) -> Result<&'static str> {
    let mut input = std::fs::File::open(p)?;
    let mut output = std::fs::File::create_new(dest)?;
    std::io::copy(&mut input, &mut output)?;
    Ok("Save to disk")
}
