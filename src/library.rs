use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::path::{Component, Path, PathBuf};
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
pub fn root() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("LEAF_LIBRARY") {
        return Ok(p.into());
    }
    let config = PathBuf::from(std::env::var_os("APPDATA").context("Missing APPDATA")?)
        .join("calibre/global.py.json");
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(config)?)?;
    Ok(json["library_path"]
        .as_str()
        .context("Set LEAF_LIBRARY to your Calibre library folder")?
        .into())
}
pub fn load() -> Result<Vec<Row>> {
    load_from(&root()?)
}
pub fn load_from(root: &Path) -> Result<Vec<Row>> {
    crate::editor::recover(root)?;
    let db =
        Connection::open_with_flags(root.join("metadata.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut templates = crate::editor::composite::Templates::load(&db)?;
    let mut custom = std::collections::HashMap::<i64, String>::new();
    let mut definitions=db.prepare("SELECT id,normalized FROM custom_columns WHERE NOT mark_for_delete AND datatype!='composite'")?;
    for item in definitions.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))? {
        let (n, normalized) = item?;
        let sql = if normalized {
            format!(
                "SELECT l.book,CAST(c.value AS TEXT) FROM books_custom_column_{n}_link l JOIN custom_column_{n} c ON c.id=l.value"
            )
        } else {
            format!("SELECT book,CAST(value AS TEXT) FROM custom_column_{n} WHERE book IS NOT NULL")
        };
        let mut values = db.prepare(&sql)?;
        let mut rows = values.query([])?;
        while let Some(row) = rows.next()? {
            let terms = custom.entry(row.get(0)?).or_default();
            terms.push(' ');
            terms.push_str(row.get_ref(1)?.as_str()?);
        }
    }
    let mut stmt = db.prepare(
        "SELECT b.id,b.title,coalesce(b.author_sort,''),d.format,d.uncompressed_size,b.path,d.name,
            coalesce((SELECT group_concat(a.name,' & ') FROM books_authors_link l JOIN authors a ON a.id=l.author WHERE l.book=b.id),''),
            coalesce((SELECT group_concat(t.name,', ') FROM books_tags_link l JOIN tags t ON t.id=l.tag WHERE l.book=b.id),''),
            coalesce((SELECT p.name FROM books_publishers_link l JOIN publishers p ON p.id=l.publisher WHERE l.book=b.id),''),
            coalesce((SELECT s.name FROM books_series_link l JOIN series s ON s.id=l.series WHERE l.book=b.id),''),
            coalesce((SELECT group_concat(val,' ') FROM identifiers WHERE book=b.id),'')
         FROM books b JOIN data d ON b.id=d.book
         WHERE d.format NOT LIKE 'ORIGINAL_%' ORDER BY b.id DESC,d.format"
    )?;
    let mut rows = stmt.query([])?;
    let mut books = vec![];
    let mut calculated = String::new();
    while let Some(r) = rows.next()? {
        let title: String = r.get(1)?;
        let author: String = r.get(2)?;
        let format: String = r.get(3)?;
        let dir: String = r.get(5)?;
        let file = format!("{}.{}", r.get::<_, String>(6)?, format.to_lowercase());
        if Path::new(&dir)
            .components()
            .chain(Path::new(&file).components())
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            continue;
        }
        let path = root.join(dir).join(file);
        let mut terms = format!("{title} {author} {format}");
        for column in 7..=11 {
            terms.push(' ');
            terms.push_str(&r.get::<_, String>(column)?);
        }
        if let Some(extra) = custom.get(&r.get::<_, i64>(0)?) {
            terms.push_str(extra);
        }
        let id = r.get(0)?;
        if books.last().is_none_or(|row: &Row| row.id != id) {
            calculated.clear();
            for (_, value) in templates.evaluate(&db, id)? {
                if let Ok(text) = value {
                    calculated.push(' ');
                    calculated.push_str(&text);
                }
            }
        }
        terms.push_str(&calculated);
        let search = terms.to_lowercase();
        books.push(Row {
            id: r.get(0)?,
            title,
            author: match r.get::<_, String>(7)? {
                s if s.is_empty() => author,
                s => s.replace('|', ","),
            },
            tags: r.get(8)?,
            series: r.get(10)?,
            publisher: r.get(9)?,

            format,
            size: r.get(4)?,
            path,
            search,
        })
    }
    Ok(books)
}
