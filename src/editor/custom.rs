use super::*;
use rusqlite::types::Value;

pub(super) struct Column {
    pub id: i64,
    pub label: String,
    pub name: String,
    kind: String,
    normalized: bool,
    multiple: bool,
    choices: Vec<String>,
    pub original: String,
    pub value: String,
    pub apply: bool,
}

pub(super) fn definitions(db: &Connection) -> Result<Vec<Column>> {
    stored(db, true)
}
pub(super) fn stored(db: &Connection, editable: bool) -> Result<Vec<Column>> {
    let mut stmt=db.prepare("SELECT id,name,label,datatype,normalized,is_multiple,display FROM custom_columns WHERE (editable OR NOT ?) AND NOT mark_for_delete ORDER BY name")?;
    let mut columns = vec![];
    for item in stmt.query_map([editable], |r| {
        let display: String = r.get(6)?;
        let config: serde_json::Value = serde_json::from_str(&display).unwrap_or_default();
        Ok(Column {
            label: r.get(2)?,
            id: r.get(0)?,
            name: format!("{} (#{})", r.get::<_, String>(1)?, r.get::<_, String>(2)?),
            kind: r.get(3)?,
            normalized: r.get(4)?,
            multiple: r.get(5)?,
            choices: serde_json::from_value(config["enum_values"].clone()).unwrap_or_default(),
            original: String::new(),
            value: String::new(),
            apply: false,
        })
    })? {
        let c = item?;
        if matches!(
            c.kind.as_str(),
            "text"
                | "comments"
                | "int"
                | "float"
                | "bool"
                | "rating"
                | "enumeration"
                | "series"
                | "datetime"
        ) {
            columns.push(c)
        }
    }
    Ok(columns)
}
impl Column {
    pub fn load(&mut self, db: &Connection, id: i64) -> Result<()> {
        let n = self.id;
        let sql = if self.normalized {
            let extra = if self.kind == "series" {
                " || ' [' || coalesce(l.extra,1) || ']'"
            } else {
                ""
            };
            format!(
                "SELECT CAST(c.value AS TEXT){extra} FROM books_custom_column_{n}_link l JOIN custom_column_{n} c ON c.id=l.value WHERE l.book=? ORDER BY l.id"
            )
        } else {
            format!("SELECT CAST(value AS TEXT) FROM custom_column_{n} WHERE book=?")
        };
        let mut stmt = db.prepare_cached(&sql)?;
        self.original = stmt
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?
            .join(", ");
        self.value.clone_from(&self.original);
        Ok(())
    }
    pub fn hint(&self) -> String {
        match self.kind.as_str() {
            "enumeration" => self.choices.join(" / "),
            "series" => "Name [index]".into(),
            "datetime" => "YYYY-MM-DD".into(),
            "bool" => "yes / no / 1 / 0".into(),
            "rating" => "0 to 10".into(),
            _ if self.multiple => "Comma-separated values".into(),
            _ => self.kind.clone(),
        }
    }
    pub fn write(&self, db: &Connection, id: i64) -> Result<()> {
        let n = self.id;
        let table = if self.normalized {
            format!("books_custom_column_{n}_link")
        } else {
            format!("custom_column_{n}")
        };
        db.execute(&format!("DELETE FROM {table} WHERE book=?"), [id])?;
        let raw = self.value.trim();
        if raw.is_empty() {
            return Ok(());
        }
        for s in raw
            .splitn(if self.multiple { usize::MAX } else { 1 }, ',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let mut index = 1.;
            let value = match self.kind.as_str() {
                "int" => Value::Integer(s.parse()?),
                "float" => Value::Real(number(s)?),
                "bool" => Value::Integer(match s.to_ascii_lowercase().as_str() {
                    "yes" | "true" | "1" => 1,
                    "no" | "false" | "0" => 0,
                    _ => anyhow::bail!("Enter yes or no"),
                }),
                "rating" => {
                    let r = s.parse()?;
                    ensure!((0..=10).contains(&r), "Rating must be 0 to 10");
                    if r == 0 {
                        continue;
                    }
                    Value::Integer(r)
                }
                "enumeration" => {
                    ensure!(
                        self.choices.iter().any(|v| v == s),
                        "Choose {}",
                        self.hint()
                    );
                    Value::Text(s.into())
                }
                "datetime" => {
                    let date = db.query_row("SELECT date(?, '+0 days')", [s], |r| {
                        r.get::<_, Option<String>>(0)
                    })?;
                    ensure!(date.as_deref() == Some(s), "Enter a valid YYYY-MM-DD date");
                    Value::Text(format!("{s} 00:00:00+00:00"))
                }
                "series" => {
                    let name = if let Some((name, i)) =
                        s.strip_suffix(']').and_then(|s| s.rsplit_once(" ["))
                    {
                        index = number(i)?;
                        name.trim()
                    } else {
                        s
                    };
                    ensure!(!name.is_empty(), "Missing series name");
                    Value::Text(name.into())
                }
                _ => Value::Text(s.into()),
            };
            if self.normalized {
                db.execute(&format!("INSERT INTO custom_column_{n}(value) VALUES(?) ON CONFLICT(value) DO NOTHING"),[&value])?;
                let key: i64 = db.query_row(
                    &format!("SELECT id FROM custom_column_{n} WHERE value=?"),
                    [&value],
                    |r| r.get(0),
                )?;
                if self.kind == "series" {
                    db.execute(
                        &format!("INSERT INTO {table}(book,value,extra) VALUES(?,?,?)"),
                        params![id, key, index],
                    )?;
                } else {
                    db.execute(
                        &format!(
                            "INSERT INTO {table}(book,value) VALUES(?,?) ON CONFLICT DO NOTHING"
                        ),
                        params![id, key],
                    )?;
                }
            } else {
                db.execute(
                    &format!("INSERT INTO {table}(book,value) VALUES(?,?)"),
                    params![id, value],
                )?;
            }
        }
        Ok(())
    }
}
fn number(s: &str) -> Result<f64> {
    let n: f64 = s.parse()?;
    ensure!(n.is_finite(), "Enter a finite number");
    Ok(n)
}

#[derive(Default)]
pub(super) struct NewColumn {
    pub enabled: bool,
    pub label: String,
    pub name: String,
    pub value: String,
    pub kind: usize,
}
const TYPES: [&str; 7] = [
    "Text",
    "Tags",
    "Integer",
    "Decimal",
    "Yes / no",
    "Comments",
    "Calculated",
];
impl NewColumn {
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(
            &mut self.enabled,
            "Create a library-wide custom column on save",
        );
        if !self.enabled {
            return;
        }
        egui::Grid::new("new column").show(ui, |ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut self.name);
            ui.end_row();
            ui.label("Lookup key");
            ui.add(egui::TextEdit::singleline(&mut self.label).hint_text("e.g. reading_status"));
            ui.end_row();
            ui.label("Type");
            egui::ComboBox::from_id_salt("column type").show_index(
                ui,
                &mut self.kind,
                TYPES.len(),
                |i| TYPES[i],
            );
            ui.end_row();
            if self.kind == 6 {
                ui.label("Template");
                ui.add(
                    egui::TextEdit::singleline(&mut self.value).hint_text("{title} by {authors}"),
                );
            } else {
                ui.label("Value for selection");
                ui.add(egui::TextEdit::singleline(&mut self.value).hint_text("Optional"));
            }
            ui.end_row();
        });
    }
    pub fn create(&self, tx: &Connection) -> Result<Option<Column>> {
        if !self.enabled {
            return Ok(None);
        }
        let label = self.label.trim();
        let name = self.name.trim();
        ensure!(
            !name.is_empty()
                && label.starts_with(|c: char| c.is_ascii_lowercase())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "Enter a name and a lowercase key starting with a letter. Use only a-z, 0-9 and underscore."
        );
        ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM custom_columns WHERE name=? COLLATE NOCASE OR label=? COLLATE NOCASE)",[name,label],|r|r.get::<_,bool>(0))?,"Column name or lookup key already exists");
        let (kind, sql_type) = match self.kind {
            0 | 1 => ("text", "TEXT"),
            2 => ("int", "INT"),
            3 => ("float", "REAL"),
            4 => ("bool", "BOOL"),
            6 => ("composite", "TEXT COLLATE NOCASE"),
            _ => ("comments", "TEXT COLLATE NOCASE"),
        };
        let normalized = kind == "text";
        let display = if kind == "composite" {
            composite::validate(tx, &self.value)?;
            serde_json::json!({"composite_template":self.value,"composite_sort":"text","make_category":false,"contains_html":false}).to_string()
        } else {
            "{}".into()
        };
        tx.execute("INSERT INTO custom_columns(label,name,datatype,normalized,is_multiple,display) VALUES(?,?,?,?,?,?)",params![label,name,kind,normalized,self.kind==1,display])?;
        let n = tx.last_insert_rowid();
        let t = format!("custom_column_{n}");
        let table = if normalized {
            let l = format!("books_{t}_link");
            tx.execute_batch(&format!("CREATE TABLE {t}(id INTEGER PRIMARY KEY AUTOINCREMENT,value TEXT NOT NULL COLLATE NOCASE UNIQUE,link TEXT NOT NULL DEFAULT '');
            CREATE INDEX {t}_idx ON {t}(value COLLATE NOCASE);
            CREATE TABLE {l}(id INTEGER PRIMARY KEY AUTOINCREMENT,book INTEGER NOT NULL,value INTEGER NOT NULL,UNIQUE(book,value));
            CREATE INDEX {l}_aidx ON {l}(value);
            CREATE INDEX {l}_bidx ON {l}(book);
            CREATE TRIGGER fkc_delete_{l} AFTER DELETE ON {t} BEGIN DELETE FROM {l} WHERE value=OLD.id; END;
            CREATE TRIGGER fkc_update_{l}_b BEFORE UPDATE OF value ON {l} WHEN NOT EXISTS(SELECT 1 FROM {t} WHERE id=NEW.value) BEGIN SELECT RAISE(ABORT,'Unknown custom value'); END;"))?;
            for (prefix, filter) in [("", ""), ("filtered_", " AND books_list_filter(l.book)")] {
                tx.execute_batch(&format!("CREATE VIEW tag_browser_{prefix}{t} AS SELECT c.id,c.value,
                (SELECT count(*) FROM {l} l WHERE l.value=c.id{filter}) AS count,
                (SELECT avg(r.rating) FROM {l} l JOIN books_ratings_link b ON b.book=l.book JOIN ratings r ON r.id=b.rating WHERE l.value=c.id AND r.rating<>0{filter}) AS avg_rating,c.value AS sort FROM {t} c"))?;
            }
            l
        } else {
            tx.execute_batch(&format!("CREATE TABLE {t}(id INTEGER PRIMARY KEY AUTOINCREMENT,book INTEGER UNIQUE,value {sql_type} NOT NULL);
            CREATE INDEX {t}_idx ON {t}(book);"))?;
            t.clone()
        };
        let check = if normalized {
            format!(
                "SELECT RAISE(ABORT,'Unknown custom value') WHERE NOT EXISTS(SELECT 1 FROM {t} WHERE id=NEW.value);"
            )
        } else {
            String::new()
        };
        let suffix = if normalized { "_a" } else { "" };
        tx.execute_batch(&format!("CREATE TRIGGER fkc_insert_{table} BEFORE INSERT ON {table} BEGIN
        SELECT RAISE(ABORT,'Unknown book') WHERE NOT EXISTS(SELECT 1 FROM books WHERE id=NEW.book); {check} END;
        CREATE TRIGGER fkc_update_{table}{suffix} BEFORE UPDATE OF book ON {table} WHEN NOT EXISTS(SELECT 1 FROM books WHERE id=NEW.book) BEGIN SELECT RAISE(ABORT,'Unknown book'); END;"))?;
        if kind == "composite" {
            return Ok(None);
        }
        let mut c = definitions(tx)?
            .into_iter()
            .find(|c| c.id == n)
            .context("Column creation failed")?;
        c.value.clone_from(&self.value);
        Ok(Some(c))
    }
}
