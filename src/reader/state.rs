use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};
#[derive(Serialize, Deserialize, Default, Clone, PartialEq)]
pub struct Place {
    pub index: usize,
    pub offset: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Anchor {
    pub path: Vec<usize>,
    pub character: usize,
    pub fraction: f64,
    pub inset: f64,
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Mark {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub modified: u64,
    pub place: Place,
    pub note: String,
}
fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
impl Mark {
    pub fn new(place: Place) -> Self {
        Self {
            id: new_id(),
            modified: 0,
            place,
            note: String::new(),
        }
    }
    pub fn touch(&mut self) {
        self.modified = self.modified.saturating_add(1).max(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        );
    }
}
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub place: Place,
    pub marks: Vec<Mark>,
    pub deleted: std::collections::BTreeSet<String>,
    pub size: f32,
    pub flow: bool,
    pub dark: bool,
    pub serif: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            size: 21.,
            flow: false,
            dark: false,
            serif: true,
            marks: vec![],
            deleted: Default::default(),
            place: Place::default(),
        }
    }
}
pub fn file(book: &Path) -> Result<PathBuf> {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    book.canonicalize()?.hash(&mut hash);
    book.metadata()?.len().hash(&mut hash);
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("No LOCALAPPDATA")?)
            .join("Leaf/Reading")
            .join(format!("{:016x}.json", hash.finish())),
    )
}
impl State {
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => {
                let mut state: Self = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Invalid reader data in {}", path.display()))?;
                for (i, mark) in state.marks.iter_mut().enumerate() {
                    if mark.id.is_empty() {
                        use sha2::{Digest, Sha256};
                        let note = Sha256::digest(mark.note.as_bytes());
                        mark.id = format!(
                            "legacy-{i}-{}-{}-{note:x}",
                            mark.place.index,
                            mark.place.offset.to_bits()
                        );
                    }
                }
                Ok(state)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("Missing settings directory")?;
        fs::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut temp, self)?;
        temp.persist(path)?;
        Ok(())
    }
}
#[test]
fn restores_notes_and_position() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data.json");
    let mut state = State::default();
    state.save(&path).unwrap();
    state.place = Place {
        index: 2,
        offset: 105.,
        anchor: Some(Anchor {
            path: vec![1, 2],
            character: 7,
            fraction: 0.25,
            inset: 0.01,
        }),
    };
    state.flow = true;
    state.marks.push(Mark {
        id: new_id(),
        modified: 0,
        place: state.place.clone(),
        note: "café".into(),
    });
    state.save(&path).unwrap();
    let restored = State::load(&path).unwrap();
    assert_eq!(restored.marks[0].note, "café");
    assert_eq!(restored.place.offset, 105.);
    assert!(restored.flow);
    assert!(restored.marks[0].place == state.place);
    let legacy: State = serde_json::from_str(r#"{"place":{"index":1,"offset":42}}"#).unwrap();
    assert!(!legacy.flow && legacy.place.anchor.is_none());
}
