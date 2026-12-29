use crate::reader::state::{self, Mark, State};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

const FOLDER: &str = "Leaf Books";
#[derive(Serialize, Deserialize)]
struct Notes {
    version: u32,
    sha256: String,
    marks: Vec<Mark>,
    deleted: BTreeSet<String>,
}

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn merge(state: &mut State, marks: Vec<Mark>, deleted: BTreeSet<String>) {
    state.deleted.extend(deleted);
    state.marks.retain(|m| !state.deleted.contains(&m.id));
    let mut indices: std::collections::HashMap<_, _> = state
        .marks
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id.clone(), i))
        .collect();
    for m in marks {
        if state.deleted.contains(&m.id) {
            continue;
        }
        if let Some(&i) = indices.get(&m.id) {
            let old = &state.marks[i];
            if (m.modified, &m.note) > (old.modified, &old.note) {
                state.marks[i] = m;
            }
        } else {
            indices.insert(m.id.clone(), state.marks.len());
            state.marks.push(m);
        }
    }
}

fn read(path: &Path, key: &str, state: &mut State) -> Result<()> {
    let notes: Notes = serde_json::from_reader(io::BufReader::new(File::open(path)?))?;
    ensure!(
        notes.version == 1 && notes.sha256 == key && notes.marks.iter().all(|m| !m.id.is_empty()),
        "Incompatible annotations in {}",
        path.display()
    );
    merge(state, notes.marks, notes.deleted);
    Ok(())
}

// Serialize reader exits and sync jobs before loading the latest local notes.
fn local_lock(local: &Path) -> Result<File> {
    fs::create_dir_all(local.parent().context("Missing reading directory")?)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(local.with_extension("lock"))?;
    file.lock()?;
    Ok(file)
}

fn exchange(dir: &Path, key: &str, local: &Path, state: &mut State) -> Result<()> {
    let path = dir.join("annotations.json");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(".leaf-lock"))?;
    lock.try_lock().context("Device annotations are busy")?;
    if path.try_exists()? {
        read(&path, key, state)?;
    }
    state.save(local)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(
        &mut tmp,
        &Notes {
            version: 1,
            sha256: key.into(),
            marks: state.marks.clone(),
            deleted: state.deleted.clone(),
        },
    )?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn device_dir(book: &Path) -> Option<&Path> {
    let dir = book.parent()?;
    (dir.parent()?.file_name()? == FOLDER && dir.file_name()?.to_str()?.len() == 64).then_some(dir)
}

pub fn open_reader(book: &Path, state: &mut State) -> Result<()> {
    if let Some(dir) = device_dir(book) {
        let sidecar = dir.join("annotations.json");
        if sidecar.try_exists()? {
            read(&sidecar, &digest(book)?, state)?;
        }
    }
    Ok(())
}

pub fn close_reader(book: &Path, local: &Path, state: &mut State) -> Result<()> {
    let _guard = local_lock(local)?;
    let old = State::load(local)?;
    merge(state, old.marks, old.deleted);
    state.save(local)?;
    if let Some(dir) = device_dir(book) {
        let key = digest(book)?;
        ensure!(
            dir.file_name().unwrap() == key.as_str(),
            "Device book changed"
        );
        exchange(dir, &key, local, state).context("Local notes saved but device update failed")?;
    }
    Ok(())
}

fn sync_one(root: &Path, book: &Path, local: &Path) -> Result<bool> {
    ensure!(root.is_dir(), "Select an existing device folder");
    let key = digest(book)?;
    let base = root.join(FOLDER);
    let dir = base.join(&key);
    for folder in [&base, &dir] {
        if !folder.try_exists()? {
            fs::create_dir(folder)?;
        }
        ensure!(
            folder.canonicalize()?
                == folder
                    .parent()
                    .unwrap()
                    .canonicalize()?
                    .join(folder.file_name().unwrap()),
            "Unexpected device folder link"
        );
    }
    let name = book.file_name().context("Missing filename")?;
    ensure!(
        !["annotations.json", ".leaf-lock"]
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s)),
        "Reserved filename"
    );
    let dest = dir.join(name);
    let copied = !dest.try_exists()?;
    if copied {
        let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
        io::copy(&mut File::open(book)?, &mut tmp)?;
        tmp.as_file().sync_all()?;
        ensure!(digest(tmp.path())? == key, "Source changed while copying");
        tmp.persist_noclobber(&dest)?;
    } else {
        ensure!(
            digest(&dest)? == key,
            "Device copy differs, kept {}",
            dest.display()
        );
    }
    let _guard = local_lock(local)?;
    let mut state = State::load(local)?;
    exchange(&dir, &key, local, &mut state)?;
    Ok(copied)
}

pub fn run(root: &Path, books: &[PathBuf]) -> (bool, String) {
    let mut errors = vec![];
    let mut copied = 0;
    for book in books {
        match state::file(book).and_then(|local| sync_one(root, book, &local)) {
            Ok(true) => copied += 1,
            Ok(false) => (),
            Err(e) => errors.push(format!("{} - {e:#}", book.display())),
        }
    }
    (
        errors.is_empty(),
        format!(
            "Synced {} of {} books and notes. {copied} new copies. {}",
            books.len() - errors.len(),
            books.len(),
            errors.join(" | ")
        ),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_deletions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let src = root.join("story.txt");
        fs::write(&src, "text")?;
        let a = root.join("a.json");
        let b = root.join("b.json");
        let mut original = State {
            dark: true,
            ..Default::default()
        };
        let mut first = Mark::new(Default::default());
        first.note = "first".into();
        original.marks.push(first);
        original.save(&a)?;
        assert!(sync_one(root, &src, &a)?);
        let copy = root.join(FOLDER).join(digest(&src)?).join("story.txt");
        let mut reader = State::default();
        open_reader(&copy, &mut reader)?;
        assert!(!reader.dark);
        assert_eq!(reader.marks[0].note, "first");
        reader.marks[0].note = "device".into();
        reader.marks[0].modified = 20;
        reader.marks.push(Mark::new(Default::default()));
        close_reader(&copy, &b, &mut reader)?;
        original.marks[0].note = "older edit".into();
        original.marks[0].modified = 10;
        original.save(&a)?;
        assert!(!sync_one(root, &src, &a)?);
        let mut merged = State::load(&a)?;
        assert_eq!(merged.marks.len(), 2);
        assert!(merged.dark);
        assert_eq!(merged.marks[0].note, "device");
        merged.deleted.insert(merged.marks.remove(0).id);
        merged.save(&a)?;
        sync_one(root, &src, &a)?;
        close_reader(&copy, &b, &mut reader)?;
        assert_eq!(reader.marks.len(), 1);
        sync_one(root, &src, &a)?;
        assert_eq!(State::load(&a)?.marks.len(), 1);
        Ok(())
    }
    #[test]
    fn protects_changed_books_and_invalid_notes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let src = root.join("story.txt");
        fs::write(&src, "text")?;
        let a = root.join("a.json");
        fs::write(
            &a,
            r#"{"marks":[{"place":{"index":0,"offset":0},"note":"legacy"}]}"#,
        )?;
        let mut reader = State::load(&a)?;
        close_reader(&src, &a, &mut reader)?;
        assert_eq!(reader.marks.len(), 1);
        sync_one(root, &src, &a)?;
        let dir = root.join(FOLDER).join(digest(&src)?);
        let side = dir.join("annotations.json");
        fs::write(&side, "bad json")?;
        assert!(sync_one(root, &src, &a).is_err());
        assert_eq!(fs::read_to_string(side)?, "bad json");
        let copy = dir.join("story.txt");
        fs::write(&copy, "different")?;
        assert!(sync_one(root, &src, &a).is_err());
        assert_eq!(fs::read_to_string(copy)?, "different");
        Ok(())
    }
}
