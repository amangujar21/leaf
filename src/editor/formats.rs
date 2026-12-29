use super::*;

pub(super) fn list(db: &Connection, id: i64) -> Result<Vec<String>> {
    Ok(db
        .prepare_cached(
            "SELECT format FROM data WHERE book=? AND format NOT LIKE 'ORIGINAL_%' ORDER BY format",
        )?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn remove(
    db: &Connection,
    root: &Path,
    id: i64,
    selected: &[String],
    changes: &mut recovery::Changes,
) -> Result<()> {
    let available = list(db, id)?;
    ensure!(
        selected.len() < available.len(),
        "Keep at least one format or use Remove books."
    );
    let dir = files::folder(root, db, id)?;
    let shared:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM books WHERE id<>? AND replace(path,char(92),'/')=(SELECT replace(path,char(92),'/') FROM books WHERE id=?) COLLATE NOCASE)",[id,id],|r|r.get(0))?;
    ensure!(!shared, "Shared book folder");
    let trash = files::recovery(root)?;
    for fmt in selected {
        ensure!(
            available.contains(fmt)
                && !fmt.is_empty()
                && fmt.bytes().all(|b| b.is_ascii_alphanumeric()),
            "Invalid format"
        );
        let name: String = db.query_row(
            "SELECT name FROM data WHERE book=? AND format=?",
            params![id, fmt],
            |r| r.get(0),
        )?;
        ensure!(
            !name.is_empty() && !name.contains(['/', '\\', ':', '\0']),
            "Invalid format filename"
        );
        let filename = format!("{name}.{}", fmt.to_ascii_lowercase());
        ensure!(
            !["cover.jpg", "metadata.opf"]
                .iter()
                .any(|p| filename.eq_ignore_ascii_case(p)),
            "Reserved filename"
        );
        let path = dir.join(&filename);
        ensure!(
            path.is_file() && path.canonicalize()? == path,
            "Missing or unsafe format file"
        );
        ensure!(
            db.execute(
                "DELETE FROM data WHERE book=? AND format=?",
                params![id, fmt]
            )? == 1,
            "Unexpected format count"
        );
        changes.moved(&path, trash.join(filename))?;
    }
    Ok(())
}
