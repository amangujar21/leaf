pub(crate) mod composite;
mod formats;
mod recovery;
pub(crate) use recovery::recover;
mod custom;
mod files;
use anyhow::{Context, Result, ensure};
use eframe::egui;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, functions::FunctionFlags, params};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Default, PartialEq)]
struct Metadata {
    title: String,
    authors: String,
    author_sort: String,
    tags: String,
    publisher: String,
    series: String,
    index: String,
    rating: i64,
    isbn: String,
    comments: String,
}

// Only these fixed schema names are interpolated into SQL.
const AUTHORS: (&str, &str) = ("authors", "author");
const TAGS: (&str, &str) = ("tags", "tag");
const SERIES: (&str, &str) = ("series", "series");
const PUBLISHERS: (&str, &str) = ("publishers", "publisher");
fn names(db: &Connection, id: i64, (table, key): (&str, &str)) -> Result<Vec<String>> {
    let mut stmt=db.prepare_cached(&format!("SELECT t.name FROM books_{table}_link l JOIN {table} t ON t.id=l.{key} WHERE l.book=? ORDER BY l.id"))?;
    Ok(stmt
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
fn read(db: &Connection, id: i64) -> Result<Metadata> {
    let mut m=db.prepare_cached("SELECT title,coalesce(author_sort,''),series_index,
    coalesce((SELECT r.rating FROM ratings r JOIN books_ratings_link l ON r.id=l.rating WHERE l.book=b.id),0),
    coalesce((SELECT val FROM identifiers WHERE book=b.id AND type='isbn'),''),
    coalesce((SELECT text FROM comments WHERE book=b.id),'') FROM books b WHERE id=?")?.query_row([id],|r|Ok(Metadata{
        title:r.get(0)?,author_sort:r.get(1)?,index:r.get::<_,f64>(2)?.to_string(),rating:r.get(3)?,isbn:r.get(4)?,comments:r.get(5)?,..Default::default()
    }))?;
    m.authors = names(db, id, AUTHORS)?.join(" & ").replace('|', ",");
    m.tags = names(db, id, TAGS)?.join(", ");
    m.publisher = names(db, id, PUBLISHERS)?.join("");
    m.series = names(db, id, SERIES)?.join("");
    Ok(m)
}
fn link(db: &Connection, id: i64, (table, key): (&str, &str), values: &[String]) -> Result<()> {
    db.execute(
        &format!("DELETE FROM books_{table}_link WHERE book=?"),
        [id],
    )?;
    for value in values {
        let (cols, args) = if table == "authors" || table == "publishers" {
            ("name,sort", "?1,?1")
        } else {
            ("name", "?1")
        };
        db.execute(
            &format!("INSERT INTO {table}({cols}) VALUES({args}) ON CONFLICT(name) DO NOTHING"),
            [value],
        )?;
        db.execute(&format!("INSERT INTO books_{table}_link(book,{key}) SELECT ?,id FROM {table} WHERE name=? ON CONFLICT DO NOTHING"),params![id,value])?;
    }
    Ok(())
}
fn title_sort(title: &str) -> String {
    if let Some((first, rest)) = title.split_once(' ')
        && matches!(first.to_ascii_lowercase().as_str(), "a" | "an" | "the")
    {
        return format!("{rest}, {first}");
    }
    title.into()
}
fn connect(root: &Path) -> Result<Connection> {
    let db =
        Connection::open_with_flags(root.join("metadata.db"), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("PRAGMA recursive_triggers=OFF")?;
    db.create_scalar_function("title_sort", 1, FunctionFlags::SQLITE_UTF8, |ctx| {
        Ok(title_sort(&ctx.get::<String>(0)?))
    })?;
    db.create_scalar_function("uuid4", 0, FunctionFlags::SQLITE_UTF8, |_| {
        Ok(uuid::Uuid::new_v4().to_string())
    })?;
    Ok(db)
}
fn version(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA data_version", [], |r| r.get(0))?)
}

struct Editor {
    ids: Vec<i64>,
    apply: [bool; 10],
    tags_mode: usize,
    columns: Vec<custom::Column>,
    new_column: custom::NewColumn,
    cover: files::Cover,
    calculated: Vec<(String, Result<String>)>,
    formats: Vec<String>,
    removing: Vec<String>,
    confirm: bool,
    titles: Vec<String>,
    db: Connection,
    root: PathBuf,
    version: i64,
    id: Option<i64>,
    original: Metadata,
    fields: Metadata,
    source: Option<PathBuf>,
    error: String,
    saved: bool,
}
impl Editor {
    #[cfg(test)]
    fn new(root: PathBuf, id: Option<i64>, source: Option<PathBuf>) -> Result<Self> {
        Self::open(root, id.into_iter().collect(), source)
    }
    fn open(root: PathBuf, mut ids: Vec<i64>, source: Option<PathBuf>) -> Result<Self> {
        ids.sort_unstable();
        ids.dedup();
        let id = ids.first().copied();
        recover(&root)?;
        let db = connect(&root)?;
        let version = version(&db)?;
        let original = if let Some(id) = id {
            read(&db, id)?
        } else {
            Metadata::default()
        };
        let mut columns = custom::definitions(&db)?;
        if ids.len() == 1 {
            for c in &mut columns {
                c.load(&db, ids[0])?;
            }
        }
        let titles = ids
            .iter()
            .map(|id| {
                db.query_row("SELECT title FROM books WHERE id=?", [id], |r| {
                    Ok(format!("{id}   {}", r.get::<_, String>(0)?))
                })
            })
            .collect::<rusqlite::Result<_>>()?;
        let mut fields = if ids.len() > 1 {
            Metadata::default()
        } else {
            original.clone()
        };
        if id.is_none() {
            fields.title = source
                .as_deref()
                .and_then(Path::file_stem)
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Unknown".into());
            fields.authors = "Unknown".into();
            fields.index = "1".into();
            if let Some(path) = source.as_ref()
                && crate::ext(path) == "epub"
                && let Ok(book) = crate::book::Book::open(path)
            {
                if !book.title.trim().is_empty() && book.title != "Untitled" {
                    fields.title = book.title;
                }
                if !book.authors.is_empty() {
                    fields.authors = book.authors;
                }
            }
        }

        Ok(Self {
            columns,
            new_column: Default::default(),
            titles,
            apply: [false; 10],
            tags_mode: 0,
            calculated: if let [key] = ids.as_slice() {
                composite::Templates::load(&db)?.evaluate(&db, *key)?
            } else {
                vec![]
            },
            formats: if let [key] = ids.as_slice() {
                formats::list(&db, *key)?
            } else {
                vec![]
            },
            ids,
            removing: vec![],
            confirm: false,
            cover: Default::default(),
            db,
            root,
            version,
            id,
            original,
            fields,
            source,
            error: String::new(),
            saved: false,
        })
    }
    fn save(&mut self) -> Result<i64> {
        let bulk = self.ids.len() > 1;
        let custom_changed =
            |c: &custom::Column| if bulk { c.apply } else { c.value != c.original };
        if self.removing.is_empty()
            && !self.new_column.enabled
            && self.cover.change.is_none()
            && !self.columns.iter().any(custom_changed)
            && self.source.is_none()
        {
            if bulk {
                ensure!(
                    self.apply.contains(&true),
                    "Check at least one field to apply."
                );
            } else if self.fields == self.original {
                return self.id.context("Choose a book");
            }
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        recovery::recover_locked(&self.root, &tx)?;
        ensure!(
            version(&tx)? == self.version,
            "The library changed. Close this editor and reopen the book."
        );
        // Take the snapshot before a large write can spill pages and lock out readers.
        let backup = files::snapshot(&self.root)?;
        let mut files = recovery::Changes::new(&self.root)?;
        let new_column = self.new_column.create(&tx)?;
        let mut id = 0;
        for current in self
            .ids
            .iter()
            .copied()
            .map(Some)
            .chain(self.id.is_none().then_some(None))
        {
            let old = if let Some(key) = current {
                read(&tx, key)?
            } else {
                Metadata::default()
            };
            let fields = if bulk {
                self.fields.merge(&old, self.apply, self.tags_mode)
            } else {
                self.fields.clone()
            };
            id = write_metadata(&tx, current, &fields, &old)?;
            for c in self
                .columns
                .iter()
                .filter(|c| custom_changed(c))
                .chain(new_column.iter())
            {
                c.write(&tx, id).with_context(|| c.name.clone())?;
            }
        }
        let mut pending = None;
        let mut import_dir = None;
        if self.id.is_none() && self.source.is_none() {
            let root = self.root.canonicalize()?;
            let parent = root.join("Leaf");
            fs::create_dir_all(&parent)?;
            ensure!(
                parent.canonicalize()?.starts_with(&root),
                "Unsafe import folder"
            );
            let temp = tempfile::Builder::new()
                .prefix("Book - ")
                .suffix(&format!(" ({id})"))
                .tempdir_in(parent)?;
            let dir = format!(
                "Leaf/{}",
                temp.path()
                    .file_name()
                    .context("Missing folder")?
                    .to_string_lossy()
            );
            import_dir = Some(temp);
            tx.execute("UPDATE books SET path=? WHERE id=?", params![dir, id])?;
        }
        if let Some(src) = &self.source {
            let fmt = crate::ext(src);
            ensure!(
                !fmt.is_empty()
                    && fmt.len() <= 16
                    && fmt.bytes().all(|b| b.is_ascii_alphanumeric())
                    && !matches!(fmt.as_str(), "opf" | "db" | "exe" | "bat" | "cmd" | "lnk"),
                "Choose a book with a valid format extension."
            );
            let root = self.root.canonicalize()?;
            let folder = if self.id.is_none() {
                let parent = root.join("Leaf");
                fs::create_dir_all(&parent)?;
                ensure!(
                    parent.canonicalize()?.starts_with(&root),
                    "Unsafe import folder"
                );
                let temp = tempfile::Builder::new()
                    .prefix("Book - ")
                    .suffix(&format!(" ({id})"))
                    .tempdir_in(parent)?;
                let folder = temp.path().to_owned();
                let dir = format!(
                    "Leaf/{}",
                    folder
                        .file_name()
                        .context("Missing folder")?
                        .to_string_lossy()
                );
                import_dir = Some(temp);
                tx.execute("UPDATE books SET path=? WHERE id=?", params![dir, id])?;
                folder
            } else {
                let dir: String =
                    tx.query_row("SELECT path FROM books WHERE id=?", [id], |r| r.get(0))?;
                ensure!(
                    !dir.is_empty()
                        && Path::new(&dir)
                            .components()
                            .all(|c| matches!(c, std::path::Component::Normal(_))),
                    "Invalid library folder"
                );
                root.join(dir)
            };
            let folder = folder.canonicalize()?;
            ensure!(
                folder.starts_with(&root) && folder != root,
                "Unsafe book folder"
            );
            let name = format!("Book {id}");
            let mut file = tempfile::NamedTempFile::new_in(&folder)?;
            let size = std::io::copy(&mut fs::File::open(src)?, &mut file)?;
            ensure!(size > 0, "Empty book file");
            file.as_file().sync_all()?;
            tx.execute(
                "INSERT INTO data(book,format,uncompressed_size,name) VALUES(?,?,?,?)",
                params![id, fmt.to_ascii_uppercase(), size, name],
            )
            .context("Cannot add format. Check whether this book already has that format.")?;
            let path = folder.join(format!("{name}.{fmt}"));
            pending = Some((file, path));
        }
        backup.persist(self.root.join(".leaf-before-edit.db"))?;
        if let Some(temp) = import_dir {
            let _ = temp.keep();
        }
        if let Some((file, path)) = pending {
            files.install(file, path)?;
        }
        if self.cover.change.is_some() {
            let recovery = files::recovery(&self.root)?;
            for key in self
                .ids
                .iter()
                .copied()
                .chain(self.id.is_none().then_some(id))
            {
                self.cover
                    .apply(&tx, &self.root, key, &mut files, &recovery)?;
            }
        }
        if !self.removing.is_empty() {
            ensure!(self.ids.len() == 1, "Select one book to remove formats");
            formats::remove(&tx, &self.root, id, &self.removing, &mut files)?;
        }
        files.commit(tx)?;
        Ok(id)
    }
    fn remove(&mut self) -> Result<()> {
        ensure!(!self.ids.is_empty(), "No books selected");
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        recovery::recover_locked(&self.root, &tx)?;
        ensure!(
            version(&tx)? == self.version,
            "The library changed. Reopen the editor."
        );
        // Count book paths and their ancestors once for the entire selection.
        let mut usage = std::collections::HashMap::<PathBuf, usize>::new();
        let mut stmt = tx.prepare("SELECT path FROM books")?;
        for path in stmt.query_map([], |r| r.get::<_, String>(0))? {
            for parent in Path::new(&path?.to_lowercase()).ancestors() {
                *usage.entry(parent.to_owned()).or_default() += 1;
            }
        }
        drop(stmt);
        let mut paths = vec![];
        for &id in &self.ids {
            let path = files::folder(&self.root, &tx, id)?;
            let dir: String =
                tx.query_row("SELECT path FROM books WHERE id=?", [id], |r| r.get(0))?;
            ensure!(
                path.file_name()
                    .is_some_and(|n| n.to_string_lossy().ends_with(&format!("({id})"))),
                "Unexpected book folder for {id}. Removal cancelled."
            );
            ensure!(
                usage.get(Path::new(&dir.to_lowercase())) == Some(&1),
                "Shared book folder"
            );
            paths.push((id, path, dir));
        }
        let recovery = files::recovery(&self.root)?;
        files::snapshot(&self.root)?.persist(recovery.join("before-removal.db"))?;
        fs::write(
            recovery.join("books.json"),
            serde_json::to_vec_pretty(&paths)?,
        )?;
        let mut files = recovery::Changes::new(&self.root)?;
        let tables = tx
            .prepare("SELECT id,normalized FROM custom_columns WHERE datatype!='composite'")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, path, _) in paths {
            for &(n, normalized) in &tables {
                let table = if normalized {
                    format!("books_custom_column_{n}_link")
                } else {
                    format!("custom_column_{n}")
                };
                tx.execute(&format!("DELETE FROM {table} WHERE book=?"), [id])?;
            }
            tx.execute("DELETE FROM books WHERE id=?", [id])?;
            tx.execute("DELETE FROM metadata_dirtied WHERE book=?", [id])?;
            tx.execute("DELETE FROM annotations_dirtied WHERE book=?", [id])?;
            files.moved(&path, recovery.join(id.to_string()))?;
        }
        files.commit(tx)?;
        Ok(())
    }
}
impl Metadata {
    fn merge(&self, old: &Self, apply: [bool; 10], mode: usize) -> Self {
        let mut m = old.clone();
        for (i, (dest, src)) in [
            (&mut m.title, &self.title),
            (&mut m.authors, &self.authors),
            (&mut m.author_sort, &self.author_sort),
            (&mut m.tags, &self.tags),
            (&mut m.publisher, &self.publisher),
            (&mut m.series, &self.series),
            (&mut m.index, &self.index),
            (&mut m.isbn, &self.isbn),
            (&mut m.comments, &self.comments),
        ]
        .into_iter()
        .enumerate()
        {
            if apply[i] {
                dest.clone_from(src)
            }
        }
        if apply[9] {
            m.rating = self.rating
        }
        if apply[3] && mode != 0 {
            let tags = self
                .tags
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .collect::<Vec<_>>();
            m.tags = if mode == 1 {
                format!("{}, {}", old.tags, self.tags)
            } else {
                old.tags
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !tags.contains(&s.to_lowercase()))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
        }
        m
    }
}
fn write_metadata(
    tx: &Connection,
    current: Option<i64>,
    m: &Metadata,
    old: &Metadata,
) -> Result<i64> {
    let title = m.title.trim();
    let authors: Vec<_> = m
        .authors
        .split('&')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| v.replace(',', "|"))
        .collect();
    ensure!(
        !title.is_empty() && !authors.is_empty(),
        "Enter a title and at least one author."
    );
    let index = m
        .index
        .trim()
        .parse::<f64>()
        .context("Enter a numeric series index.")?;
    ensure!(index.is_finite(), "Invalid series index.");
    let sort = if m.author_sort.trim().is_empty()
        || (m.authors != old.authors && m.author_sort == old.author_sort)
    {
        m.authors.trim()
    } else {
        m.author_sort.trim()
    };
    let id = if let Some(id) = current {
        id
    } else {
        tx.execute(
            "INSERT INTO books(title,author_sort,pubdate) VALUES(?,?,'0101-01-01 00:00:00+00:00')",
            [title, sort],
        )?;
        tx.last_insert_rowid()
    };
    if m.title != old.title {
        tx.execute("UPDATE books SET title=? WHERE id=?", params![title, id])?;
    }
    if m.authors != old.authors || m.author_sort != old.author_sort {
        tx.execute(
            "UPDATE books SET author_sort=? WHERE id=?",
            params![sort, id],
        )?;
    }
    if m.index != old.index {
        tx.execute(
            "UPDATE books SET series_index=? WHERE id=?",
            params![index, id],
        )?;
    }
    tx.execute(
        "UPDATE books SET last_modified=strftime('%Y-%m-%d %H:%M:%f+00:00','now') WHERE id=?",
        [id],
    )?;
    if m.authors != old.authors {
        link(tx, id, AUTHORS, &authors)?;
    }
    if m.tags != old.tags {
        let tags = m
            .tags
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect::<Vec<_>>();
        link(tx, id, TAGS, &tags)?;
    }
    for (table, new, prev) in [
        (SERIES, &m.series, &old.series),
        (PUBLISHERS, &m.publisher, &old.publisher),
    ] {
        if new != prev {
            let values = if new.trim().is_empty() {
                vec![]
            } else {
                vec![new.trim().to_owned()]
            };
            link(tx, id, table, &values)?;
        }
    }
    if m.rating != old.rating {
        tx.execute("DELETE FROM books_ratings_link WHERE book=?", [id])?;
        if m.rating > 0 {
            tx.execute(
                "INSERT INTO ratings(rating) VALUES(?) ON CONFLICT DO NOTHING",
                [m.rating],
            )?;
            tx.execute("INSERT INTO books_ratings_link(book,rating) SELECT ?,id FROM ratings WHERE rating=?",params![id,m.rating])?;
        }
    }
    if m.comments != old.comments {
        tx.execute("DELETE FROM comments WHERE book=?", [id])?;
        if !m.comments.is_empty() {
            tx.execute(
                "INSERT INTO comments(book,text) VALUES(?,?)",
                params![id, m.comments],
            )?;
        }
    }
    if m.isbn != old.isbn {
        tx.execute("DELETE FROM identifiers WHERE book=? AND type='isbn'", [id])?;
        if !m.isbn.trim().is_empty() {
            tx.execute(
                "INSERT INTO identifiers(book,type,val) VALUES(?,'isbn',?)",
                params![id, m.isbn.trim()],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO metadata_dirtied(book) VALUES(?) ON CONFLICT DO NOTHING",
        [id],
    )?;
    Ok(id)
}
impl eframe::App for Editor {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.saved {
            return;
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 9.;
            let bulk = self.ids.len() > 1;
            ui.heading(match self.id {
                _ if bulk => format!("Edit {} books", self.ids.len()),
                Some(id) => format!("Edit metadata   /   Book {id}"),
                None => "Add book".into(),
            });
            ui.label(self.root.display().to_string());
            ui.label("Close Calibre before saving. Changes apply to all formats.");
            if self.confirm {
                ui.heading(format!(
                    "Remove {} book(s) from the library?",
                    self.ids.len()
                ));
                ui.label(
                    "All formats, covers and extra files will move to .leaf-trash in the library.",
                );
                ui.label(
                    "A database snapshot will be saved there. Unsaved edits will be discarded.",
                );
                ui.horizontal(|ui| {
                    if ui.button("Go back").clicked() {
                        self.confirm = false;
                    }
                    if ui.button("Confirm removal").clicked() {
                        match self.remove() {
                            Ok(()) => {
                                self.saved = true;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            Err(e) => self.error = format!("{e:#}"),
                        }
                    }
                });
                ui.colored_label(ui.visuals().error_fg_color, &self.error);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for title in &self.titles {
                        ui.label(title);
                    }
                });
                return;
            }
            if bulk {
                ui.label("Check fields to apply. A checked empty field clears its value.");
                ui.collapsing("Selected books", |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("selection")
                        .max_height(90.)
                        .show(ui, |ui| {
                            for title in &self.titles {
                                ui.label(title);
                            }
                        });
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    match self.save() {
                        Ok(_) => {
                            self.saved = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => self.error = format!("{e:#}"),
                    }
                }
                if ui.button("Cancel").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if self.id.is_some() && ui.button("Remove books...").clicked() {
                    self.confirm = true;
                    self.error.clear();
                }
                if !bulk
                    && self.id.is_some()
                    && ui.button("Add format…").clicked()
                    && let Some(path) = crate::ui::pick_book()
                {
                    self.source = Some(path);
                }
                if self.id.is_some()
                    && self.source.is_some()
                    && ui.button("Undo attachment").clicked()
                {
                    self.source = None;
                }
            });
            if !self.error.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(222, 95, 65), &self.error);
            }
            if let Some(path) = &self.source {
                ui.label(format!("Copy into library  •  {}", path.display()));
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                if !self.formats.is_empty() {
                    ui.strong("Formats");
                    ui.horizontal_wrapped(|ui| {
                        for fmt in &self.formats {
                            let mut remove = self.removing.contains(fmt);
                            if ui
                                .add_enabled(
                                    remove || self.removing.len() + 1 < self.formats.len(),
                                    egui::Checkbox::new(&mut remove, format!("Remove {fmt}")),
                                )
                                .changed()
                            {
                                if remove {
                                    self.removing.push(fmt.clone())
                                } else {
                                    self.removing.retain(|f| f != fmt)
                                }
                            }
                        }
                    });
                    if !self.removing.is_empty() {
                        ui.label(format!(
                            "Save moves {} to .leaf-trash.",
                            self.removing.join(", ")
                        ));
                    } else {
                        ui.weak("Keep one format or use Remove books.");
                    }
                }
                self.cover
                    .ui(ui, &self.root, &self.db, self.id, bulk, &mut self.error);
                ui.separator();
                let m = &mut self.fields;
                egui::Grid::new("metadata").num_columns(2).show(ui, |ui| {
                    for (i, (label, value, hint)) in [
                        ("Title", &mut m.title, "Required"),
                        ("Authors", &mut m.authors, "Separate authors with &"),
                        (
                            "Author sort",
                            &mut m.author_sort,
                            "Leave empty to use author names",
                        ),
                        ("Tags", &mut m.tags, "Separate tags with commas"),
                        ("Publisher", &mut m.publisher, ""),
                        ("Series", &mut m.series, ""),
                        ("Series index", &mut m.index, "1"),
                        ("ISBN", &mut m.isbn, ""),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        if bulk {
                            ui.checkbox(&mut self.apply[i], label);
                        } else {
                            ui.label(label);
                        }
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!bulk || self.apply[i], |ui| {
                                if bulk && i == 3 {
                                    egui::ComboBox::from_id_salt("tags")
                                        .selected_text(["Replace", "Add", "Remove"][self.tags_mode])
                                        .show_ui(ui, |ui| {
                                            for (k, name) in
                                                ["Replace", "Add", "Remove"].into_iter().enumerate()
                                            {
                                                ui.selectable_value(&mut self.tags_mode, k, name);
                                            }
                                        });
                                }
                                ui.add(
                                    egui::TextEdit::singleline(value)
                                        .hint_text(hint)
                                        .desired_width(if bulk && i == 3 { 290. } else { 420. }),
                                );
                            });
                        });
                        ui.end_row();
                    }
                    if bulk {
                        ui.checkbox(&mut self.apply[9], "Rating");
                    } else {
                        ui.label("Rating");
                    }
                    ui.add_enabled(
                        !bulk || self.apply[9],
                        egui::Slider::new(&mut m.rating, 0..=10).suffix(" / 10"),
                    );
                    ui.end_row();
                });
                ui.separator();
                ui.strong("Custom columns");
                self.new_column.ui(ui);
                for (name, value) in &self.calculated {
                    ui.label(format!("{name} ? calculated from saved values"));
                    match value {
                        Ok(text) => ui.label(text),
                        Err(e) => ui.weak(format!("Unavailable ? {e}")),
                    };
                }
                {
                    for c in &mut self.columns {
                        let hint = c.hint();
                        ui.horizontal_wrapped(|ui| {
                            if bulk {
                                ui.checkbox(&mut c.apply, &c.name);
                            } else {
                                ui.label(&c.name);
                            }
                            ui.weak(&hint);
                        });
                        let edit = if hint == "comments" {
                            egui::TextEdit::multiline(&mut c.value).desired_rows(3)
                        } else {
                            egui::TextEdit::singleline(&mut c.value)
                        };
                        ui.add_enabled(!bulk || c.apply, edit.desired_width(f32::INFINITY));
                    }
                }
                ui.separator();
                if bulk {
                    ui.checkbox(&mut self.apply[8], "Comments (plain text or HTML)");
                } else {
                    ui.label("Comments (plain text or HTML)");
                }
                ui.add_enabled(
                    !bulk || self.apply[8],
                    egui::TextEdit::multiline(&mut m.comments)
                        .desired_width(f32::INFINITY)
                        .desired_rows(8),
                );
            });
        });
    }
}

pub fn import_file(root: &Path, src: &Path) -> Result<i64> {
    let mut editor = Editor::open(root.to_path_buf(), vec![], Some(src.to_path_buf()))?;
    editor.save()
}

pub fn attach_format(root: &Path, id: i64, src: &Path) -> Result<()> {
    let mut editor = Editor::open(root.to_path_buf(), vec![id], Some(src.to_path_buf()))?;
    editor.save()?;
    Ok(())
}

pub fn add_empty_book(root: &Path, title: &str, authors: &str) -> Result<i64> {
    let mut editor = Editor::open(root.to_path_buf(), vec![], None)?;
    if !title.trim().is_empty() {
        editor.fields.title = title.trim().to_string();
    }
    if !authors.trim().is_empty() {
        editor.fields.authors = authors.trim().to_string();
    }
    editor.save()
}

pub fn run(root: PathBuf, ids: Vec<i64>, source: Option<PathBuf>) -> Result<()> {
    let editor = Editor::open(root, ids, source)?;
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([680., 760.])
            .with_min_inner_size([570., 400.]),
        ..Default::default()
    };
    eframe::run_native(
        "Leaf · Library editor",
        opts,
        Box::new(move |_| Ok(Box::new(editor))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("metadata.db");
        if let Some(src) = std::env::var_os("LEAF_TEST_EMPTY_DB") {
            fs::copy(src, path)?;
            return Ok(dir);
        }
        let db = Connection::open(path)?;
        db.execute_batch("
    CREATE TABLE books(id INTEGER PRIMARY KEY,title,author_sort,sort,uuid,pubdate,series_index REAL DEFAULT 1,path,last_modified,has_cover INTEGER DEFAULT 0);
    CREATE TABLE custom_columns(id INTEGER PRIMARY KEY,name,label,datatype,normalized,is_multiple,display,editable DEFAULT 1,mark_for_delete DEFAULT 0);
    CREATE TABLE annotations_dirtied(book UNIQUE);
    CREATE TRIGGER cleanup AFTER DELETE ON books BEGIN DELETE FROM data WHERE book=OLD.id; END;
    CREATE TRIGGER init AFTER INSERT ON books BEGIN UPDATE books SET uuid=uuid4(),sort=title_sort(new.title) WHERE id=new.id; END;
    CREATE TABLE data(book,format,uncompressed_size,name,UNIQUE(book,format));
    CREATE TABLE metadata_dirtied(book UNIQUE);
    CREATE TABLE ratings(id INTEGER PRIMARY KEY,rating UNIQUE);
    CREATE TABLE books_ratings_link(book,rating);
    CREATE TABLE comments(book UNIQUE,text);
    CREATE TABLE identifiers(book,type,val,UNIQUE(book,type));")?;
        for (table, key) in [AUTHORS, TAGS, PUBLISHERS, SERIES] {
            db.execute_batch(&format!(
                "CREATE TABLE {table}(id INTEGER PRIMARY KEY,name TEXT COLLATE NOCASE UNIQUE,sort);
        CREATE TABLE books_{table}_link(id INTEGER PRIMARY KEY,book,{key},UNIQUE(book,{key}));"
            ))?;
        }
        Ok(dir)
    }
    fn add(root: &Path) -> Result<i64> {
        let src = root.join("The Example.txt");
        fs::write(&src, "Book text")?;
        let mut e = Editor::new(root.into(), None, Some(src))?;
        e.fields.authors = "Doe, Jane & Lee".into();
        e.fields.tags = "Blue, blue, Green".into();
        e.fields.publisher = "Test Press".into();
        e.fields.series = "Volumes".into();
        e.fields.index = "2.5".into();
        e.fields.rating = 7;
        e.fields.comments = "<p>Test</p>".into();
        e.fields.isbn = "123".into();
        e.save()
    }
    #[test]
    fn round_trip_and_attach() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let id = add(root)?;
        let mut e = Editor::new(root.into(), Some(id), None)?;
        let m = &mut e.fields;
        assert_eq!(m.authors, "Doe, Jane & Lee");
        assert_eq!(m.tags, "Blue, Green");
        assert_eq!(m.rating, 7);
        assert_eq!(m.index, "2.5");
        assert_eq!(m.series, "Volumes");
        assert_eq!(m.publisher, "Test Press");
        assert_eq!(m.comments, "<p>Test</p>");
        assert_eq!(m.isbn, "123");
        let rows = crate::library::load_from(root)?;
        for term in ["blue", "test press", "volumes", "123"] {
            assert!(rows[0].search.contains(term));
        }
        let (sort, uuid): (String, String) =
            e.db.query_row("SELECT sort,uuid FROM books WHERE id=?", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        assert_eq!(sort, "Example, The");
        assert_eq!(uuid::Uuid::parse_str(&uuid)?.get_version_num(), 4);
        let src = root.join("example.md");
        fs::write(&src, "# Heading")?;
        e.source = Some(src);
        m.title = "Edited".into();
        m.rating = 0;
        m.tags.clear();
        m.series.clear();
        m.authors = "New Author".into();
        e.save()?;
        let updated = read(&e.db, id)?;
        assert_eq!(updated.author_sort, "New Author");
        assert!(updated.tags.is_empty() && updated.series.is_empty() && updated.rating == 0);
        let rows = crate::library::load_from(root)?;
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.title == "Edited" && r.path.is_file()));
        let backup = Connection::open(root.join(".leaf-before-edit.db"))?;
        assert_eq!(read(&backup, id)?.title, "The Example");
        assert_eq!(
            e.db.query_row(
                "SELECT count(*) FROM metadata_dirtied WHERE book=?",
                [id],
                |r| r.get::<_, i64>(0)
            )?,
            1
        );
        Ok(())
    }
    #[test]
    fn reject_stale_and_duplicate_writes() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let id = add(root)?;
        let mut e = Editor::new(root.into(), Some(id), None)?;
        let mut stale = Editor::new(root.into(), Some(id), None)?;
        stale.fields.title = "Stale title".into();
        let src = root.join("duplicate.txt");
        fs::write(&src, "replacement")?;
        e.source = Some(src);
        e.fields.title = "Changed".into();
        assert!(e.save().is_err());
        assert_eq!(read(&e.db, id)?.title, "The Example");
        assert_eq!(
            fs::read_to_string(&crate::library::load_from(root)?[0].path)?,
            "Book text"
        );
        e.source = None;
        e.save()?;
        assert!(
            stale
                .save()
                .unwrap_err()
                .to_string()
                .contains("library changed")
        );
        assert_eq!(read(&stale.db, id)?.title, "Changed");
        Ok(())
    }

    #[test]
    #[ignore = "requires calibredb on PATH"]
    fn calibre_reads_native_import() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("library");
        fs::create_dir(&root)?;
        let list = || {
            std::process::Command::new("calibredb")
                .args([
                    "list",
                    "--for-machine",
                    "--fields",
                    "title,authors,tags,formats,series,publisher,identifiers",
                    "--with-library",
                ])
                .arg(&root)
                .output()
        };
        ensure!(list()?.status.success(), "Could not create test library");
        add(&root)?;
        let mut editor = Editor::new(root.clone(), Some(1), None)?;
        editor.new_column = custom::NewColumn {
            enabled: true,
            name: "Shelf".into(),
            label: "shelf".into(),
            value: "Read, Science".into(),
            kind: 1,
        };
        editor.save()?;
        editor.new_column = custom::NewColumn {
            enabled: true,
            name: "Caption".into(),
            label: "caption".into(),
            kind: 6,
            value: "Leaf {title} {#shelf}".into(),
        };
        editor.save()?;
        let check = std::process::Command::new("calibredb")
            .args([
                "list",
                "--for-machine",
                "--fields",
                "*shelf,*caption",
                "--with-library",
            ])
            .arg(&root)
            .output()?;
        ensure!(
            check.status.success()
                && String::from_utf8_lossy(&check.stdout).contains("Leaf The Example")
                && String::from_utf8_lossy(&check.stdout).contains("Science"),
            "{} {}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
        let result = list()?;
        ensure!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let data: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        let book = &data[0];
        assert_eq!(book["title"], "The Example");
        assert_eq!(book["series"], "Volumes");
        assert_eq!(book["publisher"], "Test Press");
        assert_eq!(book["identifiers"]["isbn"], "123");
        assert_eq!(book["authors"], "Doe, Jane & Lee");
        assert_eq!(
            fs::read_to_string(book["formats"][0].as_str().context("Missing format")?)?,
            "Book text"
        );
        Ok(())
    }
    #[test]
    fn bulk_cover_custom_removal() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let db = connect(root)?;
        if db.query_row("SELECT count(*) FROM custom_columns", [], |r| {
            r.get::<_, i64>(0)
        })? == 0
        {
            db.execute_batch("INSERT INTO custom_columns(id,name,label,datatype,normalized,is_multiple,display) VALUES(1,'Shelf','shelf','text',1,1,'{}'),(2,'Count','count','int',0,0,'{}');
            CREATE TABLE custom_column_1(id INTEGER PRIMARY KEY,value TEXT COLLATE NOCASE UNIQUE);
            CREATE TABLE books_custom_column_1_link(id INTEGER PRIMARY KEY,book,value,UNIQUE(book,value));
            CREATE TABLE custom_column_2(book UNIQUE,value INTEGER);")?;
        }
        let a = add(root)?;
        let b = add(root)?;
        db.execute("UPDATE books SET title='Second' WHERE id=?", [b])?;
        let mut e = Editor::open(root.into(), vec![a, b, a], None)?;
        assert_eq!(e.ids.len(), 2);
        e.fields.tags = "Green, Yellow".into();
        e.apply[3] = true;
        e.tags_mode = 1;
        e.fields.publisher = "".into();
        e.apply[4] = true;
        for c in &mut e.columns {
            c.apply = true;
            c.value = match c.id {
                1 => "Read, READ, Science",
                2 => "12",
                3 => "Cycle [2.5]",
                _ => "",
            }
            .into();
        }
        let mut bytes = vec![];
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(4, 8))?;
        e.cover.change = Some(Some(bytes.clone()));
        let first = files::folder(root, &db, a)?;
        let second = files::folder(root, &db, b)?;
        fs::write(first.join("cover.jpg"), "old")?;
        fs::create_dir(second.join("cover.jpg"))?;
        assert!(e.save().is_err());
        assert_eq!(fs::read(first.join("cover.jpg"))?, b"old");
        assert_eq!(read(&db, a)?.publisher, "Test Press");
        fs::remove_dir(second.join("cover.jpg"))?;
        e.save()?;
        assert_eq!(read(&db, b)?.title, "Second");
        assert!(
            crate::library::load_from(root)?
                .iter()
                .all(|r| r.search.contains("science"))
        );
        for id in [a, b] {
            let mut editor = Editor::new(root.into(), Some(id), None)?;
            assert_eq!(editor.fields.tags, "Blue, Green, Yellow");
            assert!(editor.fields.publisher.is_empty());
            for c in &editor.columns {
                match c.id {
                    1 => assert_eq!(c.value, "Read, Science"),
                    2 => assert_eq!(c.value, "12"),
                    3 => assert_eq!(c.value, "Cycle [2.5]"),
                    _ => (),
                }
            }
            assert_eq!(
                fs::read(files::folder(root, &db, id)?.join("cover.jpg"))?,
                bytes
            );
            editor.cover.change = Some(None);
            editor.save()?;
            assert!(!files::folder(root, &db, id)?.join("cover.jpg").exists());
        }
        let mut remove = Editor::open(root.into(), vec![a, b], None)?;
        remove.remove()?;
        assert!(!first.exists() && !second.exists());
        assert!(crate::library::load_from(root)?.is_empty());
        for table in [
            "books",
            "books_custom_column_1_link",
            "custom_column_2",
            "metadata_dirtied",
            "data",
        ] {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
        }
        assert!(fs::read_dir(root.join(".leaf-trash"))?.flatten().any(|e| {
            e.path().join("before-removal.db").is_file()
                && e.path()
                    .join(a.to_string())
                    .join(format!("Book {a}.txt"))
                    .is_file()
        }));
        Ok(())
    }

    #[test]
    fn shared_folder_and_invalid_column_are_rejected() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let a = add(root)?;
        let b = add(root)?;
        let db = connect(root)?;
        let folder = files::folder(root, &db, a)?;
        db.execute(
            "UPDATE books SET path=(SELECT path FROM books WHERE id=?) WHERE id=?",
            params![a, b],
        )?;
        let mut editor = Editor::new(root.into(), Some(a), None)?;
        assert!(editor.remove().is_err());
        assert!(folder.exists());
        editor.new_column = custom::NewColumn {
            enabled: true,
            label: "priority_test".into(),
            name: "Priority test".into(),
            kind: 2,
            value: "invalid".into(),
        };
        editor.fields.title = "Changed".into();
        assert!(editor.save().is_err());
        assert_eq!(read(&db, a)?.title, "The Example");
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM custom_columns WHERE label='priority_test'",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
        editor.new_column.value = "42".into();
        editor.save()?;
        let editor = Editor::new(root.into(), Some(a), None)?;
        assert!(editor.columns.iter().any(|c| c.value == "42"));
        Ok(())
    }
    #[test]
    fn individual_format_and_calculated_column() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let id = add(root)?;
        let mut e = Editor::new(root.into(), Some(id), None)?;
        e.removing.push("TXT".into());
        assert!(e.save().is_err());
        e.removing.clear();
        let path = root.join("extra.md");
        fs::write(&path, "sample")?;
        e.source = Some(path);
        e.new_column = custom::NewColumn {
            enabled: true,
            name: "Caption".into(),
            label: "caption".into(),
            kind: 6,
            value: "{series:uppercase()|Series | / }{title} ({formats})".into(),
        };
        e.save()?;
        let mut e = Editor::new(root.into(), Some(id), None)?;
        assert_eq!(
            e.calculated[0].1.as_ref().unwrap(),
            "Series VOLUMES / The Example (MD, TXT)"
        );
        e.removing.push("MD".into());
        e.fields.title = "Revised".into();
        e.save()?;
        let rows = crate::library::load_from(root)?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].search.contains("series volumes / revised (txt)"));
        assert!(rows[0].path.is_file());
        assert!(!rows[0].path.with_extension("md").exists());
        assert!(
            fs::read_dir(root.join(".leaf-trash"))?
                .flatten()
                .any(
                    |entry| fs::read_to_string(entry.path().join(format!("Book {id}.md")))
                        .is_ok_and(|s| s == "sample")
                )
        );
        assert!(composite::validate(&e.db, "{bad}").is_err());
        assert!(composite::validate(&e.db, "program:whatever").is_err());
        assert!(composite::validate(&e.db, "{title").is_err());
        Ok(())
    }

    #[test]
    fn interrupted_cover_and_committed_move() -> Result<()> {
        let dir = fixture()?;
        let root = dir.path();
        let id = add(root)?;
        let db = connect(root)?;
        let path = files::folder(root, &db, id)?.join("cover.jpg");
        fs::write(&path, "old")?;
        let trash = files::recovery(root)?;
        let mut changes = recovery::Changes::new(root)?;
        changes.moved(&path, trash.join("old"))?;
        let mut new = tempfile::NamedTempFile::new_in(root)?;
        std::io::Write::write_all(&mut new, b"new")?;
        changes.install(new, path.clone())?;
        std::mem::forget(changes);
        let modified = fs::metadata(&path)?.modified()?;
        fs::write(&path, "changed after interruption")?;
        assert!(recover(root).is_err());
        assert_eq!(fs::read_to_string(&path)?, "changed after interruption");
        fs::write(&path, "new")?;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(modified)?;
        crate::library::load_from(root)?;
        assert_eq!(fs::read_to_string(&path)?, "old");
        let mut changes = recovery::Changes::new(root)?;
        changes.moved(&path, trash.join("old"))?;
        let pending = root.join(".leaf-pending.json");
        let log = fs::read(&pending)?;
        changes.commit(db.unchecked_transaction()?)?;
        fs::write(&pending, log)?;
        recover(root)?;
        assert!(!path.exists() && !pending.exists());
        assert_eq!(fs::read_to_string(trash.join("old"))?, "old");
        Ok(())
    }
}
