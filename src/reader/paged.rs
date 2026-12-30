use super::{Mark, Place, Publication, State, source::Source};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Instant};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy},
    platform::{run_return::EventLoopExtRunReturn, windows::WindowExtWindows},
    window::{Icon, Window, WindowBuilder},
};
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
use windows_core::HSTRING;
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::{AttachThreadInput, GetCurrentThreadId},
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, BringWindowToTop, GetClassNameW, GetForegroundWindow,
        GetWindowThreadProcessId, SetForegroundWindow,
    },
};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows, http::Response};

pub struct Engine {
    view: WebView,
    window: Window,
    events: EventLoop<String>,
    _context: wry::WebContext,
    book: Rc<RefCell<Option<Publication>>>,
}

// The WebView searches occurrences, while the menu shows one result per block.
fn passage_hits<'a>(
    blocks: &'a [super::source::Block],
    query: &'a str,
) -> impl Iterator<Item = (usize, String)> + 'a {
    let mut occurrence = 0;
    blocks.iter().filter_map(move |block| {
        let count = block.text.to_lowercase().matches(query).count();
        if count == 0 {
            return None;
        }
        let start = occurrence;
        occurrence += count;
        Some((start, block.text.chars().take(130).collect()))
    })
}

fn resource(book: &mut Publication, name: &str) -> Result<(String, Vec<u8>)> {
    match &mut book.source {
        Source::Epub(b) => {
            let mime = b.types.get(name).context("Not in manifest")?.clone();
            let mut data = b.read(name)?;
            // HTML's tokenizer treats a self-closing XHTML title as an open
            // raw-text element, hiding the entire body of some cover pages.
            if mime == "application/xhtml+xml" && data.windows(6).any(|w| w == b"<title") {
                data = String::from_utf8(data)?
                    .replace("<title/>", "<title></title>")
                    .replace("<title />", "<title></title>")
                    .into_bytes();
            }
            // Forced page breaks only act on columns when they name them.
            if mime == "text/css" {
                data = column_breaks(&String::from_utf8_lossy(&data)).into_bytes();
            }
            let mime = match mime.as_str() {
                "application/xhtml+xml" | "text/html" => "text/html; charset=utf-8".into(),
                _ => mime,
            };
            Ok((mime, data))
        }
        Source::Text(parts) => Ok((
            "text/html; charset=utf-8".into(),
            parts
                .get(name.parse::<usize>()?)
                .context("No part")?
                .as_bytes()
                .to_vec(),
        )),
        _ => anyhow::bail!("Fixed layout"),
    }
}
fn column_breaks(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(i) = rest.find("page-break-") {
        out.push_str(&rest[..i]);
        rest = &rest[i + "page-break-".len()..];
        let column = ["before", "after"].into_iter().find_map(|side| {
            let value = rest
                .strip_prefix(side)?
                .trim_start()
                .strip_prefix(':')?
                .trim_start();
            Some((side, value.strip_prefix("always")?))
        });
        if let Some((side, tail)) = column {
            out.push_str("break-");
            out.push_str(side);
            out.push_str(":column");
            rest = tail;
        } else {
            out.push_str("page-break-");
        }
    }
    out + rest
}
// Only the reader shell runs JavaScript. Book frames are sandboxed and
// their CSS, fonts and images resolve against the publication manifest.
fn serve(store: &mut Option<Publication>, path: &str) -> Response<std::borrow::Cow<'static, [u8]>> {
    const SHELL: &str = "default-src 'self'; img-src 'self' data:; script-src 'unsafe-inline'; style-src 'unsafe-inline'; object-src 'none'; base-uri 'none'";
    const CHAPTER: &str = "default-src 'none'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data:; base-uri 'none'; form-action 'none'; script-src 'none'";
    let response = Response::builder().header("Cache-Control", "no-store");
    if path == "/" {
        return response
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Content-Security-Policy", SHELL)
            .body(include_bytes!("paged.html").as_slice().into())
            .unwrap();
    }
    let data = path
        .strip_prefix("/book/")
        .and_then(|p| crate::book::decoded(p).ok())
        .and_then(|n| resource(store.as_mut()?, &n).ok());
    if let Some((mime, bytes)) = data
        && wry::http::HeaderValue::from_str(&mime).is_ok()
    {
        return response
            .header("Content-Type", mime)
            .header("Content-Security-Policy", CHAPTER)
            .body(bytes.into())
            .unwrap();
    }
    response.status(404).body(Vec::new().into()).unwrap()
}
// CSS cannot reach the engine's default sizes, which tables and code use.
// The reply arrives as a "fonts" event, even if the engine refuses.
fn devtools(
    view: &WebView,
    proxy: EventLoopProxy<String>,
    method: &str,
    params: Value,
    reply: bool,
) {
    let done = move || {
        if reply {
            let _ = proxy.send_event(json!({"type":"fonts"}).to_string());
        }
    };
    let fallback = done.clone();
    let name = method.to_owned();
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
        if let Err(e) = result {
            eprintln!("{name}: {e}");
        }
        done();
        Ok(())
    }));
    let sent = unsafe {
        view.webview().CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(params.to_string()),
            &handler,
        )
    };
    if let Err(e) = sent {
        eprintln!("{method}: {e}");
        fallback();
    }
}
fn font_size(view: &WebView, proxy: EventLoopProxy<String>, size: f32) {
    let fixed = (size * 13. / 16.) as u32;
    devtools(
        view,
        proxy,
        "Page.setFontSizes",
        json!({"fontSizes":{"standard":size as u32,"fixed":fixed}}),
        true,
    );
}
unsafe fn activate_window(hwnd: HWND) -> bool {
    if unsafe { SetForegroundWindow(hwnd) } != 0 {
        return true;
    }
    // If the Library window still owns foreground (e.g. trailing mouse-up or
    // key-up arrived after AllowSetForegroundWindow), attach to its input queue
    // briefly so the handoff completes without stealing focus from other apps.
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() || fg == hwnd {
        return fg == hwnd;
    }
    let mut class = [0u16; 32];
    let len = unsafe { GetClassNameW(fg, class.as_mut_ptr(), class.len() as i32) } as usize;
    if len == 0 || String::from_utf16_lossy(&class[..len]) != "LeafLibrary" {
        return false;
    }
    let cur_tid = unsafe { GetCurrentThreadId() };
    let fg_tid = unsafe { GetWindowThreadProcessId(fg, std::ptr::null_mut()) };
    if fg_tid != 0 && fg_tid != cur_tid {
        let attached = unsafe { AttachThreadInput(cur_tid, fg_tid, 1) } != 0;
        let _ = unsafe { BringWindowToTop(hwnd) };
        let ok = unsafe { SetForegroundWindow(hwnd) != 0 || GetForegroundWindow() == hwnd };
        if attached {
            let _ = unsafe { AttachThreadInput(cur_tid, fg_tid, 0) };
        }
        return ok;
    }
    false
}

impl Engine {
    pub fn new() -> Result<Self> {
        let events = EventLoopBuilder::<String>::with_user_event().build();
        let proxy = events.create_proxy();
        let img = image::load_from_memory(include_bytes!("../../assets/viewer.png"))?
            .thumbnail(64, 64)
            .into_rgba8();
        let icon = Icon::from_rgba(img.to_vec(), img.width(), img.height())?;
        // Keep the preloaded window unmaximized until shown; tao calls
        // ShowWindow(SW_MAXIMIZE) before hiding when with_maximized(true) is set.
        let window = WindowBuilder::new()
            .with_visible(false)
            .with_window_icon(Some(icon))
            .build(&events)?;
        let book = Rc::new(RefCell::new(None::<Publication>));
        let store = book.clone();
        // WebView2 refuses to share a folder between processes with different
        // browser arguments. Rename this whenever the arguments below change.
        let cache = PathBuf::from(std::env::var_os("LOCALAPPDATA").context("No local app data")?)
            .join("Leaf/WebView2-contrast");
        let mut context = wry::WebContext::new(Some(cache));
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_focused(false)
            .with_background_color((0, 0, 0, 255))
            // Keep wry's own flags. The contrast matches the weight of calibre's text.
            .with_additional_browser_args(concat!(
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
                " --text-contrast=0.5"
            ))
            .with_browser_accelerator_keys(false)
            .with_default_context_menus(false)
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_navigation_handler(|u| {
                matches!(u.as_str(), "http://leaf.localhost/" | "about:blank")
            })
            .with_custom_protocol("leaf".into(), move |_, req| {
                serve(&mut store.borrow_mut(), req.uri().path())
            })
            .with_ipc_handler(move |msg| {
                let _ = proxy.send_event(msg.into_body());
            })
            .build(&window)?;
        Ok(Self {
            view,
            _context: context,
            window,
            events,
            book,
        })
    }
    // Continue pumping Windows messages while the library waits for a selection.
    pub fn wait_for_path(&mut self) -> Result<String> {
        let proxy = self.events.create_proxy();
        let input = std::thread::spawn(move || {
            let mut line = String::new();
            let result = std::io::stdin().read_line(&mut line).map(|_| line);
            let _ = proxy.send_event(String::new());
            result
        });
        self.events.run_return(|event, _, flow| {
            *flow = if matches!(event,Event::UserEvent(ref s) if s.is_empty()) {
                ControlFlow::Exit
            } else {
                ControlFlow::Wait
            };
        });
        Ok(input
            .join()
            .map_err(|_| anyhow::anyhow!("Reader input failed"))??)
    }
    pub fn read(
        mut self,
        book: Publication,
        mut state: State,
        save: Option<PathBuf>,
        path: PathBuf,
        start: Instant,
        test: bool,
    ) -> Result<()> {
        devtools(
            &self.view,
            self.events.create_proxy(),
            "Page.setFontFamilies",
            json!({"fontFamilies":{"standard":"Times New Roman","serif":"Times New Roman","sansSerif":"Arial","fixed":"Courier New"}}),
            false,
        );
        self.view.load_url("http://leaf.localhost/")?;
        let count = book.count;
        let paths: Vec<String> = match &book.source {
            Source::Epub(b) => b.spine.clone(),
            _ => (0..count).map(|i| i.to_string()).collect(),
        };
        self.window
            .set_title(&format!("{} — E-book viewer — Leaf", book.title));
        let hwnd = self.window.hwnd() as HWND;
        self.window.set_maximized(true);
        self.window.set_visible(true);
        let mut activated = unsafe { activate_window(hwnd) };
        if activated {
            let _ = self.view.focus();
        }
        let images: Vec<usize> = match &book.source {
            Source::Epub(b) => paths
                .iter()
                .enumerate()
                .filter_map(|(i, name)| {
                    b.types
                        .get(name)
                        .filter(|t| t.starts_with("image/"))
                        .map(|_| i)
                })
                .collect(),
            _ => vec![],
        };
        let config = json!({"title":book.title,"paths":paths,"toc":book.contents,"state":state,"images":images,"columns":super::calibre_settings().map(|s| s["columns_per_screen"].clone())});
        *self.book.borrow_mut() = Some(book);
        let mut error = None;
        let mut started = false;
        let mut opened = false;
        let mut next = None;
        let mut painted = false;
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        let mut search_id = 0;
        let proxy = self.events.create_proxy();
        self.events.run_return(|event, _, flow| {
            if !painted && Instant::now() >= deadline {
                error = Some(anyhow::anyhow!("Timed out loading the first page"));
                *flow = ControlFlow::Exit;
                return;
            }
            *flow = if painted {
                ControlFlow::Wait
            } else {
                ControlFlow::WaitUntil(deadline)
            };
            match event {
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } => *flow = ControlFlow::Exit,
                Event::UserEvent(raw) => {
                    let Ok(m) = serde_json::from_str::<Value>(&raw) else {
                        return;
                    };
                    let num = |key: &str| m[key].as_u64().unwrap_or_default() as usize;
                    match m["type"].as_str().unwrap_or_default() {
                        "ready" if !started => {
                            started = true;
                            if !activated {
                                activated = unsafe { activate_window(hwnd) };
                            }
                            if unsafe { GetForegroundWindow() } == hwnd {
                                let _ = self.view.focus();
                            }
                            font_size(&self.view, proxy.clone(), state.size);
                            let proxy = proxy.clone();
                            let path = path.clone();
                            std::thread::spawn(move || {
                                let weights = Publication::open(&path)
                                    .map(|mut b| b.weights())
                                    .unwrap_or_else(|_| vec![0; count]);
                                let _ = proxy.send_event(
                                    json!({"type":"weights","data":weights}).to_string(),
                                );
                            });
                        }
                        "fonts" => {
                            if let Some(size) = m["size"].as_f64() {
                                font_size(&self.view, proxy.clone(), size.clamp(8., 80.) as f32);
                                return;
                            }
                            let script = if opened {
                                "fontsReady()".to_owned()
                            } else {
                                opened = true;
                                format!("openBook({config})")
                            };
                            if let Err(e) = self.view.evaluate_script(&script) {
                                error = Some(e.into());
                                *flow = ControlFlow::Exit;
                            }
                        }
                        "weights" => {
                            let _ = self
                                .view
                                .evaluate_script(&format!("setWeights({})", m["data"]));
                        }
                        "fullscreen" => {
                            let on = m["on"].as_bool().unwrap_or_default();
                            self.window.set_fullscreen(
                                on.then_some(tao::window::Fullscreen::Borderless(None)),
                            );
                        }
                        "quit" => *flow = ControlFlow::Exit,
                        "reload" => {
                            next = Some(path.clone());
                            *flow = ControlFlow::Exit;
                        }
                        "open" => {
                            if let Some(p) = crate::ui::pick_book() {
                                next = Some(p);
                                *flow = ControlFlow::Exit;
                            }
                        }
                        "paint" => {
                            if !painted {
                                if !activated {
                                    activated = unsafe { activate_window(hwnd) };
                                }
                                // Don't reclaim focus if the user switched away during layout.
                                if unsafe { GetForegroundWindow() } == hwnd {
                                    let _ = self.view.focus();
                                }
                            }
                            painted = true;
                            if test {
                                println!(
                                    "Leaf paged reader rendered in {:.2} ms, {} pages in section",
                                    start.elapsed().as_secs_f64() * 1000.,
                                    num("pages")
                                );
                                *flow = ControlFlow::Exit;
                            }
                        }
                        "error" => {
                            error = Some(anyhow::anyhow!("Reader: {}", m["message"]));
                            *flow = ControlFlow::Exit;
                        }
                        "position" => {
                            if let Ok(place) = serde_json::from_value::<Place>(m["place"].clone())
                                && place.index < count
                                && place.offset.is_finite()
                            {
                                state.place = place;
                            }
                            if let Some(size) = m["size"].as_f64() {
                                state.size = size.clamp(8., 80.) as f32;
                            }
                            state.flow = m["flow"].as_bool().unwrap_or(state.flow);
                            state.dark = m["dark"].as_bool().unwrap_or(state.dark);
                            state.serif = m["serif"].as_bool().unwrap_or(state.serif);
                        }
                        "mark" | "remove" | "note" => {
                            let i = num("i");
                            if m["type"] == "mark" {
                                state.marks.push(Mark::new(state.place.clone()));
                            } else if i < state.marks.len() {
                                if m["type"] == "remove" {
                                    state.deleted.insert(state.marks.remove(i).id);
                                } else {
                                    state.marks[i].note =
                                        m["note"].as_str().unwrap_or("").to_owned();
                                    state.marks[i].touch();
                                    return;
                                }
                            }
                            let _ = self
                                .view
                                .evaluate_script(&format!("showMarks({})", json!(state.marks)));
                        }
                        "search" => {
                            search_id += 1;
                            let id = search_id;
                            let query = m["query"].as_str().unwrap_or("").to_lowercase();
                            if query.is_empty() {
                                return;
                            }
                            let proxy = proxy.clone();
                            let path = path.clone();
                            std::thread::spawn(move || {
                                let mut results = vec![];
                                if let Ok(mut book) = Publication::open(&path) {
                                    'sections: for i in 0..book.count {
                                        if let Ok(section) = book.section(i) {
                                            for (occurrence, text) in
                                                passage_hits(&section.blocks, &query)
                                            {
                                                results.push((i, occurrence, text));
                                                if results.len() == 500 {
                                                    break 'sections;
                                                }
                                            }
                                        }
                                    }
                                }
                                let _ = proxy.send_event(
                                    json!({"type":"results","id":id,"hits":results}).to_string(),
                                );
                            });
                        }
                        "results" if num("id") == search_id => {
                            let _ = self
                                .view
                                .evaluate_script(&format!("results({})", m["hits"]));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        });
        if let Some(e) = error {
            return Err(e);
        }
        if let Some(save) = save {
            crate::device::close_reader(&path, &save, &mut state)?;
        }
        if let Some(next) = next {
            let child = std::process::Command::new(std::env::current_exe()?)
                .arg("open")
                .arg(next)
                .spawn()?;
            unsafe { AllowSetForegroundWindow(child.id()) };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn later_passages_skip_all_earlier_matches() {
        let blocks =
            ["Leaf leaf", "no match", "last LEAF"].map(|text| super::super::source::Block {
                text: text.into(),
                ..Default::default()
            });
        assert_eq!(
            passage_hits(&blocks, "leaf").collect::<Vec<_>>(),
            vec![(0, "Leaf leaf".into()), (2, "last LEAF".into())]
        );
    }
    #[test]
    fn forced_breaks() {
        assert_eq!(
            column_breaks(
                "a{page-break-before : always}b{page-break-after:avoid;page-break-after:always}"
            ),
            "a{break-before:column}b{page-break-after:avoid;break-after:column}"
        );
    }
    #[test]
    fn manifest_and_sandbox() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.epub");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path)?);
        use std::io::Write;
        for (name, data) in [
            (
                "META-INF/container.xml",
                r#"<container><rootfile full-path="package.opf"/></container>"#,
            ),
            (
                "package.opf",
                r#"<package><manifest><item id="a" href="text/a%201.xhtml" media-type="application/xhtml+xml"/><item id="b" href="style.css" media-type="text/css"/></manifest><spine><itemref idref="a"/></spine></package>"#,
            ),
            (
                "text/a 1.xhtml",
                r#"<html><head><title/><link rel="stylesheet" href="../style.css"/></head><body><p>Sample</p></body></html>"#,
            ),
            ("style.css", "p { text-indent: 2em }"),
            ("hidden", "not listed"),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())?;
            zip.write_all(data.as_bytes())?;
        }
        zip.finish()?;
        let mut store = Some(Publication::open(&path)?);
        let shell = serve(&mut store, "/");
        assert!(
            shell.headers()["Content-Security-Policy"]
                .to_str()?
                .contains("img-src 'self' data:")
        );
        let doc = serve(&mut store, "/book/text/a%201.xhtml");
        assert!(
            doc.headers()["Content-Security-Policy"]
                .to_str()?
                .contains("script-src 'none'")
        );
        let text = std::str::from_utf8(doc.body())?;
        assert!(text.contains("<title></title>") && text.contains("../style.css"));
        assert_eq!(
            serve(&mut store, "/book/style.css").body().as_ref(),
            b"p { text-indent: 2em }"
        );
        assert_eq!(serve(&mut store, "/book/hidden").status(), 404);
        Ok(())
    }
}
