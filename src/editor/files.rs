use super::*;

pub(super) fn folder(root: &Path, db: &Connection, id: i64) -> Result<PathBuf> {
    let dir: String = db.query_row("SELECT path FROM books WHERE id=?", [id], |r| r.get(0))?;
    let root = root.canonicalize()?;
    let mut path = root.clone();
    for part in Path::new(&dir).components() {
        ensure!(
            matches!(part, std::path::Component::Normal(_)),
            "Invalid book path"
        );
        path.push(part);
        ensure!(
            path.canonicalize()? == path,
            "Unexpected directory alias for book {id}"
        );
    }
    ensure!(
        path.is_dir() && path != root && !path.starts_with(root.join(".leaf-trash")),
        "Unsafe book directory"
    );
    Ok(path)
}

pub(super) fn snapshot(root: &Path) -> Result<tempfile::TempPath> {
    let backup = tempfile::NamedTempFile::new_in(root)?.into_temp_path();
    let db =
        Connection::open_with_flags(root.join("metadata.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.backup(rusqlite::MAIN_DB, &backup, None)?;
    Ok(backup)
}

use super::recovery::Changes;
pub(super) fn recovery(root: &Path) -> Result<PathBuf> {
    let root = root.canonicalize()?;
    let trash = root.join(".leaf-trash");
    fs::create_dir_all(&trash)?;
    ensure!(trash.canonicalize()? == trash, "Unsafe recovery directory");
    Ok(tempfile::Builder::new()
        .prefix("change-")
        .tempdir_in(trash)?
        .keep())
}

#[derive(Default)]
pub(super) struct Cover {
    pub change: Option<Option<Vec<u8>>>,
    preview: Option<egui::TextureHandle>,
    loaded: bool,
}
impl Cover {
    fn decode(path: &Path) -> Result<image::DynamicImage> {
        let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(12000);
        limits.max_image_height = Some(12000);
        limits.max_alloc = Some(160 * 1024 * 1024);
        reader.limits(limits);
        Ok(reader.decode()?)
    }
    fn show_image(&mut self, ctx: &egui::Context, img: &image::DynamicImage) {
        let small = img.thumbnail(150, 190).to_rgba8();
        self.preview = Some(ctx.load_texture(
            "cover",
            egui::ColorImage::from_rgba_unmultiplied(
                [small.width() as _, small.height() as _],
                &small,
            ),
            Default::default(),
        ));
    }
    fn select(&mut self, ctx: &egui::Context, path: &Path) -> Result<()> {
        let img = Self::decode(path)?;
        let mut bytes = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 92)
            .encode_image(&img.to_rgb8())?;
        self.show_image(ctx, &img);
        self.change = Some(Some(bytes));
        Ok(())
    }
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
        db: &Connection,
        id: Option<i64>,
        bulk: bool,
        error: &mut String,
    ) {
        if !self.loaded {
            self.loaded = true;
            if !bulk
                && let Some(id) = id
                && let Ok(dir) = folder(root, db, id)
            {
                let path = dir.join("cover.jpg");
                if path.is_file() && path.canonicalize().is_ok_and(|p| p == path) {
                    match Self::decode(&path) {
                        Ok(img) => self.show_image(ui.ctx(), &img),
                        Err(e) => *error = format!("Cannot preview cover. {e}"),
                    }
                }
            }
        }
        ui.horizontal(|ui| {
            if let Some(t) = &self.preview {
                ui.image((t.id(), t.size_vec2()));
            }
            ui.vertical(|ui| {
                ui.label(match self.change {
                    Some(Some(_)) => "New cover",
                    Some(None) => "Cover will be removed",
                    None if bulk => "Keep existing covers",
                    None if self.preview.is_some() => "Current cover",
                    None => "No cover preview",
                });
                if ui.button("Choose cover…").clicked()
                    && let Some(path) = crate::ui::pick_cover()
                    && let Err(e) = self.select(ui.ctx(), &path)
                {
                    *error = format!("Cannot load cover. {e:#}")
                }
                if id.is_some() && ui.button("Remove cover").clicked() {
                    self.change = Some(None);
                    self.preview = None
                }
                if self.change.is_some() && ui.button("Undo cover change").clicked() {
                    *self = Self::default()
                }
            });
        });
    }
    pub fn apply(
        &self,
        db: &Connection,
        root: &Path,
        id: i64,
        files: &mut Changes,
        recovery: &Path,
    ) -> Result<()> {
        use std::io::Write;
        let Some(change) = &self.change else {
            return Ok(());
        };
        let dir = folder(root, db, id)?;
        let path = dir.join("cover.jpg");
        if path.try_exists()? {
            ensure!(
                path.is_file() && path.canonicalize()? == path,
                "Unsafe cover path"
            );
            files.moved(&path, recovery.join(format!("{id}-cover.jpg")))?;
        }
        if let Some(bytes) = change {
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            file.write_all(bytes)?;
            file.as_file().sync_all()?;
            files.install(file, path)?;
        }
        db.execute(
            "UPDATE books SET has_cover=? WHERE id=?",
            params![change.is_some(), id],
        )?;
        Ok(())
    }
}
