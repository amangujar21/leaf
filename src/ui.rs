#![allow(unsafe_op_in_unsafe_fn)]
mod chrome;
mod commands;
mod jobs;
mod library_menu;
mod window;
use crate::{
    library::{self, BookRow},
    search,
    server::ServerHandle,
};
use anyhow::{Result, ensure};
use chrome::*;
use jobs::*;
use library_menu::library_menu;
use std::{
    collections::{BTreeMap, BTreeSet},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Instant,
};
use window::*;
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{Dialogs::*, *},
            HiDpi::{GetDpiForSystem, GetDpiForWindow},
            Input::KeyboardAndMouse::*,
            Shell::*,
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
const ACT_OPEN_FILE: usize = 1;
const ACT_VIEW: usize = 2;
const ACT_CONVERT: usize = 3;
const ACT_SAVE: usize = 4;
const ACT_REFRESH: usize = 5;
const ACT_EDIT: usize = 7;
const ACT_ADD: usize = 8;
const ACT_CONNECT: usize = 9;
const ACT_SEARCH: usize = 10;
const ACT_SETTINGS: usize = 13;
const ACT_ALL: usize = 14;
const ACT_CLEAR: usize = 15;
const ACT_SEARCH_BTN: usize = 16;
const ACT_BROWSER: usize = 17;
const ACT_LIBRARY_MENU: usize = 18;
const ACT_DETAILS_CLICK: usize = 19;
const ACT_SORT: usize = 20;
const ACT_SEL_CHANGED: usize = 22;
const ACT_COVER_READY: usize = 23;
const ACT_CONTEXT_MENU: usize = 24;
const ACT_OPEN_FOLDER: usize = 25;
const ACT_JOB_MSG: usize = 30;
const ACT_JOB_REFRESH: usize = 31;
const ACT_DROPFILES: usize = 32;
const ACT_DPI: usize = 33;
const ACT_PREPARE: usize = 34;
const TIMER_PREPARE: usize = 1;

const CONVERT_FORMATS: &[&str] = &["epub", "pdf", "azw3", "mobi", "docx", "txt"];

struct State {
    rows: Vec<BookRow>,
    indices: Vec<usize>,
    sort: usize,
    desc: bool,
    jobs: usize,
    icons: Vec<Option<Picture>>,
    selected: Option<usize>,
    cover: Option<Picture>,
    facets: [Vec<(String, usize)>; 7],
    browser: Vec<(usize, Option<(String, usize)>)>,
    expanded: [bool; 7],
    server_url: Option<String>,
}

fn facet_values(row: &BookRow, group: usize) -> Vec<String> {
    match group {
        0 => row.authors_list.clone(),
        1 => {
            if row.series.is_empty() {
                vec![]
            } else {
                vec![row.series.clone()]
            }
        }
        2 => row.formats.iter().map(|f| f.format.clone()).collect(),
        3 => {
            if row.publisher.is_empty() {
                vec![]
            } else {
                vec![row.publisher.clone()]
            }
        }
        4 => {
            let s = library::format_rating(row.rating);
            if s.is_empty() {
                vec![]
            } else {
                vec![s.to_string()]
            }
        }
        5 => row.tags_list.clone(),
        _ => row
            .identifiers
            .iter()
            .map(|(k, _)| k.to_ascii_lowercase())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    }
}

fn facet_stars(value: &str) -> usize {
    value.chars().count() * 2 - usize::from(value.ends_with('\u{bd}'))
}

#[test]
fn half_star_facet() {
    for rating in 1..=10 {
        assert_eq!(facet_stars(library::format_rating(rating)), rating as usize);
    }
    assert_eq!(facet_query(4, library::format_rating(7)), "rating:=3.5");
}

fn facet_query(group: usize, value: &str) -> String {
    match group {
        0 => format!("authors:{}", search::quote_value(&format!("={value}"))),
        1 => format!("series:{}", search::quote_value(&format!("={value}"))),
        2 => format!("formats:{}", search::quote_value(&format!("={value}"))),
        3 => format!("publisher:{}", search::quote_value(&format!("={value}"))),
        4 => format!("rating:={}", facet_stars(value) as f64 / 2.0),
        5 => format!("tags:{}", search::quote_value(&format!("={value}"))),
        _ => format!("identifiers:{}", search::quote_value(&format!("={value}"))),
    }
}

pub fn pick_cover() -> Option<PathBuf> {
    unsafe { dialog(null_mut(), None, false, true) }
}
unsafe fn choose(h: HWND, save: Option<&Path>, convert: bool) -> Option<PathBuf> {
    dialog(h, save, convert, false)
}
unsafe fn choose_multiple(h: HWND) -> Vec<PathBuf> {
    let mut buf = vec![0u16; 65536];
    let mut dlg: OPENFILENAMEW = std::mem::zeroed();
    dlg.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    dlg.hwndOwner = h;
    dlg.lpstrFile = buf.as_mut_ptr();
    dlg.nMaxFile = buf.len() as u32;
    dlg.Flags = OFN_NOCHANGEDIR
        | OFN_PATHMUSTEXIST
        | OFN_FILEMUSTEXIST
        | OFN_EXPLORER
        | OFN_ALLOWMULTISELECT;
    dlg.lpstrFilter = w!(
        "Books\0*.epub;*.pdf;*.mobi;*.azw3;*.txt;*.html;*.htm;*.xhtml;*.fb2;*.docx;*.odt;*.md;*.markdown;*.azw;*.prc;*.cbz\0All files\0*.*\0"
    );
    dlg.lpstrTitle = w!("Add books — select one or more files");
    if GetOpenFileNameW(&mut dlg) == 0 {
        return vec![];
    }
    let mut parts = Vec::new();
    let mut start = 0;
    for i in 0..buf.len() {
        if buf[i] == 0 {
            if i == start {
                break;
            }
            parts.push(std::ffi::OsString::from_wide(&buf[start..i]));
            start = i + 1;
        }
    }
    match parts.as_slice() {
        [] => vec![],
        [single] => vec![PathBuf::from(single)],
        [dir, rest @ ..] => {
            let base = PathBuf::from(dir);
            rest.iter().map(|name| base.join(name)).collect()
        }
    }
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

struct Pipe {
    pid: u32,
    input: std::process::ChildStdin,
}
fn prepare() -> Option<Pipe> {
    if std::env::var_os("LEAF_NO_PRELOAD").is_some() {
        return None;
    }
    let mut child = std::process::Command::new(std::env::current_exe().ok()?)
        .arg("--ready")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let pipe = Pipe {
        pid: child.id(),
        input: child.stdin.take()?,
    };
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Some(pipe)
}
fn open(h: HWND, p: &Path, ready: &mut Option<Pipe>) -> Result<()> {
    use std::io::Write;
    if !matches!(crate::ext(p).as_str(), "pdf" | "cbz")
        && let Some(mut pipe) = ready.take()
    {
        // The waiting process predates the user's Open action. Grant it
        // foreground permission before waking it, not when preloading it.
        unsafe { AllowSetForegroundWindow(pipe.pid) };
        let sent = writeln!(pipe.input, "{}", serde_json::to_string(p)?).is_ok();
        // Defer spawning the replacement --ready process so it cannot contend
        // with the reader's foreground activation.
        unsafe { SetTimer(h, TIMER_PREPARE, 1500, None) };
        if sent {
            return Ok(());
        }
    }
    let child = std::process::Command::new(std::env::current_exe()?)
        .arg("open")
        .arg(p)
        .spawn()?;
    unsafe { AllowSetForegroundWindow(child.id()) };
    Ok(())
}

unsafe fn open_shell(target: &str) {
    ShellExecuteW(
        null_mut(),
        w!("open"),
        wide(target).as_ptr(),
        null(),
        null(),
        SW_SHOWNORMAL,
    );
}

unsafe fn get_search_text(search_hwnd: HWND) -> String {
    let mut buf = [0u16; 2048];
    let len = GetWindowTextW(search_hwnd, buf.as_mut_ptr(), buf.len() as i32);
    String::from_utf16_lossy(&buf[..len as usize])
}

unsafe fn selected_rows(list: HWND, state: &State) -> Vec<usize> {
    let mut out = Vec::new();
    let mut next = -1isize;
    loop {
        next = SendMessageW(list, LVM_GETNEXTITEM, next as usize, LVNI_SELECTED as isize);
        let Some(&idx) = state.indices.get(next as usize) else {
            break;
        };
        out.push(idx);
    }
    out
}

unsafe fn button_menu_pos(h: HWND, id: i32) -> (i32, i32) {
    let mut r = RECT::default();
    if GetWindowRect(GetDlgItem(h, id), &mut r) != 0 {
        (r.left, r.bottom)
    } else {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt);
        (pt.x, pt.y)
    }
}

unsafe fn append_item(menu: HMENU, id: usize, label: &str, flags: u32) {
    AppendMenuW(menu, flags, id, wide(label).as_ptr());
}

pub fn run(start: Instant, test: bool) -> Result<()> {
    unsafe {
        InitCommonControls();
        if dark() {
            enable_dark_controls();
        }
        set_dpi(GetDpiForSystem());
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
            px(1360).min(GetSystemMetrics(SM_CXSCREEN)),
            px(730).min(GetSystemMetrics(SM_CYSCREEN) - px(48)),
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        ensure!(!h.is_null(), "Cannot create library");
        DragAcceptFiles(h, 1);

        // The window may have opened on a display with a different scale.
        delete_fonts(set_dpi(GetDpiForWindow(h)));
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
            let face = if matches!(id, 12 | 21) { SMALL } else { UI };
            SendMessageW(c, WM_SETFONT, font(face) as usize, 1);
            if !matches!(id, 10 | 11 | 12 | 19 | 21) {
                SetWindowSubclass(c, Some(hover_proc), id, 0);
            }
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
        if dark() {
            SetWindowTheme(GetDlgItem(h, 17), w!("DarkMode_Explorer"), null());
        }
        // SS_OWNERDRAW (13) | SS_NOTIFY (0x100) so clicking details opens book folder
        child(19, w!("STATIC"), "", 13 | 0x100, 0, 0);
        child(21, w!("STATIC"), "Jobs: 0", 2, 0, 0); // SS_RIGHT
        let search = child(10, w!("EDIT"), "", ES_AUTOHSCROLL as u32, 0, 0);
        SendMessageW(
            search,
            EM_SETCUEBANNER,
            1,
            w!("Search (e.g. author:tolkien tag:fantasy rating:>=4 format:epub -series:false)")
                as isize,
        );
        let list = child(
            11,
            WC_LISTVIEWW,
            "",
            LVS_REPORT | LVS_OWNERDATA | LVS_SHOWSELALWAYS,
            0,
            0,
        );
        if dark() {
            SetWindowTheme(list, w!("DarkMode_Explorer"), null());
            SetWindowTheme(
                SendMessageW(list, LVM_GETHEADER, 0, 0) as _,
                w!("DarkMode_ItemsView"),
                null(),
            );
        }
        SetWindowSubclass(list, Some(list_proc), 1, 0);
        let header = SendMessageW(list, LVM_GETHEADER, 0, 0) as HWND;
        SetWindowSubclass(header, Some(header_proc), 1, 0);
        size_lists(h, None);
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
        for (i, (label, width)) in COLUMNS.iter().enumerate() {
            let mut label = wide(label);
            let col = LVCOLUMNW {
                mask: LVCF_WIDTH | LVCF_TEXT,
                cx: px(*width),
                pszText: label.as_mut_ptr(),
                ..Default::default()
            };
            SendMessageW(list, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
        }
        let mut state = Box::new(State {
            rows: vec![],
            indices: vec![],
            sort: 2, // Date descending by default (like Calibre!)
            desc: true,
            jobs: 0,
            icons: load_icons(),
            selected: None,
            cover: None,
            facets: Default::default(),
            expanded: [false; 7],
            browser: vec![],
            server_url: None,
        });
        update_column_headers(list, state.sort, state.desc);
        SetWindowLongPtrW(h, GWLP_USERDATA, (&raw mut *state) as isize);
        let set_status = |s: &str| {
            SetWindowTextW(status, wide(s).as_ptr());
        };
        set_status("Loading library…");
        let mut rect = RECT::default();
        GetClientRect(h, &mut rect);
        SendMessageW(h, WM_SIZE, 0, (rect.right | (rect.bottom << 16)) as isize);
        ShowWindow(h, if test { SW_SHOW } else { SW_SHOWMAXIMIZED });
        UpdateWindow(h);
        SetFocus(search);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        PostMessageW(h, ACTION, ACT_REFRESH, 0);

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
                    .and_then(|bytes| Picture::new(&bytes, px(240) as u32, px(320) as u32));
                if covers.send((path, pic)).is_err() {
                    break;
                }
                PostMessageW(hwnd as _, ACTION, ACT_COVER_READY, 0);
            }
        });
        let mut loaded_root: Option<PathBuf> = None;
        let mut server: Option<ServerHandle> = None;
        let mut ready = None;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == ACTION && msg.hwnd == h {
                match msg.wParam {
                    ACT_ALL | ACT_CLEAR => {
                        if msg.wParam == ACT_ALL {
                            state.expanded = [false; 7];
                            browser(h, &mut state);
                        }
                        SetWindowTextW(search, w!(""));
                        PostMessageW(h, ACTION, ACT_SEARCH, 0);
                        SetFocus(search);
                    }
                    ACT_SEARCH_BTN => {
                        SetFocus(search);
                        PostMessageW(h, ACTION, ACT_SEARCH, 0);
                    }
                    ACT_BROWSER => {
                        let n = SendMessageW(GetDlgItem(h, 17), LB_GETCURSEL, 0, 0) as usize;
                        if let Some((g, v)) = state.browser.get(n).cloned() {
                            if let Some((value, _)) = v {
                                let mut term = facet_query(g, &value);
                                let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
                                let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
                                if shift {
                                    term = format!("NOT {term}");
                                }
                                let current = get_search_text(search);
                                let next = if ctrl && !current.trim().is_empty() {
                                    search::and_filter(&current, &term)
                                } else if current.trim().eq_ignore_ascii_case(&term) {
                                    String::new()
                                } else {
                                    term
                                };
                                SetWindowTextW(search, wide(&next).as_ptr());
                                PostMessageW(h, ACTION, ACT_SEARCH, 0);
                            } else {
                                state.expanded[g] = !state.expanded[g];
                                browser(h, &mut state);
                            }
                        }
                    }
                    ACT_SEL_CHANGED => {
                        let n =
                            SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as isize);
                        let idx = state.indices.get(n as usize).copied();
                        if idx != state.selected {
                            state.selected = idx;
                            state.cover = None;
                            if let Some(i) = idx {
                                let _ = requests.send(state.rows[i].cover_path());
                            }
                            InvalidateRect(GetDlgItem(h, 19), null(), 1);
                        }
                    }
                    ACT_DPI => {
                        state.icons = load_icons();
                        if let Some(i) = state.selected {
                            let _ = requests.send(state.rows[i].cover_path());
                        }
                        RedrawWindow(h, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
                    }
                    ACT_PREPARE => {
                        if !test && ready.is_none() {
                            ready = prepare();
                        }
                    }
                    ACT_COVER_READY => {
                        if let Ok((path, pic)) = images.try_recv()
                            && state
                                .selected
                                .is_some_and(|i| state.rows[i].cover_path() == path)
                        {
                            state.cover = pic;
                            InvalidateRect(GetDlgItem(h, 19), null(), 1);
                        }
                    }
                    ACT_DETAILS_CLICK | ACT_OPEN_FOLDER => {
                        if let Some(i) = state.selected {
                            let dir = &state.rows[i].dir;
                            if dir.is_dir() {
                                open_shell(&dir.to_string_lossy());
                            } else {
                                set_status("Book folder does not exist on disk.");
                            }
                        }
                    }
                    ACT_OPEN_FILE => {
                        if let Some(p) = choose(h, None, false)
                            && let Err(e) = open(h, &p, &mut ready)
                        {
                            message(&e.to_string())
                        }
                    }
                    ACT_DROPFILES => {
                        let hdrop = msg.lParam as HDROP;
                        let count = DragQueryFileW(hdrop, u32::MAX, null_mut(), 0);
                        let mut files = Vec::new();
                        let mut buf = [0u16; 1024];
                        for i in 0..count {
                            let len = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
                            if len > 0 {
                                let p = PathBuf::from(std::ffi::OsString::from_wide(
                                    &buf[..len as usize],
                                ));
                                if p.is_file() {
                                    files.push(p);
                                }
                            }
                        }
                        DragFinish(hdrop);
                        if let Some(root) = loaded_root.clone() {
                            start_import_files(h, root, files, &mut state, &tx, &set_status);
                        } else {
                            set_status("Load a library before dropping files.");
                        }
                    }
                    ACT_ADD => {
                        let Some(root) = loaded_root.clone() else {
                            set_status("Refresh or switch to a library first.");
                            continue;
                        };
                        let files = choose_multiple(h);
                        if files.len() == 1 {
                            if let Err(e) = launch_editor(
                                h,
                                &root,
                                BTreeSet::new(),
                                files.into_iter().next(),
                                &mut state,
                            ) {
                                message(&e.to_string());
                            }
                        } else if files.len() > 1 {
                            start_import_files(h, root, files, &mut state, &tx, &set_status);
                        }
                    }
                    ACT_EDIT => {
                        let Some(root) = loaded_root.clone() else {
                            set_status("Refresh the library first.");
                            continue;
                        };
                        let sel = selected_rows(list, &state);
                        if sel.is_empty() {
                            set_status("Select a book first.");
                            continue;
                        }
                        let ids: BTreeSet<i64> =
                            sel.into_iter().map(|i| state.rows[i].id).collect();
                        if let Err(e) = launch_editor(h, &root, ids, None, &mut state) {
                            message(&e.to_string());
                        }
                    }
                    ACT_SETTINGS => {
                        if let Err(e) = std::process::Command::new(std::env::current_exe()?)
                            .arg("--settings")
                            .spawn()
                        {
                            message(&e.to_string())
                        }
                    }
                    ACT_LIBRARY_MENU => library_menu(
                        h,
                        &mut state,
                        &mut server,
                        loaded_root.as_deref(),
                        &set_status,
                    ),
                    ACT_CONNECT | ACT_CONVERT | ACT_CONTEXT_MENU => {
                        let commands = commands::Commands {
                            h,
                            list,
                            state: &mut state,
                            loaded_root: loaded_root.as_deref(),
                            tx: &tx,
                            set_status: &set_status,
                        };
                        match msg.wParam {
                            ACT_CONNECT => commands.connect(&mut server),
                            ACT_CONVERT => commands.convert(),
                            _ => commands.context(search, &mut ready),
                        }
                    }
                    ACT_VIEW | ACT_SAVE => {
                        let sel = selected_rows(list, &state);
                        let Some(&idx) = sel.first() else {
                            set_status("Select a book first.");
                            continue;
                        };
                        let Some(p) = state.rows[idx].primary_path().map(Path::to_path_buf) else {
                            set_status("This book has no formats attached.");
                            continue;
                        };
                        if msg.wParam == ACT_VIEW {
                            if let Err(e) = open(h, &p, &mut ready) {
                                message(&e.to_string())
                            }
                        } else {
                            run_external_export(h, vec![p], false, &mut state, &tx, &set_status);
                        }
                    }
                    ACT_JOB_REFRESH => {
                        state.jobs = state.jobs.saturating_sub(1);
                        SetWindowTextW(
                            GetDlgItem(h, 21),
                            wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                        );
                        PostMessageW(h, ACTION, ACT_REFRESH, 0);
                    }
                    ACT_JOB_MSG => {
                        if let Ok(s) = rx.try_recv() {
                            state.jobs = state.jobs.saturating_sub(1);
                            SetWindowTextW(
                                GetDlgItem(h, 21),
                                wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                            );
                            set_status(&s)
                        }
                    }
                    ACT_REFRESH | ACT_SEARCH | ACT_SORT => {
                        if msg.wParam == ACT_REFRESH {
                            match library::root().and_then(|root| {
                                let rows = library::load_books_from(&root)?;
                                loaded_root = Some(root);
                                Ok(rows)
                            }) {
                                Ok(rows) => {
                                    state.rows = rows;
                                    state.selected = None;
                                    state.cover = None;
                                    state.facets = std::array::from_fn(|g| {
                                        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
                                        for r in &state.rows {
                                            for v in facet_values(r, g) {
                                                *counts.entry(v).or_insert(0) += 1;
                                            }
                                        }
                                        let mut vec: Vec<_> = counts.into_iter().collect();
                                        if g == 4 {
                                            vec.sort_by(|a, b| {
                                                facet_stars(&b.0).cmp(&facet_stars(&a.0))
                                            });
                                        }
                                        vec
                                    });
                                    browser(h, &mut state);
                                    InvalidateRect(GetDlgItem(h, 19), null(), 1);
                                    if let Some(root) = &loaded_root {
                                        let name = root
                                            .file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| root.display().to_string());
                                        SetWindowTextW(
                                            h,
                                            wide(&format!(
                                                "Leaf  —  {name}  [{} books]",
                                                state.rows.len()
                                            ))
                                            .as_ptr(),
                                        );
                                    }
                                }
                                Err(e) => {
                                    if test {
                                        return Err(e);
                                    }
                                    set_status(&format!(
                                        "Library unavailable. Use Library → Switch/create or Open file. {e}"
                                    ));
                                    continue;
                                }
                            }
                        }
                        if msg.wParam == ACT_SORT {
                            let col = msg.lParam as usize;
                            state.desc = state.sort == col && !state.desc;
                            state.sort = col;
                            update_column_headers(list, state.sort, state.desc);
                        }
                        let q = get_search_text(search);
                        let expr = search::parse(&q);
                        let rows = &state.rows;
                        let mut indices: Vec<_> = (0..rows.len())
                            .filter(|&i| expr.matches(&rows[i]))
                            .collect();
                        indices.sort_by(|&a, &b| {
                            let (a, b) = (&rows[a], &rows[b]);
                            let order = match state.sort {
                                0 => a
                                    .title_sort
                                    .to_lowercase()
                                    .cmp(&b.title_sort.to_lowercase()),
                                1 => a
                                    .author_sort
                                    .to_lowercase()
                                    .cmp(&b.author_sort.to_lowercase()),
                                2 => a.timestamp.cmp(&b.timestamp).then_with(|| a.id.cmp(&b.id)),
                                3 => a.size.cmp(&b.size),
                                4 => a.rating.cmp(&b.rating),
                                5 => a.tags.to_lowercase().cmp(&b.tags.to_lowercase()),
                                6 => a
                                    .series
                                    .to_lowercase()
                                    .cmp(&b.series.to_lowercase())
                                    .then_with(|| {
                                        a.series_index
                                            .partial_cmp(&b.series_index)
                                            .unwrap_or(std::cmp::Ordering::Equal)
                                    }),
                                7 => a.publisher.to_lowercase().cmp(&b.publisher.to_lowercase()),
                                8 => a.pubdate.cmp(&b.pubdate),
                                _ => a.formats_display.cmp(&b.formats_display),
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
                        PostMessageW(h, ACTION, ACT_SEL_CHANGED, 0);
                        let srv_tag = state
                            .server_url
                            .as_deref()
                            .map(|u| format!("   Server: {u}"))
                            .unwrap_or_default();
                        set_status(&format!(
                            "{} of {} books  ·  {}{srv_tag}",
                            state.indices.len(),
                            state.rows.len(),
                            loaded_root.as_deref().unwrap_or(Path::new("")).display()
                        ));
                        UpdateWindow(list);
                        if !test && msg.wParam == ACT_REFRESH && ready.is_none() {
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
            } else if msg.message == WM_KEYDOWN {
                let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
                let in_search = GetFocus() == search;
                let vk = msg.wParam as u16;
                if ctrl && vk == b'F' as u16 {
                    SetFocus(search);
                    SendMessageW(search, EM_SETSEL, 0, -1);
                    continue;
                } else if vk == VK_F5 {
                    PostMessageW(h, ACTION, ACT_REFRESH, 0);
                    continue;
                } else if vk == VK_ESCAPE {
                    SetWindowTextW(search, w!(""));
                    PostMessageW(h, ACTION, ACT_SEARCH, 0);
                    SetFocus(list);
                    continue;
                } else if in_search && vk == VK_RETURN {
                    if let Some(&i) = state.indices.first()
                        && let Some(p) = state.rows[i].primary_path()
                        && let Err(e) = open(h, p, &mut ready)
                    {
                        message(&e.to_string())
                    }
                    continue;
                } else if !in_search {
                    if ctrl && vk == b'A' as u16 {
                        let item = LVITEMW {
                            stateMask: LVIS_SELECTED,
                            state: LVIS_SELECTED,
                            ..Default::default()
                        };
                        SendMessageW(
                            list,
                            LVM_SETITEMSTATE,
                            usize::MAX,
                            (&raw const item) as isize,
                        );
                        continue;
                    }
                    match vk {
                        x if x == b'V' as u16 => {
                            PostMessageW(h, ACTION, ACT_VIEW, 0);
                            continue;
                        }
                        x if x == b'E' as u16 => {
                            PostMessageW(h, ACTION, ACT_EDIT, 0);
                            continue;
                        }
                        x if x == b'O' as u16 => {
                            PostMessageW(h, ACTION, ACT_OPEN_FOLDER, 0);
                            continue;
                        }
                        x if x == b'A' as u16 => {
                            PostMessageW(h, ACTION, ACT_ADD, 0);
                            continue;
                        }
                        x if x == b'S' as u16 => {
                            PostMessageW(h, ACTION, ACT_SAVE, 0);
                            continue;
                        }
                        x if x == b'C' as u16 => {
                            PostMessageW(h, ACTION, ACT_CONVERT, 0);
                            continue;
                        }
                        x if x == VK_DELETE => {
                            PostMessageW(h, ACTION, ACT_EDIT, 0);
                            continue;
                        }
                        x if x == VK_OEM_2 => {
                            SetFocus(search);
                            SendMessageW(search, EM_SETSEL, 0, -1);
                            continue;
                        }
                        _ => {}
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            } else {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if let Some(srv) = server.take() {
            srv.stop();
        }
    }
    Ok(())
}

unsafe fn pick_folder(h: HWND, title: &str) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    let mut display = [0u16; 260];
    let wtitle = wide(title);
    let info = BROWSEINFOW {
        hwndOwner: h,
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: wtitle.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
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
        message("Select a filesystem folder.");
        return None;
    }
    Some(std::ffi::OsString::from_wide(&path[..path.iter().position(|&c| c == 0)?]).into())
}
