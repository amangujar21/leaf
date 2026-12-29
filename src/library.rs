use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Component, Path, PathBuf},
};

#[allow(dead_code)]
pub struct Row {
    pub id: i64,
    pub title: String,
    pub author: String,
    pub format: String,
    pub tags: String,
    pub series: String,
    pub publisher: String,
    pub size: i64,
    pub path: PathBuf,
    pub search: String,
}

#[derive(Clone, Debug)]
pub struct FormatFile {
    pub format: String,
    pub size: i64,
    pub path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct BookRow {
    pub id: i64,
    pub title: String,
    pub title_sort: String,
    pub author: String,
    pub author_sort: String,
    pub authors_list: Vec<String>,
    pub timestamp: String,
    pub pubdate: String,
    pub size: i64,
    pub rating: i64,
    pub tags: String,
    pub tags_list: Vec<String>,
    pub series: String,
    pub series_index: f64,
    pub series_display: String,
    pub publisher: String,
    pub formats: Vec<FormatFile>,
    pub formats_display: String,
    pub isbn: String,
    pub identifiers: Vec<(String, String)>,
    pub comments_plain: String,
    pub has_cover: bool,
    pub dir: PathBuf,
    pub custom: HashMap<String, String>,
    pub search: String,
}

impl BookRow {
    pub fn primary_path(&self) -> Option<&Path> {
        const PREF: &[&str] = &[
            "EPUB", "AZW3", "MOBI", "PDF", "CBZ", "DOCX", "ODT", "FB2", "HTML", "TXT",
        ];
        for wanted in PREF {
            if let Some(f) = self.formats.iter().find(|f| f.format.eq_ignore_ascii_case(wanted)) {
                return Some(&f.path);
            }
        }
        self.formats.first().map(|f| f.path.as_path())
    }

    pub fn cover_path(&self) -> PathBuf {
        self.dir.join("cover.jpg")
    }
}

pub fn format_rating(rating: i64) -> &'static str {
    match (rating.clamp(0, 10) + 1) / 2 {
        0 => "",
        1 => "★",
        2 => "★★",
        3 => "★★★",
        4 => "★★★★",
        _ => "★★★★★",
    }
}

pub fn format_series(series: &str, index: f64) -> String {
    if series.is_empty() {
        return String::new();
    }
    if (index - index.round()).abs() < 1e-6 {
        format!("{series} [{}]", index.round() as i64)
    } else {
        let s = format!("{index:.2}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        format!("{series} [{trimmed}]")
    }
}

pub fn short_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 10 && trimmed.as_bytes()[4] == b'-' && trimmed.as_bytes()[7] == b'-' {
        let date = &trimmed[..10];
        if date.starts_with("0101-") || date.starts_with("0001-") {
            return String::new();
        }
        return date.to_string();
    }
    String::new()
}

pub fn strip_html(html: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag_name = String::new();
    let mut reading_name = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                reading_name = true;
                tag_name.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                reading_name = false;
                let t = tag_name.trim_start_matches('/').to_ascii_lowercase();
                if matches!(t.as_str(), "p" | "br" | "div" | "li" | "h1" | "h2" | "h3" | "h4") {
                    if !out.ends_with('\n') && !out.is_empty() {
                        out.push('\n');
                    }
                }
            }
            _ if in_tag => {
                if reading_name {
                    if ch.is_whitespace() {
                        reading_name = false;
                    } else {
                        tag_name.push(ch);
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    let mut clean = String::with_capacity(decoded.len());
    let mut prev_nl = 0usize;
    for line in decoded.lines() {
        let line = line.trim();
        if line.is_empty() {
            if !clean.is_empty() && prev_nl < 1 {
                clean.push('\n');
                prev_nl += 1;
            }
        } else {
            if !clean.is_empty() && !clean.ends_with('\n') {
                clean.push('\n');
            }
            clean.push_str(line);
            prev_nl = 0;
        }
    }
    clean.trim().to_string()
}

fn leaf_libraries_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Leaf/libraries.json"))
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct LibraryConfig {
    active: Option<PathBuf>,
    recent: Vec<PathBuf>,
}

fn load_config() -> LibraryConfig {
    leaf_libraries_file()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_config(cfg: &LibraryConfig) -> Result<()> {
    let Some(path) = leaf_libraries_file() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(cfg)?)?;
    Ok(())
}

pub fn set_active_library(root: &Path) -> Result<()> {
    ensure!(
        root.join("metadata.db").is_file(),
        "No metadata.db found in {}",
        root.display()
    );
    let mut cfg = load_config();
    let canonical = root.to_path_buf();
    cfg.active = Some(canonical.clone());
    let canonical_lc = canonical.to_string_lossy().to_ascii_lowercase();
    cfg.recent
        .retain(|p| p.to_string_lossy().to_ascii_lowercase() != canonical_lc);
    cfg.recent.insert(0, canonical);
    cfg.recent.truncate(12);
    save_config(&cfg)
}

pub fn known_libraries() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push = |p: PathBuf| {
        if p.join("metadata.db").is_file() {
            let key = p.to_string_lossy().to_ascii_lowercase();
            if seen.insert(key) {
                out.push(p);
            }
        }
    };
    if let Some(p) = std::env::var_os("LEAF_LIBRARY") {
        push(p.into());
    }
    let cfg = load_config();
    if let Some(a) = cfg.active {
        push(a);
    }
    for r in cfg.recent {
        push(r);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let calibre = PathBuf::from(appdata).join("calibre");
        if let Ok(bytes) = std::fs::read(calibre.join("global.py.json"))
            && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(p) = json["library_path"].as_str()
        {
            push(PathBuf::from(p));
        }
        if let Ok(bytes) = std::fs::read(calibre.join("gui.json"))
            && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(map) = json["library_usage_stats"].as_object()
        {
            for k in map.keys() {
                push(PathBuf::from(k));
            }
        }
    }
    out
}

pub fn root() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("LEAF_LIBRARY") {
        return Ok(p.into());
    }
    let cfg = load_config();
    if let Some(active) = cfg.active
        && active.join("metadata.db").is_file()
    {
        return Ok(active);
    }
    let config = PathBuf::from(std::env::var_os("APPDATA").context("Missing APPDATA")?)
        .join("calibre/global.py.json");
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(config)?)?;
    Ok(json["library_path"]
        .as_str()
        .context("Set LEAF_LIBRARY to your Calibre library folder")?
        .into())
}

pub fn create_empty_library(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let db_path = dir.join("metadata.db");
    ensure!(
        !db_path.exists(),
        "A library already exists at {}",
        dir.display()
    );
    let db = Connection::open(&db_path)?;
    db.execute_batch(
        "
        PRAGMA user_version = 27;
        CREATE TABLE books(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL DEFAULT 'Unknown' COLLATE NOCASE,
            sort TEXT COLLATE NOCASE,
            timestamp TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            pubdate TIMESTAMP DEFAULT CURRENT_TIMESTAMP,
            series_index REAL NOT NULL DEFAULT 1.0,
            author_sort TEXT COLLATE NOCASE,
            isbn TEXT DEFAULT '' COLLATE NOCASE,
            lccn TEXT DEFAULT '' COLLATE NOCASE,
            path TEXT NOT NULL DEFAULT '',
            flags INTEGER NOT NULL DEFAULT 1,
            uuid TEXT,
            has_cover BOOL DEFAULT 0,
            last_modified TIMESTAMP NOT NULL DEFAULT '2000-01-01 00:00:00+00:00'
        );
        CREATE TABLE authors(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL COLLATE NOCASE,
            sort TEXT COLLATE NOCASE,
            link TEXT NOT NULL DEFAULT '',
            UNIQUE(name)
        );
        CREATE TABLE books_authors_link(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            author INTEGER NOT NULL,
            UNIQUE(book, author)
        );
        CREATE TABLE tags(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL COLLATE NOCASE,
            UNIQUE(name)
        );
        CREATE TABLE books_tags_link(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            tag INTEGER NOT NULL,
            UNIQUE(book, tag)
        );
        CREATE TABLE publishers(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL COLLATE NOCASE,
            sort TEXT COLLATE NOCASE,
            UNIQUE(name)
        );
        CREATE TABLE books_publishers_link(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            publisher INTEGER NOT NULL,
            UNIQUE(book, publisher)
        );
        CREATE TABLE series(
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL COLLATE NOCASE,
            sort TEXT COLLATE NOCASE,
            UNIQUE(name)
        );
        CREATE TABLE books_series_link(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            series INTEGER NOT NULL,
            UNIQUE(book, series)
        );
        CREATE TABLE ratings(
            id INTEGER PRIMARY KEY,
            rating INTEGER CHECK(rating > -1 AND rating < 11),
            UNIQUE(rating)
        );
        CREATE TABLE books_ratings_link(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            rating INTEGER NOT NULL,
            UNIQUE(book, rating)
        );
        CREATE TABLE comments(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            text TEXT NOT NULL COLLATE NOCASE,
            UNIQUE(book)
        );
        CREATE TABLE identifiers(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            type TEXT NOT NULL DEFAULT 'isbn' COLLATE NOCASE,
            val TEXT NOT NULL COLLATE NOCASE,
            UNIQUE(book, type)
        );
        CREATE TABLE data(
            id INTEGER PRIMARY KEY,
            book INTEGER NOT NULL,
            format TEXT NOT NULL COLLATE NOCASE,
            uncompressed_size INTEGER NOT NULL,
            name TEXT NOT NULL,
            UNIQUE(book, format)
        );
        CREATE TABLE custom_columns(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            label TEXT NOT NULL,
            name TEXT NOT NULL,
            datatype TEXT NOT NULL,
            mark_for_delete BOOL DEFAULT 0 NOT NULL,
            editable BOOL DEFAULT 1 NOT NULL,
            display TEXT DEFAULT '{}' NOT NULL,
            is_multiple BOOL DEFAULT 0 NOT NULL,
            normalized BOOL NOT NULL,
            UNIQUE(label)
        );
        CREATE TABLE metadata_dirtied(id INTEGER PRIMARY KEY, book INTEGER NOT NULL, UNIQUE(book));
        CREATE TABLE annotations_dirtied(id INTEGER PRIMARY KEY, book INTEGER NOT NULL, UNIQUE(book));
        CREATE TABLE library_id(id INTEGER PRIMARY KEY, uuid TEXT NOT NULL, UNIQUE(uuid));
        CREATE TABLE preferences(id INTEGER PRIMARY KEY, key TEXT NOT NULL, val TEXT NOT NULL, UNIQUE(key));
        CREATE TRIGGER books_delete_trg AFTER DELETE ON books BEGIN
            DELETE FROM books_authors_link WHERE book=OLD.id;
            DELETE FROM books_publishers_link WHERE book=OLD.id;
            DELETE FROM books_ratings_link WHERE book=OLD.id;
            DELETE FROM books_series_link WHERE book=OLD.id;
            DELETE FROM books_tags_link WHERE book=OLD.id;
            DELETE FROM data WHERE book=OLD.id;
            DELETE FROM comments WHERE book=OLD.id;
            DELETE FROM identifiers WHERE book=OLD.id;
        END;
        ",
    )?;
    db.execute(
        "INSERT INTO library_id(uuid) VALUES(?)",
        [uuid::Uuid::new_v4().to_string()],
    )?;
    Ok(())
}

#[derive(Debug, Default)]
pub struct LibraryCheck {
    pub integrity_ok: bool,
    pub total_books: usize,
    pub missing_formats: Vec<String>,
    pub missing_covers: Vec<String>,
    pub missing_folders: Vec<String>,
}

impl LibraryCheck {
    pub fn summary(&self) -> String {
        let mut lines = vec![format!(
            "Checked {} books.\nDatabase integrity: {}",
            self.total_books,
            if self.integrity_ok { "OK" } else { "FAILED" }
        )];
        if self.missing_folders.is_empty()
            && self.missing_formats.is_empty()
            && self.missing_covers.is_empty()
        {
            lines.push("No missing folders, formats or covers found.".into());
        } else {
            if !self.missing_folders.is_empty() {
                lines.push(format!(
                    "\nMissing book folders ({}):\n  {}",
                    self.missing_folders.len(),
                    self.missing_folders
                        .iter()
                        .take(15)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n  ")
                ));
            }
            if !self.missing_formats.is_empty() {
                lines.push(format!(
                    "\nMissing format files ({}):\n  {}",
                    self.missing_formats.len(),
                    self.missing_formats
                        .iter()
                        .take(15)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n  ")
                ));
            }
            if !self.missing_covers.is_empty() {
                lines.push(format!(
                    "\nMissing cover.jpg ({}):\n  {}",
                    self.missing_covers.len(),
                    self.missing_covers
                        .iter()
                        .take(15)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n  ")
                ));
            }
        }
        lines.join("\n")
    }
}

pub fn check_library(root: &Path) -> Result<LibraryCheck> {
    let db =
        Connection::open_with_flags(root.join("metadata.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    let books = load_books_from(root)?;
    let mut report = LibraryCheck {
        integrity_ok: integrity.eq_ignore_ascii_case("ok"),
        total_books: books.len(),
        ..Default::default()
    };
    for b in &books {
        if !b.dir.is_dir() {
            report
                .missing_folders
                .push(format!("#{} {} ({})", b.id, b.title, b.dir.display()));
            continue;
        }
        for f in &b.formats {
            if !f.path.is_file() {
                report.missing_formats.push(format!(
                    "#{} {} [{}]",
                    b.id, b.title, f.format
                ));
            }
        }
        if b.has_cover && !b.cover_path().is_file() {
            report.missing_covers.push(format!("#{} {}", b.id, b.title));
        }
    }
    Ok(report)
}

fn has_column(db: &Connection, table: &str, col: &str) -> bool {
    let Ok(mut stmt) = db.prepare(&format!("PRAGMA table_info({table})")) else {
        return false;
    };
    stmt.query_map([], |r| r.get::<_, String>(1))
        .ok()
        .map(|rows| rows.flatten().any(|c| c.eq_ignore_ascii_case(col)))
        .unwrap_or(false)
}

fn is_safe_rel(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

pub fn load_books_from(root: &Path) -> Result<Vec<BookRow>> {
    crate::editor::recover(root)?;
    let db =
        Connection::open_with_flags(root.join("metadata.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut templates = crate::editor::composite::Templates::load(&db)?;

    // Stored custom columns keyed by book -> (label -> combined value)
    let mut custom_by_book: HashMap<i64, HashMap<String, String>> = HashMap::new();
    let mut definitions = db.prepare(
        "SELECT id,label,normalized FROM custom_columns WHERE NOT mark_for_delete AND datatype!='composite'",
    )?;
    for item in definitions.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?))
    })? {
        let (n, label, normalized) = item?;
        let key = format!("#{}", label.to_ascii_lowercase());
        let sql = if normalized {
            format!(
                "SELECT l.book,CAST(c.value AS TEXT) FROM books_custom_column_{n}_link l JOIN custom_column_{n} c ON c.id=l.value"
            )
        } else {
            format!("SELECT book,CAST(value AS TEXT) FROM custom_column_{n} WHERE book IS NOT NULL")
        };
        if let Ok(mut values) = db.prepare(&sql)
            && let Ok(mut rows) = values.query([])
        {
            while let Ok(Some(row)) = rows.next() {
                if let (Ok(book_id), Ok(val)) = (
                    row.get::<_, i64>(0),
                    row.get_ref(1).and_then(|v| Ok(v.as_str()?)),
                ) {
                    let entry = custom_by_book
                        .entry(book_id)
                        .or_default()
                        .entry(key.clone())
                        .or_default();
                    if !entry.is_empty() {
                        entry.push_str(", ");
                    }
                    entry.push_str(val);
                }
            }
        }
    }

    // Formats grouped by book
    let mut formats_by_book: HashMap<i64, Vec<(String, i64, String)>> = HashMap::new();
    {
        let mut fstmt = db.prepare(
            "SELECT book,format,uncompressed_size,name FROM data WHERE format NOT LIKE 'ORIGINAL_%' ORDER BY format",
        )?;
        let mut frows = fstmt.query([])?;
        while let Some(r) = frows.next()? {
            formats_by_book.entry(r.get(0)?).or_default().push((
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
            ));
        }
    }

    // Identifiers grouped by book
    let mut idents_by_book: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    {
        let mut istmt = db.prepare("SELECT book,type,val FROM identifiers ORDER BY type")?;
        let mut irows = istmt.query([])?;
        while let Some(r) = irows.next()? {
            idents_by_book
                .entry(r.get(0)?)
                .or_default()
                .push((r.get(1)?, r.get(2)?));
        }
    }

    let ts_col = if has_column(&db, "books", "timestamp") {
        "coalesce(b.timestamp, b.last_modified, '')"
    } else {
        "coalesce(b.last_modified, '')"
    };
    let sql = format!(
        "SELECT b.id, b.title, coalesce(b.sort, b.title), coalesce(b.author_sort,''),
                {ts_col}, coalesce(b.pubdate,''), coalesce(b.series_index, 1.0),
                coalesce(b.path,''), coalesce(b.has_cover, 0),
                coalesce((SELECT group_concat(a.name,' & ') FROM books_authors_link l JOIN authors a ON a.id=l.author WHERE l.book=b.id),''),
                coalesce((SELECT group_concat(t.name,', ') FROM books_tags_link l JOIN tags t ON t.id=l.tag WHERE l.book=b.id),''),
                coalesce((SELECT p.name FROM books_publishers_link l JOIN publishers p ON p.id=l.publisher WHERE l.book=b.id),''),
                coalesce((SELECT s.name FROM books_series_link l JOIN series s ON s.id=l.series WHERE l.book=b.id),''),
                coalesce((SELECT r.rating FROM books_ratings_link l JOIN ratings r ON r.id=l.rating WHERE l.book=b.id), 0),
                coalesce((SELECT c.text FROM comments c WHERE c.book=b.id), '')
         FROM books b
         ORDER BY b.id DESC"
    );
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut books = Vec::new();
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let title: String = r.get(1)?;
        let title_sort: String = r.get(2)?;
        let author_sort: String = r.get(3)?;
        let timestamp = short_date(&r.get::<_, String>(4)?);
        let pubdate = short_date(&r.get::<_, String>(5)?);
        let series_index: f64 = r.get(6)?;
        let rel_dir: String = r.get(7)?;
        let has_cover: bool = r.get::<_, i64>(8)? != 0;
        let raw_authors: String = r.get(9)?;
        let author = if raw_authors.is_empty() {
            author_sort.clone()
        } else {
            raw_authors.replace('|', ",")
        };
        let authors_list: Vec<String> = author
            .split(" & ")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        let tags: String = r.get(10)?;
        let tags_list: Vec<String> = tags
            .split(", ")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        let publisher: String = r.get(11)?;
        let series: String = r.get(12)?;
        let series_display = format_series(&series, series_index);
        let rating: i64 = r.get(13)?;
        let comments: String = r.get(14)?;
        let comments_plain = strip_html(&comments);

        let dir = if is_safe_rel(&rel_dir) {
            root.join(&rel_dir)
        } else {
            root.to_path_buf()
        };

        let mut formats = Vec::new();
        let mut max_size = 0i64;
        if is_safe_rel(&rel_dir)
            && let Some(flist) = formats_by_book.remove(&id)
        {
            for (fmt, sz, name) in flist {
                let file = format!("{name}.{}", fmt.to_ascii_lowercase());
                if is_safe_rel(&file) {
                    max_size = max_size.max(sz);
                    formats.push(FormatFile {
                        format: fmt,
                        size: sz,
                        path: dir.join(file),
                    });
                }
            }
        }
        let formats_display = formats
            .iter()
            .map(|f| f.format.as_str())
            .collect::<Vec<_>>()
            .join(", ");

        let identifiers = idents_by_book.remove(&id).unwrap_or_default();
        let isbn = identifiers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("isbn"))
            .map(|(_, v)| v.clone())
            .unwrap_or_default();

        let mut custom = custom_by_book.remove(&id).unwrap_or_default();
        for (label, value) in templates.evaluate(&db, id)? {
            if let Ok(text) = value {
                custom.insert(format!("#{}", label.to_ascii_lowercase()), text);
            }
        }

        let mut terms = format!(
            "{title} {author} {author_sort} {formats_display} {tags} {publisher} {series} {comments_plain}"
        );
        for (k, v) in &identifiers {
            terms.push(' ');
            terms.push_str(k);
            terms.push(':');
            terms.push_str(v);
        }
        for v in custom.values() {
            terms.push(' ');
            terms.push_str(v);
        }
        let search = terms.to_lowercase();

        books.push(BookRow {
            id,
            title,
            title_sort,
            author,
            author_sort,
            authors_list,
            timestamp,
            pubdate,
            size: max_size,
            rating,
            tags,
            tags_list,
            series,
            series_index,
            series_display,
            publisher,
            formats,
            formats_display,
            isbn,
            identifiers,
            comments_plain,
            has_cover,
            dir,
            custom,
            search,
        });
    }
    Ok(books)
}

pub fn load() -> Result<Vec<Row>> {
    load_from(&root()?)
}

pub fn load_from(root: &Path) -> Result<Vec<Row>> {
    let books = load_books_from(root)?;
    let mut rows = Vec::new();
    for b in books {
        for f in b.formats {
            rows.push(Row {
                id: b.id,
                title: b.title.clone(),
                author: b.author.clone(),
                format: f.format,
                tags: b.tags.clone(),
                series: b.series.clone(),
                publisher: b.publisher.clone(),
                size: f.size,
                path: f.path,
                search: b.search.clone(),
            });
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_library_empty_book_attach_and_check() -> Result<()> {
        let dir = tempfile::tempdir()?;
        create_empty_library(dir.path())?;
        let id = crate::editor::add_empty_book(dir.path(), "Dune", "Frank Herbert")?;
        let books = load_books_from(dir.path())?;
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].id, id);
        assert_eq!(books[0].title, "Dune");
        assert!(books[0].formats.is_empty());

        let txt = dir.path().join("dune.txt");
        std::fs::write(&txt, "Fear is the mind-killer.")?;
        crate::editor::attach_format(dir.path(), id, &txt)?;

        let epub = dir.path().join("dune.epub");
        crate::convert::convert(&txt, &epub)?;
        crate::editor::attach_format(dir.path(), id, &epub)?;

        // One row per book with both formats
        let books = load_books_from(dir.path())?;
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].formats.len(), 2);
        assert_eq!(books[0].formats_display, "EPUB, TXT");

        let check = check_library(dir.path())?;
        assert!(check.integrity_ok);
        assert!(check.missing_formats.is_empty());
        assert!(check.missing_folders.is_empty());

        // Deleting a format file on disk is caught by check_library
        std::fs::remove_file(&books[0].formats[0].path)?;
        let check = check_library(dir.path())?;
        assert_eq!(check.missing_formats.len(), 1);
        Ok(())
    }
}
