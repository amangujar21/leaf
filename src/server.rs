use crate::{
    library::{self, BookRow},
    search,
};
use anyhow::{Context, Result};
use percent_encoding::percent_decode_str;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

pub struct ServerHandle {
    addr: String,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl ServerHandle {
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.addr);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

pub fn start(root: PathBuf, bind: &str, port: u16) -> Result<ServerHandle> {
    let listener = TcpListener::bind((bind, port))
        .with_context(|| format!("Cannot bind content server on {bind}:{port}"))?;
    let local = listener.local_addr()?;
    let addr = if bind == "0.0.0.0" {
        format!("127.0.0.1:{}", local.port())
    } else {
        local.to_string()
    };
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let catalog = Arc::new(Catalog::new(root)?);
    let join = thread::spawn(move || serve(listener, catalog, stop_flag));
    Ok(ServerHandle {
        addr,
        stop,
        join: Some(join),
    })
}

pub fn run_blocking(root: PathBuf, bind: &str, port: u16) -> Result<()> {
    let listener = TcpListener::bind((bind, port))
        .with_context(|| format!("Cannot bind content server on {bind}:{port}"))?;
    let local = listener.local_addr()?;
    println!("Leaf Content Server listening on http://{local}/ (OPDS: http://{local}/opds)");
    serve(
        listener,
        Arc::new(Catalog::new(root)?),
        Arc::new(AtomicBool::new(false)),
    );
    Ok(())
}

// Keep one SQLite connection for data_version, which is meaningful only
// between successive reads on the same connection (including WAL commits).
struct Catalog {
    root: PathBuf,
    cache: Mutex<Cache>,
}
struct Cache {
    db: rusqlite::Connection,
    snapshot: Option<(i64, Arc<Vec<BookRow>>)>,
}
impl Catalog {
    fn new(root: PathBuf) -> Result<Self> {
        let db = rusqlite::Connection::open_with_flags(
            root.join("metadata.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        Ok(Self {
            root,
            cache: Mutex::new(Cache { db, snapshot: None }),
        })
    }
    fn books(&self) -> Result<Arc<Vec<BookRow>>> {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let version = cache
            .db
            .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))?;
        if let Some((old, books)) = &cache.snapshot
            && *old == version
            && !self.root.join(".leaf-pending.json").try_exists()?
        {
            return Ok(Arc::clone(books));
        }
        let books = Arc::new(library::load_books_from(&self.root)?);
        cache.snapshot = Some((version, Arc::clone(&books)));
        Ok(books)
    }
}

fn serve(listener: TcpListener, catalog: Arc<Catalog>, stop: Arc<AtomicBool>) {
    let (tx, rx) = mpsc::sync_channel::<TcpStream>(32);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..8 {
        let (rx, catalog, stop) = (rx.clone(), catalog.clone(), stop.clone());
        thread::spawn(move || {
            loop {
                let request = rx.lock().unwrap().recv();
                let Ok(stream) = request else { break };
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = handle_client(stream, &catalog);
            }
        });
    }
    for stream in listener.incoming().flatten() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        if let Err(mpsc::TrySendError::Full(mut stream)) = tx.try_send(stream) {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
            let _ = write_response(
                &mut stream,
                "503 Service Unavailable",
                "text/plain",
                b"Busy",
            );
        }
    }
}

fn handle_client(mut stream: TcpStream, catalog: &Catalog) -> Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    // Drain headers
    let mut line = String::new();
    for _ in 0..64 {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    if method != "GET" && method != "HEAD" {
        return write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"Method Not Allowed",
        );
    }
    let (path, query) = raw_target.split_once('?').unwrap_or((raw_target, ""));
    let params = parse_query(query);

    if path == "/" || path == "/opds" {
        let books = catalog.books()?;
        let q = params.get("q").map(String::as_str).unwrap_or("");
        let page: usize = params
            .get("page")
            .and_then(|p| p.parse().ok())
            .unwrap_or(1)
            .max(1);
        let expr = search::parse(q);
        let filtered: Vec<&BookRow> = books.iter().filter(|b| expr.matches(b)).collect();
        if path == "/" {
            let html = render_index(&filtered, books.len(), q, page);
            return write_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                html.as_bytes(),
            );
        }
        let xml = render_opds(&filtered, q, page);
        return write_response(
            &mut stream,
            "200 OK",
            "application/atom+xml;profile=opds-catalog;charset=utf-8",
            xml.as_bytes(),
        );
    }

    if path == "/opds/search.xml" {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/">
  <ShortName>Leaf Library</ShortName>
  <Description>Search books in Leaf library</Description>
  <Url type="application/atom+xml;profile=opds-catalog" template="/opds?q={searchTerms}"/>
</OpenSearchDescription>"#;
        return write_response(
            &mut stream,
            "200 OK",
            "application/opensearchdescription+xml; charset=utf-8",
            xml.as_bytes(),
        );
    }

    if let Some(id_str) = path.strip_prefix("/book/")
        && let Ok(id) = id_str.parse::<i64>()
    {
        let books = catalog.books()?;
        if let Some(book) = books.iter().find(|b| b.id == id) {
            let html = render_book(book);
            return write_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                html.as_bytes(),
            );
        }
        return write_response(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Book not found",
        );
    }

    if let Some(id_str) = path.strip_prefix("/cover/")
        && let Ok(id) = id_str.parse::<i64>()
    {
        let books = catalog.books()?;
        if let Some(book) = books.iter().find(|b| b.id == id) {
            let cover = book.cover_path();
            if let Ok(bytes) = std::fs::read(&cover) {
                return write_response(&mut stream, "200 OK", "image/jpeg", &bytes);
            }
        }
        return write_response(&mut stream, "404 Not Found", "text/plain", b"No cover");
    }

    if let Some(rest) = path.strip_prefix("/download/")
        && let Some((id_str, fmt)) = rest.split_once('/')
        && let Ok(id) = id_str.parse::<i64>()
    {
        let books = catalog.books()?;
        if let Some(book) = books.iter().find(|b| b.id == id)
            && let Some(file) = book
                .formats
                .iter()
                .find(|f| f.format.eq_ignore_ascii_case(fmt))
            && let Ok(mut f) = std::fs::File::open(&file.path)
            && let Ok(meta) = f.metadata()
        {
            let mime = format_mime(&file.format);
            let filename = file
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("book")
                .replace('"', "");
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"{filename}\"\r\nConnection: close\r\n\r\n",
                meta.len()
            );
            stream.write_all(header.as_bytes())?;
            if method == "GET" {
                let mut buf = [0u8; 65536];
                loop {
                    let n = f.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    stream.write_all(&buf[..n])?;
                }
            }
            return Ok(());
        }
        return write_response(
            &mut stream,
            "404 Not Found",
            "text/plain",
            b"Format not found",
        );
    }

    write_response(&mut stream, "404 Not Found", "text/plain", b"Not Found")
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    Ok(())
}

fn parse_query(q: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let k = percent_decode_str(&k.replace('+', " "))
                .decode_utf8_lossy()
                .into_owned();
            let v = percent_decode_str(&v.replace('+', " "))
                .decode_utf8_lossy()
                .into_owned();
            map.insert(k, v);
        }
    }
    map
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn format_mime(fmt: &str) -> &'static str {
    match fmt.to_ascii_uppercase().as_str() {
        "EPUB" => "application/epub+zip",
        "PDF" => "application/pdf",
        "MOBI" | "PRC" | "AZW" => "application/x-mobipocket-ebook",
        "AZW3" => "application/vnd.amazon.ebook",
        "CBZ" => "application/vnd.comicbook+zip",
        "DOCX" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "ODT" => "application/vnd.oasis.opendocument.text",
        "FB2" => "application/x-fictionbook+xml",
        "TXT" => "text/plain; charset=utf-8",
        "HTML" | "HTM" | "XHTML" => "text/html; charset=utf-8",
        "RTF" => "application/rtf",
        _ => "application/octet-stream",
    }
}

fn render_index(books: &[&BookRow], total: usize, query: &str, page: usize) -> String {
    const PER_PAGE: usize = 48;
    let pages = books.len().div_ceil(PER_PAGE).max(1);
    let page = page.min(pages);
    let slice = &books[((page - 1) * PER_PAGE)..(page * PER_PAGE).min(books.len())];

    let mut cards = String::new();
    for b in slice {
        let cover = if b.has_cover {
            format!("<img src=\"/cover/{}\" alt=\"\" loading=\"lazy\">", b.id)
        } else {
            "<div class=\"nocover\">No Cover</div>".into()
        };
        let rating = library::format_rating(b.rating);
        let meta = if !b.series_display.is_empty() {
            format!("<div class=\"series\">{}</div>", esc(&b.series_display))
        } else {
            String::new()
        };
        cards.push_str(&format!(
            "<a class=\"card\" href=\"/book/{}\"><div class=\"thumb\">{cover}</div><div class=\"info\"><div class=\"title\">{}</div><div class=\"author\">{}</div>{meta}<div class=\"foot\"><span>{}</span><span class=\"stars\">{rating}</span></div></div></a>",
            b.id,
            esc(&b.title),
            esc(&b.author),
            esc(&b.formats_display),
        ));
    }

    let mut pager = String::new();
    if pages > 1 {
        let enc_q =
            percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC);
        if page > 1 {
            pager.push_str(&format!(
                "<a href=\"/?q={enc_q}&page={}\">← Previous</a>",
                page - 1
            ));
        }
        pager.push_str(&format!("<span>Page {page} of {pages}</span>"));
        if page < pages {
            pager.push_str(&format!(
                "<a href=\"/?q={enc_q}&page={}\">Next →</a>",
                page + 1
            ));
        }
    }

    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Leaf Content Server</title>
<style>
:root {{ color-scheme: light dark; --bg:#f6f6f7; --card:#fff; --ink:#171717; --muted:#666; --accent:#2c5791; --border:#ddd; }}
@media (prefers-color-scheme:dark) {{ :root {{ --bg:#1c1c1e; --card:#262629; --ink:#ededed; --muted:#aaa; --accent:#79bfff; --border:#3a3a3d; }} }}
body {{ margin:0; font:15px/1.45 "Segoe UI",system-ui,sans-serif; background:var(--bg); color:var(--ink); }}
header {{ position:sticky; top:0; background:var(--card); border-bottom:1px solid var(--border); padding:12px 20px; display:flex; gap:12px; align-items:center; flex-wrap:wrap; z-index:2; }}
header h1 {{ margin:0; font-size:18px; }}
header form {{ flex:1; display:flex; gap:8px; min-width:220px; }}
header input {{ flex:1; padding:8px 12px; border:1px solid var(--border); border-radius:6px; background:var(--bg); color:var(--ink); font:inherit; }}
header button, .pill {{ padding:8px 14px; border:1px solid var(--border); border-radius:6px; background:var(--accent); color:#fff; text-decoration:none; cursor:pointer; font:inherit; }}
.pill {{ background:transparent; color:var(--accent); }}
.bar {{ padding:10px 20px; color:var(--muted); font-size:13px; }}
.grid {{ display:grid; grid-template-columns:repeat(auto-fill,minmax(175px,1fr)); gap:16px; padding:0 20px 24px; }}
.card {{ background:var(--card); border:1px solid var(--border); border-radius:8px; overflow:hidden; text-decoration:none; color:inherit; display:flex; flex-direction:column; transition:transform .12s; }}
.card:hover {{ transform:translateY(-2px); }}
.thumb {{ height:230px; background:var(--bg); display:flex; align-items:center; justify-content:center; overflow:hidden; }}
.thumb img {{ width:100%; height:100%; object-fit:contain; }}
.nocover {{ color:var(--muted); font-size:13px; }}
.info {{ padding:10px; display:flex; flex-direction:column; gap:4px; flex:1; }}
.title {{ font-weight:600; font-size:14px; display:-webkit-box; -webkit-line-clamp:2; -webkit-box-orient:vertical; overflow:hidden; }}
.author, .series {{ font-size:12px; color:var(--muted); white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }}
.foot {{ margin-top:auto; padding-top:6px; display:flex; justify-content:space-between; font-size:11px; color:var(--muted); }}
.stars {{ color:#d49b00; }}
.pager {{ display:flex; justify-content:center; gap:16px; padding:16px; align-items:center; }}
.pager a {{ color:var(--accent); text-decoration:none; }}
</style></head><body>
<header>
  <h1><a href="/" style="color:inherit;text-decoration:none">Leaf Library</a></h1>
  <form method="get" action="/"><input name="q" value="{}" placeholder="Search (e.g. author:tolkien tag:fantasy rating:>=4)"><button type="submit">Search</button></form>
  <a class="pill" href="/opds">OPDS Feed</a>
</header>
<div class="bar">Showing {} of {} books</div>
<main class="grid">{cards}</main>
<div class="pager">{pager}</div>
</body></html>"#,
        esc(query),
        books.len(),
        total
    )
}

fn render_book(b: &BookRow) -> String {
    let cover = if b.has_cover {
        format!("<img src=\"/cover/{}\" alt=\"Cover\">", b.id)
    } else {
        "<div class=\"nocover\">No Cover</div>".into()
    };
    let mut downloads = String::new();
    for f in &b.formats {
        downloads.push_str(&format!(
            "<a class=\"btn\" href=\"/download/{}/{}\">Download {} ({:.2} MB)</a> ",
            b.id,
            esc(&f.format),
            esc(&f.format),
            f.size as f64 / 1_048_576.0
        ));
    }
    if downloads.is_empty() {
        downloads.push_str("<span class=\"muted\">No formats available</span>");
    }
    let rating = library::format_rating(b.rating);
    let mut rows = String::new();
    for (k, v) in [
        ("Authors", b.author.as_str()),
        ("Series", b.series_display.as_str()),
        ("Rating", rating),
        ("Tags", b.tags.as_str()),
        ("Publisher", b.publisher.as_str()),
        ("Published", b.pubdate.as_str()),
        ("Added", b.timestamp.as_str()),
        ("ISBN", b.isbn.as_str()),
    ] {
        if !v.is_empty() {
            rows.push_str(&format!("<tr><th>{k}</th><td>{}</td></tr>", esc(v)));
        }
    }
    let comments = if b.comments_plain.is_empty() {
        String::new()
    } else {
        format!(
            "<div class=\"comments\">{}</div>",
            esc(&b.comments_plain).replace('\n', "<br>")
        )
    };
    format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{} — Leaf</title>
<style>
:root {{ color-scheme: light dark; --bg:#f6f6f7; --card:#fff; --ink:#171717; --muted:#666; --accent:#2c5791; --border:#ddd; }}
@media (prefers-color-scheme:dark) {{ :root {{ --bg:#1c1c1e; --card:#262629; --ink:#ededed; --muted:#aaa; --accent:#79bfff; --border:#3a3a3d; }} }}
body {{ margin:0; font:15px/1.5 "Segoe UI",system-ui,sans-serif; background:var(--bg); color:var(--ink); }}
.wrap {{ max-width:920px; margin:24px auto; padding:24px; background:var(--card); border:1px solid var(--border); border-radius:10px; }}
.back {{ color:var(--accent); text-decoration:none; display:inline-block; margin-bottom:16px; }}
.top {{ display:flex; gap:24px; flex-wrap:wrap; }}
.cover {{ width:240px; flex-shrink:0; }}
.cover img {{ width:100%; border-radius:6px; }}
.nocover {{ height:320px; background:var(--bg); display:flex; align-items:center; justify-content:center; color:var(--muted); border-radius:6px; }}
.meta {{ flex:1; min-width:260px; }}
h1 {{ margin:0 0 12px; font-size:24px; }}
table {{ border-collapse:collapse; width:100%; margin:12px 0; }}
th {{ text-align:left; color:var(--muted); padding:4px 12px 4px 0; width:100px; font-weight:600; vertical-align:top; }}
td {{ padding:4px 0; }}
.dl {{ margin:16px 0; display:flex; flex-wrap:wrap; gap:8px; }}
.btn {{ padding:8px 14px; border-radius:6px; background:var(--accent); color:#fff; text-decoration:none; font-weight:500; }}
.comments {{ margin-top:20px; padding-top:16px; border-top:1px solid var(--border); }}
.muted {{ color:var(--muted); }}
</style></head><body>
<div class="wrap">
  <a class="back" href="/">← Back to library</a>
  <div class="top">
    <div class="cover">{cover}</div>
    <div class="meta">
      <h1>{}</h1>
      <div class="dl">{downloads}</div>
      <table>{rows}</table>
    </div>
  </div>
  {comments}
</div>
</body></html>"#,
        esc(&b.title),
        esc(&b.title)
    )
}

fn render_opds(books: &[&BookRow], query: &str, page: usize) -> String {
    const PAGE_SIZE: usize = 200;
    let pages = books.len().div_ceil(PAGE_SIZE).max(1);
    let page = page.clamp(1, pages);
    let q = percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC);
    let link = |rel: &str, n: usize| {
        format!(
            r#"<link rel="{rel}" href="/opds?page={n}&amp;q={q}" type="application/atom+xml;profile=opds-catalog"/>"#
        )
    };
    let mut navigation = link("self", page);
    if page > 1 {
        navigation.push_str(&link("previous", page - 1));
    }
    if page < pages {
        navigation.push_str(&link("next", page + 1));
    }
    let mut entries = String::new();
    for b in books.iter().skip((page - 1) * PAGE_SIZE).take(PAGE_SIZE) {
        let mut links = String::new();
        if b.has_cover {
            links.push_str(&format!(
                "<link rel=\"http://opds-spec.org/image\" href=\"/cover/{}\" type=\"image/jpeg\"/>",
                b.id
            ));
            links.push_str(&format!(
                "<link rel=\"http://opds-spec.org/image/thumbnail\" href=\"/cover/{}\" type=\"image/jpeg\"/>",
                b.id
            ));
        }
        for f in &b.formats {
            links.push_str(&format!(
                "<link rel=\"http://opds-spec.org/acquisition\" href=\"/download/{}/{}\" type=\"{}\"/>",
                b.id,
                esc(&f.format),
                format_mime(&f.format)
            ));
        }
        let mut authors = String::new();
        for a in &b.authors_list {
            authors.push_str(&format!("<author><name>{}</name></author>", esc(a)));
        }
        let summary = if b.comments_plain.is_empty() {
            String::new()
        } else {
            format!(
                "<summary type=\"text\">{}</summary>",
                esc(&b.comments_plain)
            )
        };
        entries.push_str(&format!(
            "<entry><id>urn:leaf:book:{}</id><title>{}</title>{authors}{summary}{links}</entry>\n",
            b.id,
            esc(&b.title)
        ));
    }
    let subtitle = if query.is_empty() {
        format!("{} books", books.len())
    } else {
        format!("Search: {} ({} books)", esc(query), books.len())
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:opds="http://opds-spec.org/2010/catalog">
  <id>urn:leaf:opds:root</id>
  <title>Leaf Library</title>
  <subtitle>{subtitle}</subtitle>
  {navigation}
  <link rel="start" href="/opds" type="application/atom+xml;profile=opds-catalog"/>
  <link rel="search" href="/opds/search.xml" type="application/opensearchdescription+xml"/>
  {entries}
</feed>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_server_serves_html_opds_and_download() -> Result<()> {
        let dir = tempfile::tempdir()?;
        library::create_empty_library(dir.path())?;
        let src = dir.path().join("Sample.txt");
        std::fs::write(&src, "Hello from Leaf server!")?;
        let id = crate::editor::import_file(dir.path(), &src)?;

        let handle = start(dir.path().to_path_buf(), "127.0.0.1", 0)?;
        let addr = handle.addr.clone();

        let get = |path: &str| -> Result<String> {
            let mut s = TcpStream::connect(&addr)?;
            write!(
                s,
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            )?;
            let mut resp = String::new();
            s.read_to_string(&mut resp)?;
            Ok(resp)
        };

        let index = get("/")?;
        assert!(index.contains("200 OK") && index.contains("Sample"));

        let opds = get("/opds")?;
        assert!(
            opds.contains("200 OK") && opds.contains("urn:leaf:book:") && opds.contains("Sample")
        );

        let dl = get(&format!("/download/{id}/TXT"))?;
        assert!(dl.contains("200 OK") && dl.contains("Hello from Leaf server!"));

        let catalog = Catalog::new(dir.path().to_owned())?;
        let first = catalog.books()?;
        assert!(Arc::ptr_eq(&first, &catalog.books()?));
        let rows = vec![&first[0]; 201];
        let one = render_opds(&rows, "a & b", 1);
        assert_eq!(one.matches("<entry>").count(), 200);
        assert!(one.contains(r#"rel="next" href="/opds?page=2&amp;q=a%20%26%20b""#));
        let two = render_opds(&rows, "a & b", 2);
        assert_eq!(two.matches("<entry>").count(), 1);
        assert!(two.contains(r#"rel="previous""#) && !two.contains(r#"rel="next""#));
        crate::editor::add_empty_book(dir.path(), "Another", "Jane Doe")?;
        assert_eq!(catalog.books()?.len(), 2);
        assert!(get("/opds")?.contains("Another"));
        handle.stop();
        Ok(())
    }
}
