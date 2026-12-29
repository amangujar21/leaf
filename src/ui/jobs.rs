use super::*;

pub(super) unsafe fn launch_editor(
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

pub(super) unsafe fn start_import_files(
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

pub(super) unsafe fn start_convert_into_library(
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

pub(super) unsafe fn run_external_export(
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

fn copy_new(p: &Path, dest: &Path) -> Result<&'static str> {
    let mut input = std::fs::File::open(p)?;
    let mut output = std::fs::File::create_new(dest)?;
    std::io::copy(&mut input, &mut output)?;
    Ok("Save to disk")
}
