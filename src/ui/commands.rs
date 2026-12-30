use super::*;

pub(super) struct Commands<'a> {
    pub h: HWND,
    pub list: HWND,
    pub state: &'a mut State,
    pub loaded_root: Option<&'a Path>,
    pub tx: &'a std::sync::mpsc::Sender<String>,
    pub set_status: &'a dyn Fn(&str),
}

impl Commands<'_> {
    pub(super) unsafe fn connect(self, server: &mut Option<ServerHandle>) {
        let Self {
            h,
            list,
            state,
            loaded_root,
            tx,
            set_status,
        } = self;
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
        let cmd =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, h, null()) as usize;
        DestroyMenu(menu);

        match cmd {
            1 => {
                if let Some(srv) = server.take() {
                    srv.stop();
                    state.server_url = None;
                    InvalidateRect(GetDlgItem(h, 9), null(), 1);
                    set_status("Content server stopped.");
                } else if let Some(root) = loaded_root.map(Path::to_owned) {
                    match crate::server::start(root, "127.0.0.1", 8080) {
                        Ok(srv) => {
                            let url = srv.url();
                            set_status(&format!(
                                "Content server running at {url}   (OPDS: {url}/opds)"
                            ));
                            state.server_url = Some(url);
                            *server = Some(srv);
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
                let sel = selected_rows(list, state);
                let paths: Vec<PathBuf> = sel
                    .into_iter()
                    .filter_map(|i| state.rows[i].primary_path().map(Path::to_path_buf))
                    .collect();
                if paths.is_empty() {
                    set_status("Select one or more books with formats first.");
                    return;
                }
                let Some(root) = pick_folder(
                    h,
                    "Sync selected books and notes to a Leaf Books folder here",
                ) else {
                    return;
                };
                if loaded_root.is_some_and(|library| {
                    root.canonicalize()
                        .is_ok_and(|p| library.canonicalize().is_ok_and(|l| p.starts_with(l)))
                }) {
                    message("Choose a folder outside the Calibre library.");
                    return;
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
    pub(super) unsafe fn convert(self) {
        let Self {
            h,
            list,
            state,
            loaded_root,
            tx,
            set_status,
        } = self;
        let menu = CreatePopupMenu();
        for (idx, fmt) in CONVERT_FORMATS.iter().enumerate() {
            append_item(
                menu,
                200 + idx,
                &format!(
                    "Convert selected into library ({})",
                    fmt.to_ascii_uppercase()
                ),
                MF_STRING,
            );
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        append_item(menu, 1, "Convert selected to external file…", MF_STRING);
        append_item(menu, 2, "Convert external file…", MF_STRING);

        let (x, y) = button_menu_pos(h, 3);
        let cmd =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, h, null()) as usize;
        DestroyMenu(menu);

        if cmd >= 200
            && let Some(fmt) = CONVERT_FORMATS.get(cmd - 200)
        {
            let Some(root) = loaded_root.map(Path::to_owned) else {
                set_status("Load a library first.");
                return;
            };
            let books: Vec<_> = selected_rows(list, state)
                .into_iter()
                .filter_map(|i| {
                    let r = &state.rows[i];
                    r.primary_path()
                        .map(|p| (r.id, p.to_path_buf(), r.title.clone()))
                })
                .collect();
            start_convert_into_library(h, root, books, fmt, state, tx, set_status);
        } else if cmd == 1 {
            let paths: Vec<PathBuf> = selected_rows(list, state)
                .into_iter()
                .filter_map(|i| state.rows[i].primary_path().map(Path::to_path_buf))
                .collect();
            if paths.is_empty() {
                set_status("Select a book with a format first.");
                return;
            }
            run_external_export(h, paths, true, state, tx, set_status);
        } else if cmd == 2 {
            if let Some(p) = choose(h, None, false) {
                run_external_export(h, vec![p], true, state, tx, set_status);
            }
        }
    }
    pub(super) unsafe fn context(self, search: HWND, ready: &mut Option<Pipe>) {
        let Self {
            h,
            list,
            state,
            loaded_root,
            tx,
            set_status,
        } = self;
        let sel = selected_rows(list, state);
        if sel.is_empty() {
            return;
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
            MF_STRING
                | if book.authors_list.is_empty() {
                    MF_GRAYED
                } else {
                    0
                },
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
            MF_STRING
                | if book.publisher.is_empty() {
                    MF_GRAYED
                } else {
                    0
                },
        );
        append_item(
            sim_sub,
            13,
            "Books with same tag",
            MF_STRING
                | if book.tags_list.is_empty() {
                    MF_GRAYED
                } else {
                    0
                },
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
                    && let Err(e) = open(h, p, ready)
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
                    .filter_map(|i| state.rows[i].primary_path().map(Path::to_path_buf))
                    .collect();
                if !paths.is_empty() {
                    run_external_export(h, paths, true, state, tx, set_status);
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
                    && let Err(e) = open(h, &f.path, ready)
                {
                    message(&e.to_string());
                }
            }
            c if c >= 400 => {
                if let Some(fmt) = CONVERT_FORMATS.get(c - 400)
                    && let Some(root) = loaded_root.map(Path::to_owned)
                {
                    let books: Vec<_> = sel
                        .into_iter()
                        .filter_map(|i| {
                            let r = &state.rows[i];
                            r.primary_path()
                                .map(|p| (r.id, p.to_path_buf(), r.title.clone()))
                        })
                        .collect();
                    start_convert_into_library(h, root, books, fmt, state, tx, set_status);
                }
            }
            _ => {}
        }
    }
}
