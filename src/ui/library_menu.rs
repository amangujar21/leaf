use super::*;
pub(super) unsafe fn library_menu(
    h: HWND,
    state: &mut State,
    server: &mut Option<ServerHandle>,
    loaded_root: Option<&Path>,
    set_status: &dyn Fn(&str),
) {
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
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, h, null()) as usize;
    DestroyMenu(menu);

    if cmd >= 100 || matches!(cmd, 1 | 2) {
        let target = match cmd {
            1 => pick_folder(
                h,
                "Choose an existing Calibre library folder (containing metadata.db)",
            ),
            2 => pick_folder(h, "Choose an empty folder for the new library"),
            _ => known.get(cmd - 100).cloned(),
        };
        let Some(dir) = target else { return };
        if cmd == 2
            && let Err(e) = library::create_empty_library(&dir)
        {
            message(&format!("{e:#}"));
            return;
        }
        if let Err(e) = library::set_active_library(&dir) {
            message(&format!("{e:#}"));
            return;
        }
        if let Some(srv) = server.take() {
            srv.stop();
            state.server_url = None;
            InvalidateRect(GetDlgItem(h, 9), null(), 1);
        }
        PostMessageW(h, ACTION, ACT_REFRESH, 0);
    } else if cmd == 3 {
        if let Some(root) = loaded_root {
            match crate::editor::add_empty_book(root, "New Book", "Unknown") {
                Ok(id) => {
                    PostMessageW(h, ACTION, ACT_REFRESH, 0);
                    let _ = launch_editor(h, root, BTreeSet::from([id]), None, state);
                }
                Err(e) => message(&format!("{e:#}")),
            }
        }
    } else if cmd == 4 {
        if let Some(root) = loaded_root {
            set_status("Checking library integrity…");
            match library::check_library(root) {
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
