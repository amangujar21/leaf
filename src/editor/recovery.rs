use super::*;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;

const JOURNAL: &str = ".leaf-pending.json";

// MoveFileW refuses an existing destination, including a concurrent replacement.
fn move_once(from: &Path, to: &Path) -> Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (a, b) = (wide(from), wide(to));
    if unsafe { MoveFileW(a.as_ptr(), b.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Cannot move {} to {}", from.display(), to.display()));
    }
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Move {
    from: PathBuf,
    to: PathBuf,
    size: u64,
    modified: u64,
    directory: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    token: String,
    moves: Vec<Move>,
}

pub(super) struct Changes {
    root: PathBuf,
    log: Journal,
    pending: bool,
}
impl Changes {
    pub fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            root: root.canonicalize()?,
            log: Journal {
                token: uuid::Uuid::new_v4().to_string(),
                moves: vec![],
            },
            pending: false,
        })
    }
    fn flush(&self) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer(&mut tmp, &self.log)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.root.join(JOURNAL))?;
        Ok(())
    }
    pub fn moved(&mut self, from: &Path, to: PathBuf) -> Result<()> {
        ensure!(
            !to.try_exists()? && from.canonicalize()? == from,
            "Unsafe or occupied file destination"
        );
        let metadata = fs::metadata(from)?;
        self.log.moves.push(Move {
            from: from.strip_prefix(&self.root)?.into(),
            to: to.strip_prefix(&self.root)?.into(),
            size: metadata.len(),
            modified: metadata.last_write_time(),
            directory: metadata.is_dir(),
        });
        self.flush()?;
        self.pending = true;
        move_once(from, &to)
    }
    pub fn install(&mut self, file: tempfile::NamedTempFile, path: PathBuf) -> Result<()> {
        let stage = files::recovery(&self.root)?.join("staged");
        file.persist_noclobber(&stage)?;
        self.moved(&stage, path)
    }
    fn undo(&mut self) -> Result<()> {
        while let Some(entry) = self.log.moves.last() {
            let (a, b) = (&entry.from, &entry.to);
            let trash = Path::new(".leaf-trash");
            ensure!(
                a.starts_with(trash) != b.starts_with(trash),
                "Invalid recovery move"
            );
            let backup = if a.starts_with(trash) { a } else { b };
            ensure!(
                backup.components().count() == 3
                    && backup
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|name| name.to_string_lossy().starts_with("change-")),
                "Unexpected trash path"
            );
            if a.starts_with(trash) {
                ensure!(
                    a.file_name() == Some("staged".as_ref()) && !entry.directory,
                    "Invalid staged file"
                );
            }
            for p in [a, b] {
                let top_level_book = entry.directory
                    && p == a
                    && !a.starts_with(trash)
                    && b.file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|n| n.parse::<i64>().ok())
                        .is_some_and(|id| p.to_string_lossy().ends_with(&format!("({id})")));
                ensure!((top_level_book || p.components().count()>=2) && p.components().all(|c| matches!(c,std::path::Component::Normal(s) if !s.to_string_lossy().contains([':', '\0']))),"Invalid recovery path");
                let dir = self.root.join(p.parent().unwrap());
                ensure!(dir.canonicalize()? == dir, "Unsafe recovery folder");
            }
            let (a, b) = (self.root.join(a), self.root.join(b));
            let exists = (a.try_exists()?, b.try_exists()?);
            let source = if exists.0 { &a } else { &b };
            if exists.0 != exists.1 {
                let metadata = fs::metadata(source)?;
                ensure!(
                    (entry.directory || metadata.last_write_time() == entry.modified)
                        && metadata.is_dir() == entry.directory
                        && (entry.directory || metadata.len() == entry.size),
                    "Recovery source changed at {}",
                    source.display()
                );
            }
            match exists {
                (true, false) => {}
                (false, true) => {
                    ensure!(b.canonicalize()? == b, "Unsafe recovery source");
                    move_once(&b, &a)?;
                }
                _ => anyhow::bail!(
                    "Recovery conflict between {} and {}. Check both paths before retrying.",
                    a.display(),
                    b.display()
                ),
            }
            self.log.moves.pop();
            self.flush()?;
        }
        fs::remove_file(self.root.join(JOURNAL))?;
        Ok(())
    }
    pub fn commit(mut self, tx: rusqlite::Transaction<'_>) -> Result<()> {
        if !self.pending {
            return Ok(tx.commit()?);
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS leaf_file_commit(slot INTEGER PRIMARY KEY, token TEXT NOT NULL)")?;
        tx.execute(
            "INSERT OR REPLACE INTO leaf_file_commit VALUES(1,?)",
            [&self.log.token],
        )?;
        // Once SQLite starts committing, only its durable token decides recovery.
        self.pending = false;
        tx.commit()?;
        // A later writer may already have recovered and started a new journal.
        recover(&self.root)
    }
}
impl Drop for Changes {
    fn drop(&mut self) {
        if self.pending {
            let _ = self.undo();
        }
    }
}

pub(crate) fn recover(root: &Path) -> Result<()> {
    if !root.join(JOURNAL).try_exists()? {
        return Ok(());
    }
    let mut db = connect(root)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    recover_locked(root, &tx)
}
pub(super) fn recover_locked(root: &Path, tx: &Connection) -> Result<()> {
    let path = root.join(JOURNAL);
    if !path.try_exists()? {
        return Ok(());
    }
    let mut changes = Changes::new(root)?;
    changes.log =
        serde_json::from_slice(&fs::read(&path)?).context("Invalid Leaf recovery journal")?;
    if tx.table_exists(None, "leaf_file_commit")?
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM leaf_file_commit WHERE slot=1 AND token=?)",
            [&changes.log.token],
            |r| r.get::<_, bool>(0),
        )?
    {
        fs::remove_file(path)?;
        Ok(())
    } else {
        changes.undo()
    }
}

#[test]
fn interrupted_top_level_removal() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    crate::library::create_empty_library(&root)?;
    let book = root.join("Example (7)");
    fs::create_dir(&book)?;
    fs::write(book.join("example.txt"), "saved")?;
    let mut changes = Changes::new(&root)?;
    changes.moved(&book, files::recovery(&root)?.join("7"))?;
    changes.pending = false; // Simulate process exit before commit.
    drop(changes);
    recover(&root)?;
    assert_eq!(fs::read_to_string(book.join("example.txt"))?, "saved");
    assert!(!root.join(JOURNAL).exists());
    Ok(())
}
