use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub font_pt: u8,
    pub margin_pt: u8,
    pub letter: bool,
    pub line_percent: u16,
    pub style_web: bool,
    pub justify: bool,
    pub indent: bool,
    pub split_kib: u16,
    pub compression: u8,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            font_pt: 11,
            margin_pt: 54,
            letter: false,
            line_percent: 145,
            style_web: false,
            justify: false,
            indent: false,
            split_kib: 256,
            compression: 1,
        }
    }
}
impl Settings {
    fn path() -> Result<PathBuf> {
        if let Some(p) = std::env::var_os("LEAF_CONVERSION_SETTINGS") {
            return Ok(p.into());
        }
        Ok(
            PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Missing LOCALAPPDATA")?)
                .join("Leaf/conversion.json"),
        )
    }
    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        if !path.try_exists()? && std::env::var_os("LEAF_CONVERSION_SETTINGS").is_none() {
            return Ok(Self::default());
        }
        let settings: Self = serde_json::from_slice(&fs::read(&path)?)
            .with_context(|| format!("Invalid settings in {}", path.display()))?;
        settings.validate()?;
        Ok(settings)
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            (7..=32).contains(&self.font_pt)
                && (12..=144).contains(&self.margin_pt)
                && (110..=220).contains(&self.line_percent)
                && (16..=2048).contains(&self.split_kib)
                && (1..=9).contains(&self.compression),
            "Conversion settings out of range"
        );
        Ok(())
    }
    fn persist_settings(&self) -> Result<()> {
        self.validate()?;
        let path = Self::path()?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new("."));
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut temp, self)?;
        temp.persist(path)?;
        Ok(())
    }
    pub fn style(&self) -> String {
        if !self.style_web {
            return String::new();
        }
        format!(
            "<style>body{{font-size:{}pt;line-height:{}%}}p{{text-align:{};text-indent:{}em}}</style>",
            self.font_pt,
            self.line_percent,
            if self.justify { "justify" } else { "start" },
            u8::from(self.indent)
        )
    }
}

impl eframe::App for Settings {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 10.;
            ui.heading("Conversion settings");
            ui.label("Applies to the next conversion or batch.");
            ui.separator();
            ui.heading("PDF layout");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.letter, false, "A4");
                ui.selectable_value(&mut self.letter, true, "US Letter");
            });
            ui.add(egui::Slider::new(&mut self.margin_pt, 12..=144).text("Margins (pt)"));
            ui.add(egui::Slider::new(&mut self.font_pt, 7..=32).text("Font size (pt)"));
            ui.add(egui::Slider::new(&mut self.line_percent, 110..=220).text("Line spacing (%)"));
            ui.separator();
            ui.heading("Generated EPUB and HTML");
            ui.checkbox(
                &mut self.style_web,
                "Use the PDF font size and line spacing",
            );
            ui.add_enabled_ui(self.style_web, |ui| {
                ui.checkbox(&mut self.justify, "Justify paragraphs");
                ui.checkbox(&mut self.indent, "Indent first lines");
            });
            ui.add(egui::Slider::new(&mut self.compression, 1..=9).text("EPUB compression"));
            ui.add(
                egui::Slider::new(&mut self.split_kib, 16..=2048).text("TXT chapter target (KiB)"),
            );
            ui.label("Existing EPUBs passed through to EPUB or Kindle keep their original layout.");
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Save settings").clicked() {
                    match self.persist_settings() {
                        Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => crate::ui::message(&format!("{e:#}")),
                    }
                }
                if ui.button("Restore defaults").clicked() {
                    *self = Self::default();
                }
                if ui.button("Cancel").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }
}
pub fn show() -> Result<()> {
    let settings = Settings::load()?;
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([460., 530.])
            .with_min_inner_size([440., 520.]),
        ..Default::default()
    };
    eframe::run_native(
        "Leaf — Conversion settings",
        opts,
        Box::new(move |_| Ok(Box::new(settings))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
