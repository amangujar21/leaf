#![allow(unsafe_op_in_unsafe_fn)]
mod chrome;
use crate::{
    library::{self, BookRow},
    search,
    server::ServerHandle,
};
use anyhow::{Result, ensure};
use chrome::*;
use std::{
    collections::{BTreeMap, BTreeSet},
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

fn facet_query(group: usize, value: &str) -> String {
    match group {
        0 => format!("authors:{}", search::quote_value(&format!("={value}"))),
        1 => format!("series:{}", search::quote_value(&format!("={value}"))),
        2 => format!("formats:{}", search::quote_value(&format!("={value}"))),
        3 => format!("publisher:{}", search::quote_value(&format!("={value}"))),
        4 => {
            let stars = value.chars().count();
            format!("rating:={stars}")
        }
        5 => format!("tags:{}", search::quote_value(&format!("={value}"))),
        _ => format!("identifiers:{}", search::quote_value(&format!("={value}"))),
    }
}

unsafe fn browser(h: HWND, state: &mut State) {
    let list = GetDlgItem(h, 17);
    SendMessageW(list, WM_SETREDRAW, 0, 0);
    SendMessageW(list, LB_RESETCONTENT, 0, 0);
    state.browser.clear();
    for g in 0..GROUPS.len() {
        state.browser.push((g, None));
        if state.expanded[g] {
            state
                .browser
                .extend(state.facets[g].iter().cloned().map(|v| (g, Some(v))));
        }
    }
    for _ in &state.browser {
        SendMessageW(list, LB_ADDSTRING, 0, 0);
    }
    SendMessageW(list, WM_SETREDRAW, 1, 0);
    InvalidateRect(list, null(), 1);
}

unsafe fn update_column_headers(list: HWND, sort: usize, desc: bool) {
    for (i, (label, _)) in COLUMNS.iter().enumerate() {
        let text = if i == sort {
            format!("{label} {}", if desc { "▼" } else { "▲" })
        } else {
            (*label).to_string()
        };
        let mut wtext = wide(&text);
        let col = LVCOLUMNW {
            mask: LVCF_TEXT,
            pszText: wtext.as_mut_ptr(),
            ..Default::default()
        };
        SendMessageW(list, LVM_SETCOLUMNW, i, (&raw const col) as isize);
    }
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
        WM_DROPFILES => {
            PostMessageW(h, ACTION, ACT_DROPFILES, w as isize);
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
                        PostMessageW(h, ACTION, ACT_SEL_CHANGED, 0);
                    }
                    NM_RCLICK => {
                        PostMessageW(h, ACTION, ACT_CONTEXT_MENU, 0);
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
                        PostMessageW(h, ACTION, ACT_VIEW, 0);
                    }
                    LVN_COLUMNCLICK => {
                        PostMessageW(
                            h,
                            ACTION,
                            ACT_SORT,
                            (*(l as *const NMLISTVIEW)).iSubItem as isize,
                        );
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
                            let owned;
                            let s: &str = match item.iSubItem {
                                0 => &r.title,
                                1 => &r.author,
                                2 => &r.timestamp,
                                3 => {
                                    if r.size > 0 {
                                        owned = format!("{:.2}", r.size as f64 / 1_048_576.0);
                                        &owned
                                    } else {
                                        ""
                                    }
                                }
                                4 => library::format_rating(r.rating),
                                5 => &r.tags,
                                6 => &r.series_display,
                                7 => &r.publisher,
                                8 => &r.pubdate,
                                _ => &r.formats_display,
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
unsafe fn choose_multiple(h: HWND) -> Vec<PathBuf> {
    let mut buf = vec![0u16; 65536];
    let mut dlg: OPENFILENAMEW = std::mem::zeroed();
    dlg.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    dlg.hwndOwner = h;
    dlg.lpstrFile = buf.as_mut_ptr();
    dlg.nMaxFile = buf.len() as u32;
    dlg.Flags =
        OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_EXPLORER | OFN_ALLOWMULTISELECT;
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

unsafe fn launch_editor(
    h: HWND,
    root: &Path,
    ids: BTreeSet<i64>,
    add_src: Option<PathBuf>,
    state: &mut State,
) -> Result<()> {
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    let mut selection = None;
    if let Some(src) = add_src {
        cmd.arg("--add").arg(root).arg(src);
    } else {
        cmd.arg("--edit").arg(root);
        if ids.len() == 1 {
            cmd.arg(ids.iter().next().unwrap().to_string());
        } else {
            cmd.arg("-").stdin(std::process::Stdio::piped());
            selection = Some(ids);
        }
    }
    let mut child = cmd.spawn()?;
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
            let _ = pipe.write_all(serde_json::to_string(&ids).unwrap().as_bytes());
        }
        let _ = child.wait();
        PostMessageW(hwnd as _, ACTION, ACT_JOB_REFRESH, 0);
    });
    Ok(())
}

unsafe fn start_import_files(
    h: HWND,
    root: PathBuf,
    files: Vec<PathBuf>,
    state: &mut State,
    tx: &std::sync::mpsc::Sender<String>,
    set_status: &dyn Fn(&str),
) {
    if files.is_empty() {
        return;
    }
    set_status(&format!("Adding {} book(s)…", files.len()));
    state.jobs += 1;
    SetWindowTextW(
        GetDlgItem(h, 21),
        wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
    );
    let tx = tx.clone();
    let hwnd = h as usize;
    std::thread::spawn(move || {
        let mut added = 0usize;
        let mut errors = Vec::new();
        for f in &files {
            match crate::editor::import_file(&root, f) {
                Ok(_) => added += 1,
                Err(e) => errors.push(format!(
                    "{}: {e:#}",
                    f.file_name().unwrap_or_default().to_string_lossy()
                )),
            }
        }
        let msg = if errors.is_empty() {
            format!("Added {added} book(s) to library.")
        } else {
            format!(
                "Added {added} of {} book(s). Errors: {}",
                files.len(),
                errors.join(" | ")
            )
        };
        let _ = tx.send(msg);
        PostMessageW(hwnd as _, ACTION, ACT_JOB_MSG, 0);
        PostMessageW(hwnd as _, ACTION, ACT_REFRESH, 0);
    });
}

unsafe fn start_convert_into_library(
    h: HWND,
    root: PathBuf,
    books: Vec<(i64, PathBuf, String)>,
    fmt: &str,
    state: &mut State,
    tx: &std::sync::mpsc::Sender<String>,
    set_status: &dyn Fn(&str),
) {
    if books.is_empty() {
        set_status("Select a book with a source format first.");
        return;
    }
    let settings = match crate::convert::settings::Settings::load() {
        Ok(s) => s,
        Err(e) => {
            message(&format!("{e:#}"));
            return;
        }
    };
    let fmt = fmt.to_string();
    set_status(&format!(
        "Converting {} book(s) to {} into library…",
        books.len(),
        fmt.to_ascii_uppercase()
    ));
    state.jobs += 1;
    SetWindowTextW(
        GetDlgItem(h, 21),
        wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
    );
    let tx = tx.clone();
    let hwnd = h as usize;
    std::thread::spawn(move || {
        let mut ok_count = 0usize;
        let mut errors = Vec::new();
        for (id, src, title) in &books {
            let res = (|| -> Result<()> {
                let tmp = tempfile::tempdir()?;
                let out = tmp.path().join(format!("converted.{fmt}"));
                crate::convert::configured(src, &out, &settings)?;
                crate::editor::attach_format(&root, *id, &out)?;
                Ok(())
            })();
            match res {
                Ok(()) => ok_count += 1,
                Err(e) => errors.push(format!("{title}: {e:#}")),
            }
        }
        let report = if errors.is_empty() {
            format!(
                "Converted and attached {} to {ok_count} book(s).",
                fmt.to_ascii_uppercase()
            )
        } else {
            format!(
                "Converted {ok_count} of {}. {}",
                books.len(),
                errors.join(" | ")
            )
        };
        let _ = tx.send(report);
        PostMessageW(hwnd as _, ACTION, ACT_JOB_MSG, 0);
        PostMessageW(hwnd as _, ACTION, ACT_REFRESH, 0);
    });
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
        DragAcceptFiles(h, 1);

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
        // SS_OWNERDRAW (13) | SS_NOTIFY (0x100) so clicking details opens book folder
        child(19, w!("STATIC"), "", 13 | 0x100, 0, 0);
        child(21, w!("STATIC"), "Jobs: 0", 0, 0, 0);
        let search = child(10, w!("EDIT"), "", WS_BORDER | ES_AUTOHSCROLL as u32, 0, 0);
        SendMessageW(
            search,
            EM_SETCUEBANNER,
            1,
            w!(" Search (e.g. author:tolkien tag:fantasy rating:>=4 format:epub -series:false)")
                as isize,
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
            SetWindowSubclass(list, Some(list_proc), 1, 0);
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
        for (i, (label, width)) in COLUMNS.iter().enumerate() {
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
            sort: 2, // Date descending by default (like Calibre!)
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
        ShowWindow(h, if test { SW_SHOW } else { SW_SHOWMAXIMIZED });
        let mut rect = RECT::default();
        GetClientRect(h, &mut rect);
        SendMessageW(h, WM_SIZE, 0, (rect.right | (rect.bottom << 16)) as isize);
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
                    .and_then(|bytes| Picture::new(&bytes, 230, 300, bg()));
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
                                    format!("{} AND {term}", current.trim())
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
                            && let Err(e) = open(&p, &mut ready)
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
                            if let Err(e) =
                                launch_editor(h, &root, BTreeSet::new(), files.into_iter().next(), &mut state)
                            {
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
                        let ids: BTreeSet<i64> = sel.into_iter().map(|i| state.rows[i].id).collect();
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
                    ACT_LIBRARY_MENU => {
                        let menu = CreatePopupMenu();
                        let known = library::known_libraries();
                        let current_lc = loaded_root
                            .as_ref()
                            .map(|p| p.to_string_lossy().to_ascii_lowercase());
                        for (idx, lib) in known.iter().enumerate() {
                            let is_cur = current_lc
                                .as_deref()
                                .is_some_and(|c| c == lib.to_string_lossy().to_ascii_lowercase());
                            let name = lib
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| lib.display().to_string());
                            let label = format!("{name}   ({})", lib.display());
                            append_item(
                                menu,
                                100 + idx,
                                &label,
                                MF_STRING | if is_cur { MF_CHECKED } else { 0 },
                            );
                        }
                        if !known.is_empty() {
                            AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        }
                        append_item(menu, 1, "Switch to existing library folder…", MF_STRING);
                        append_item(menu, 2, "Create empty library at new folder…", MF_STRING);
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        append_item(menu, 3, "Add empty book (metadata only)", MF_STRING);
                        append_item(menu, 4, "Library maintenance: Check library", MF_STRING);
                        append_item(menu, 5, "Refresh library\tF5", MF_STRING);

                        let (x, y) = button_menu_pos(h, 18);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            x,
                            y,
                            0,
                            h,
                            null(),
                        ) as usize;
                        DestroyMenu(menu);

                        if cmd >= 100 && let Some(target) = known.get(cmd - 100) {
                            if let Err(e) = library::set_active_library(target) {
                                message(&format!("{e:#}"));
                            } else {
                                if let Some(srv) = server.take() {
                                    srv.stop();
                                    state.server_url = None;
                                    InvalidateRect(GetDlgItem(h, 9), null(), 1);
                                }
                                PostMessageW(h, ACTION, ACT_REFRESH, 0);
                            }
                        } else if cmd == 1 {
                            if let Some(dir) = pick_folder(h, "Choose an existing Calibre library folder (containing metadata.db)") {
                                if let Err(e) = library::set_active_library(&dir) {
                                    message(&format!("{e:#}"));
                                } else {
                                    if let Some(srv) = server.take() {
                                        srv.stop();
                                        state.server_url = None;
                                        InvalidateRect(GetDlgItem(h, 9), null(), 1);
                                    }
                                    PostMessageW(h, ACTION, ACT_REFRESH, 0);
                                }
                            }
                        } else if cmd == 2 {
                            if let Some(dir) = pick_folder(h, "Choose an empty folder for the new library") {
                                match library::create_empty_library(&dir)
                                    .and_then(|_| library::set_active_library(&dir))
                                {
                                    Ok(()) => {
                                        if let Some(srv) = server.take() {
                                            srv.stop();
                                            state.server_url = None;
                                            InvalidateRect(GetDlgItem(h, 9), null(), 1);
                                        }
                                        PostMessageW(h, ACTION, ACT_REFRESH, 0);
                                    }
                                    Err(e) => message(&format!("{e:#}")),
                                }
                            }
                        } else if cmd == 3 {
                            if let Some(root) = loaded_root.clone() {
                                match crate::editor::add_empty_book(&root, "New Book", "Unknown") {
                                    Ok(id) => {
                                        PostMessageW(h, ACTION, ACT_REFRESH, 0);
                                        let _ = launch_editor(
                                            h,
                                            &root,
                                            BTreeSet::from([id]),
                                            None,
                                            &mut state,
                                        );
                                    }
                                    Err(e) => message(&format!("{e:#}")),
                                }
                            }
                        } else if cmd == 4 {
                            if let Some(root) = loaded_root.clone() {
                                set_status("Checking library integrity…");
                                match library::check_library(&root) {
                                    Ok(report) => {
                                        set_status("Library check complete.");
                                        message(&report.summary());
                                    }
                                    Err(e) => message(&format!("{e:#}")),
                                }
                            }
                        } else if cmd == 5 {
                            PostMessageW(h, ACTION, ACT_REFRESH, 0);
                        }
                    }
                    ACT_CONNECT => {
                        let menu = CreatePopupMenu();
                        if let Some(url) = &state.server_url {
                            append_item(
                                menu,
                                1,
                                &format!("Stop Content server ({url})"),
                                MF_STRING | MF_CHECKED,
                            );
                            append_item(menu, 2, "Open Content server in browser", MF_STRING);
                            append_item(menu, 3, "Open OPDS catalog in browser", MF_STRING);
                        } else {
                            append_item(
                                menu,
                                1,
                                "Start Content server (http://127.0.0.1:8080)",
                                MF_STRING,
                            );
                        }
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        append_item(menu, 4, "Sync selected books to device/folder…", MF_STRING);

                        let (x, y) = button_menu_pos(h, 9);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            x,
                            y,
                            0,
                            h,
                            null(),
                        ) as usize;
                        DestroyMenu(menu);

                        match cmd {
                            1 => {
                                if let Some(srv) = server.take() {
                                    srv.stop();
                                    state.server_url = None;
                                    InvalidateRect(GetDlgItem(h, 9), null(), 1);
                                    set_status("Content server stopped.");
                                } else if let Some(root) = loaded_root.clone() {
                                    match crate::server::start(root, "127.0.0.1", 8080) {
                                        Ok(srv) => {
                                            let url = srv.url();
                                            set_status(&format!(
                                                "Content server running at {url}   (OPDS: {url}/opds)"
                                            ));
                                            state.server_url = Some(url);
                                            server = Some(srv);
                                            InvalidateRect(GetDlgItem(h, 9), null(), 1);
                                        }
                                        Err(e) => message(&format!("{e:#}")),
                                    }
                                }
                            }
                            2 => {
                                if let Some(url) = &state.server_url {
                                    open_shell(url);
                                }
                            }
                            3 => {
                                if let Some(url) = &state.server_url {
                                    open_shell(&format!("{url}/opds"));
                                }
                            }
                            4 => {
                                let sel = selected_rows(list, &state);
                                let paths: Vec<PathBuf> = sel
                                    .into_iter()
                                    .filter_map(|i| state.rows[i].primary_path().map(Path::to_path_buf))
                                    .collect();
                                if paths.is_empty() {
                                    set_status("Select one or more books with formats first.");
                                    continue;
                                }
                                let Some(root) = pick_folder(
                                    h,
                                    "Sync selected books and notes to a Leaf Books folder here",
                                ) else {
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
                                set_status("Syncing books and annotations…");
                                state.jobs += 1;
                                SetWindowTextW(
                                    GetDlgItem(h, 21),
                                    wide(&format!("Jobs: {}", state.jobs)).as_ptr(),
                                );
                                let tx = tx.clone();
                                let hwnd = h as usize;
                                std::thread::spawn(move || {
                                    let (ok, report) = crate::device::run(&root, &paths);
                                    if !ok {
                                        message(&report);
                                    }
                                    let _ = tx.send(report);
                                    PostMessageW(hwnd as _, ACTION, ACT_JOB_MSG, 0);
                                });
                            }
                            _ => {}
                        }
                    }
                    ACT_CONVERT => {
                        let menu = CreatePopupMenu();
                        for (idx, fmt) in CONVERT_FORMATS.iter().enumerate() {
                            append_item(
                                menu,
                                200 + idx,
                                &format!("Convert selected into library ({})", fmt.to_ascii_uppercase()),
                                MF_STRING,
                            );
                        }
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        append_item(menu, 1, "Convert selected to external file…", MF_STRING);
                        append_item(menu, 2, "Convert external file…", MF_STRING);

                        let (x, y) = button_menu_pos(h, 3);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            x,
                            y,
                            0,
                            h,
                            null(),
                        ) as usize;
                        DestroyMenu(menu);

                        if cmd >= 200 && let Some(fmt) = CONVERT_FORMATS.get(cmd - 200) {
                            let Some(root) = loaded_root.clone() else {
                                set_status("Load a library first.");
                                continue;
                            };
                            let books: Vec<_> = selected_rows(list, &state)
                                .into_iter()
                                .filter_map(|i| {
                                    let r = &state.rows[i];
                                    r.primary_path()
                                        .map(|p| (r.id, p.to_path_buf(), r.title.clone()))
                                })
                                .collect();
                            start_convert_into_library(
                                h,
                                root,
                                books,
                                fmt,
                                &mut state,
                                &tx,
                                &set_status,
                            );
                        } else if cmd == 1 {
                            let paths: Vec<PathBuf> = selected_rows(list, &state)
                                .into_iter()
                                .filter_map(|i| state.rows[i].primary_path().map(Path::to_path_buf))
                                .collect();
                            if paths.is_empty() {
                                set_status("Select a book with a format first.");
                                continue;
                            }
                            run_external_export(h, paths, true, &mut state, &tx, &set_status);
                        } else if cmd == 2 {
                            if let Some(p) = choose(h, None, false) {
                                run_external_export(h, vec![p], true, &mut state, &tx, &set_status);
                            }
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
                            if let Err(e) = open(&p, &mut ready) {
                                message(&e.to_string())
                            }
                        } else {
                            run_external_export(h, vec![p], false, &mut state, &tx, &set_status);
                        }
                    }
                    ACT_CONTEXT_MENU => {
                        let sel = selected_rows(list, &state);
                        if sel.is_empty() {
                            continue;
                        }
                        let book = state.rows[sel[0]].clone();
                        let menu = CreatePopupMenu();
                        let has_fmt = !book.formats.is_empty();
                        append_item(
                            menu,
                            1,
                            "View\tV",
                            MF_STRING | if has_fmt { 0 } else { MF_GRAYED },
                        );
                        if book.formats.len() > 1 {
                            let sub = CreatePopupMenu();
                            for (fi, f) in book.formats.iter().enumerate() {
                                append_item(
                                    sub,
                                    300 + fi,
                                    &format!("{} ({:.2} MB)", f.format, f.size as f64 / 1_048_576.0),
                                    MF_STRING,
                                );
                            }
                            AppendMenuW(menu, MF_POPUP, sub as usize, w!("View specific format"));
                        }
                        append_item(menu, 2, "Edit metadata\tE", MF_STRING);

                        let conv_sub = CreatePopupMenu();
                        for (ci, fmt) in CONVERT_FORMATS.iter().enumerate() {
                            append_item(
                                conv_sub,
                                400 + ci,
                                &format!("Into library ({})", fmt.to_ascii_uppercase()),
                                MF_STRING | if has_fmt { 0 } else { MF_GRAYED },
                            );
                        }
                        AppendMenuW(conv_sub, MF_SEPARATOR, 0, null());
                        append_item(
                            conv_sub,
                            3,
                            "To external file…",
                            MF_STRING | if has_fmt { 0 } else { MF_GRAYED },
                        );
                        AppendMenuW(menu, MF_POPUP, conv_sub as usize, w!("Convert books"));

                        append_item(
                            menu,
                            4,
                            "Save to disk\tS",
                            MF_STRING | if has_fmt { 0 } else { MF_GRAYED },
                        );
                        append_item(menu, 5, "Open book folder\tO", MF_STRING);

                        let sim_sub = CreatePopupMenu();
                        append_item(
                            sim_sub,
                            10,
                            "Books by same author",
                            MF_STRING | if book.authors_list.is_empty() { MF_GRAYED } else { 0 },
                        );
                        append_item(
                            sim_sub,
                            11,
                            "Books in same series",
                            MF_STRING | if book.series.is_empty() { MF_GRAYED } else { 0 },
                        );
                        append_item(
                            sim_sub,
                            12,
                            "Books by same publisher",
                            MF_STRING | if book.publisher.is_empty() { MF_GRAYED } else { 0 },
                        );
                        append_item(
                            sim_sub,
                            13,
                            "Books with same tag",
                            MF_STRING | if book.tags_list.is_empty() { MF_GRAYED } else { 0 },
                        );
                        AppendMenuW(menu, MF_POPUP, sim_sub as usize, w!("Similar books"));

                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        append_item(menu, 6, "Remove books…\tDel", MF_STRING);

                        let mut pt = POINT::default();
                        GetCursorPos(&mut pt);
                        let cmd = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            pt.x,
                            pt.y,
                            0,
                            h,
                            null(),
                        ) as usize;
                        DestroyMenu(menu);

                        match cmd {
                            1 => {
                                if let Some(p) = book.primary_path()
                                    && let Err(e) = open(p, &mut ready)
                                {
                                    message(&e.to_string());
                                }
                            }
                            2 | 6 => {
                                PostMessageW(h, ACTION, ACT_EDIT, 0);
                            }
                            3 => {
                                let paths: Vec<PathBuf> = sel
                                    .into_iter()
                                    .filter_map(|i| {
                                        state.rows[i].primary_path().map(Path::to_path_buf)
                                    })
                                    .collect();
                                if !paths.is_empty() {
                                    run_external_export(h, paths, true, &mut state, &tx, &set_status);
                                }
                            }
                            4 => {
                                PostMessageW(h, ACTION, ACT_SAVE, 0);
                            }
                            5 => {
                                PostMessageW(h, ACTION, ACT_OPEN_FOLDER, 0);
                            }
                            10..=13 => {
                                let q = match cmd {
                                    10 => book
                                        .authors_list
                                        .first()
                                        .map(|a| facet_query(0, a))
                                        .unwrap_or_default(),
                                    11 => facet_query(1, &book.series),
                                    12 => facet_query(3, &book.publisher),
                                    _ => book
                                        .tags_list
                                        .first()
                                        .map(|t| facet_query(5, t))
                                        .unwrap_or_default(),
                                };
                                if !q.is_empty() {
                                    SetWindowTextW(search, wide(&q).as_ptr());
                                    PostMessageW(h, ACTION, ACT_SEARCH, 0);
                                }
                            }
                            c if (300..400).contains(&c) => {
                                if let Some(f) = book.formats.get(c - 300)
                                    && let Err(e) = open(&f.path, &mut ready)
                                {
                                    message(&e.to_string());
                                }
                            }
                            c if c >= 400 => {
                                if let Some(fmt) = CONVERT_FORMATS.get(c - 400)
                                    && let Some(root) = loaded_root.clone()
                                {
                                    let books: Vec<_> = sel
                                        .into_iter()
                                        .filter_map(|i| {
                                            let r = &state.rows[i];
                                            r.primary_path()
                                                .map(|p| (r.id, p.to_path_buf(), r.title.clone()))
                                        })
                                        .collect();
                                    start_convert_into_library(
                                        h,
                                        root,
                                        books,
                                        fmt,
                                        &mut state,
                                        &tx,
                                        &set_status,
                                    );
                                }
                            }
                            _ => {}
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
                                            vec.sort_by(|a, b| b.0.chars().count().cmp(&a.0.chars().count()));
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
                        let mut indices: Vec<_> =
                            (0..rows.len()).filter(|&i| expr.matches(&rows[i])).collect();
                        indices.sort_by(|&a, &b| {
                            let (a, b) = (&rows[a], &rows[b]);
                            let order = match state.sort {
                                0 => a.title_sort.to_lowercase().cmp(&b.title_sort.to_lowercase()),
                                1 => a.author_sort.to_lowercase().cmp(&b.author_sort.to_lowercase()),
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
                            "{} of {} books   {}{srv_tag}",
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
                        && let Err(e) = open(p, &mut ready)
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
                        SendMessageW(list, LVM_SETITEMSTATE, usize::MAX, (&raw const item) as isize);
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
        DeleteObject(font);
    }
    Ok(())
}

unsafe fn run_external_export(
    h: HWND,
    mut paths: Vec<PathBuf>,
    convert: bool,
    state: &mut State,
    tx: &std::sync::mpsc::Sender<String>,
    set_status: &dyn Fn(&str),
) {
    let p = paths.remove(0);
    let remaining = paths;
    if let Some(dest) = choose(h, Some(&p), convert) {
        if dest.exists() {
            message("Choose a new filename. Existing files are kept intact.");
            return;
        }
        if crate::ext(&dest).is_empty() {
            message("Include an output extension such as .epub or .txt.");
            return;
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
                return;
            }
        }
        let settings = if convert {
            match crate::convert::settings::Settings::load() {
                Ok(s) => s,
                Err(e) => {
                    message(&format!("{e:#}"));
                    return;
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
                let saved = crate::convert::batch_with(&settings, &jobs, |path, e| {
                    errors.push(format!("{} - {e:#}", path.display()))
                });
                let _ = tx.send(format!(
                    "Converted {saved} of {}. {}",
                    jobs.len(),
                    errors.join(" | ")
                ));
                PostMessageW(hwnd as _, ACTION, ACT_JOB_MSG, 0);
                return;
            }
            let result = if convert {
                crate::convert::configured(&p, &dest, &settings)
            } else {
                copy_new(&p, &dest)
            };
            let _ = tx.send(match result {
                Ok(engine) => format!("Saved via {engine}   {}", dest.display()),
                Err(e) => format!("{e:#}"),
            });
            PostMessageW(hwnd as _, ACTION, ACT_JOB_MSG, 0);
        });
    }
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

fn copy_new(p: &Path, dest: &Path) -> Result<&'static str> {
    let mut input = std::fs::File::open(p)?;
    let mut output = std::fs::File::create_new(dest)?;
    std::io::copy(&mut input, &mut output)?;
    Ok("Save to disk")
}
