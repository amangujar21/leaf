mod paged;
mod source;
pub(crate) mod state;
use anyhow::{Context, Result};
use eframe::egui::{self, Color32, Key, TextureHandle};
use source::{Publication, Section};
use state::{Mark, Place, State};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(PartialEq, Clone, Copy)]
enum Panel {
    Contents,
    Search,
    Notes,
}
struct Hit {
    index: usize,
    block: usize,
    label: String,
}
struct ImageView {
    href: String,
    zoom: f32,
    pan: egui::Vec2,
    fit: bool,
}
struct Reader {
    book: Publication,
    section: Section,
    textures: HashMap<String, Result<TextureHandle, String>>,
    state: State,
    save: Option<PathBuf>,
    panel: Option<Panel>,
    restore: Option<f32>,
    jump: Option<usize>,
    history: Vec<Place>,
    query: String,
    hits: Vec<Hit>,
    search: Option<usize>,
    path: PathBuf,
    pdf_text: Option<Vec<String>>,
    extracting: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    focus: bool,
    message: String,
    bench: Option<Instant>,
    frames: u8,
    controls: bool,
    extent: f32,
    page_height: f32,
    image_base: f32,
    end_on_load: bool,
    heights: Vec<f32>,
    layout: Option<(f32, f32, bool)>,
    lightbox: Option<ImageView>,
}
impl Reader {
    fn go(&mut self, index: usize, offset: f32, remember: bool) {
        if index >= self.book.count {
            return;
        }
        if remember {
            self.history.push(self.state.place.clone())
        }
        self.message.clear();
        if index != self.state.place.index {
            self.textures.clear();
            self.lightbox = None;
            self.layout = None;
            self.section = self.book.section(index).unwrap_or_else(|e| {
                self.message = e.to_string();
                Section::default()
            });
        }
        self.state.place = Place { index, offset, anchor: None };
        self.restore = Some(offset);
        self.jump = None;
    }
    fn navigate(&mut self, index: usize, id: &str) {
        self.go(index, 0., true);
        if !id.is_empty() {
            self.jump = self.section.anchors.get(id).copied()
        }
    }
    fn toggle(&mut self, panel: Panel) {
        self.panel = if self.panel == Some(panel) {
            None
        } else {
            Some(panel)
        };
    }
    fn step_search(&mut self, ctx: &egui::Context) {
        let Some(index) = self.search else { return };
        let needle = self.query.trim().to_lowercase();
        if crate::ext(&self.path) == "pdf" {
            if self.pdf_text.is_none() {
                let rx = self.extracting.get_or_insert_with(|| {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let path = self.path.clone();
                    let repaint = ctx.clone();
                    std::thread::spawn(move || {
                        let pages =
                            std::panic::catch_unwind(|| pdf_extract::extract_text_by_pages(path))
                                .ok()
                                .and_then(Result::ok)
                                .unwrap_or_default();
                        let _ = tx.send(pages);
                        repaint.request_repaint();
                    });
                    rx
                });
                let Ok(pages) = rx.try_recv() else { return };
                if pages.iter().all(|p| p.trim().is_empty()) {
                    self.message = "No searchable PDF text found.".into();
                }
                self.pdf_text = Some(pages);
                self.extracting = None;
            }
            if let Some(page) = self.pdf_text.as_ref().and_then(|p| p.get(index)) {
                for line in page.lines().filter(|l| l.to_lowercase().contains(&needle)) {
                    self.hits.push(Hit {
                        index,
                        block: 0,
                        label: format!(
                            "{}   {}",
                            index + 1,
                            line.chars().take(92).collect::<String>()
                        ),
                    });
                    if self.hits.len() >= 500 {
                        break;
                    }
                }
            }
        } else if let Ok(s) = self.book.section(index) {
            for (block, b) in s.blocks.iter().enumerate() {
                if b.text.to_lowercase().contains(&needle) {
                    self.hits.push(Hit {
                        index,
                        block,
                        label: format!(
                            "{}   {}",
                            index + 1,
                            b.text.chars().take(92).collect::<String>()
                        ),
                    });
                    if self.hits.len() >= 500 {
                        break;
                    }
                }
            }
        }
        self.search = (index + 1 < self.book.count && self.hits.len() < 500).then_some(index + 1);
        ctx.request_repaint();
    }
    fn sidebar(&mut self, ctx: &egui::Context, panel: Panel) {
        egui::SidePanel::left("sidebar")
            .default_width(260.)
            .show(ctx, |ui| {
                ui.add_space(10.);
                if panel == Panel::Search && crate::ext(&self.path) == "cbz" {
                    ui.label("Comic pages are images and have no searchable text.");
                } else if panel == Panel::Search {
                    let response = ui.text_edit_singleline(&mut self.query);
                    if self.focus {
                        response.request_focus();
                        self.focus = false
                    }
                    if response.changed() {
                        self.search = None;
                        self.hits.clear()
                    }
                    if (ui.button("Find in book").clicked()
                        || response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                        && !self.query.trim().is_empty()
                    {
                        self.hits.clear();
                        self.search = Some(0);
                    }
                    ui.label(if self.search.is_some() {
                        "Searching…".into()
                    } else {
                        format!("{} matching passages (up to 500)", self.hits.len())
                    });
                }
                if panel == Panel::Notes && ui.button("+ Bookmark this position").clicked() {
                    self.state.marks.push(Mark::new(self.state.place.clone()));
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("side")
                    .show(ui, |ui| match panel {
                        Panel::Contents => {
                            let mut dest = None;
                            for (label, i, id) in &self.book.contents {
                                if ui
                                    .selectable_label(*i == self.state.place.index, label)
                                    .clicked()
                                {
                                    dest = Some((*i, id.clone()))
                                }
                            }
                            if let Some((i, id)) = dest {
                                self.navigate(i, &id)
                            }
                        }
                        Panel::Search => {
                            let mut dest = None;
                            for h in &self.hits {
                                if ui.selectable_label(false, &h.label).clicked() {
                                    dest = Some((h.index, h.block))
                                }
                            }
                            if let Some((i, b)) = dest {
                                self.go(i, 0., true);
                                self.jump = Some(b)
                            }
                        }
                        Panel::Notes => {
                            let mut dest = None;
                            let mut remove = None;
                            for (i, m) in self.state.marks.iter_mut().enumerate() {
                                ui.push_id(i, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .link(format!("Go to #{}", m.place.index + 1))
                                            .clicked()
                                        {
                                            dest = Some(m.place.clone())
                                        }
                                        if ui.small_button("Remove").clicked() {
                                            remove = Some(i)
                                        }
                                    });
                                    if ui
                                        .add(
                                            egui::TextEdit::multiline(&mut m.note)
                                                .desired_rows(2)
                                                .hint_text("Add a note…"),
                                        )
                                        .changed()
                                    {
                                        m.touch();
                                    }
                                    ui.separator();
                                });
                            }
                            if let Some(i) = remove {
                                self.state.deleted.insert(self.state.marks.remove(i).id);
                            }
                            if let Some(p) = dest {
                                self.go(p.index, p.offset, true)
                            }
                        }
                    });
            });
    }
    fn reading(&mut self, ui: &mut egui::Ui) {
        let index = self.state.place.index;
        let mut scroll = egui::ScrollArea::both()
            .id_salt("book")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .auto_shrink([false, false]);
        if let Some(y) = self.restore.take() {
            scroll = scroll.scroll_offset(egui::vec2(0., y))
        }
        let mut dest = None;
        let size = self.state.size;
        let width = (ui.available_width() - 42.).max(100.);
        let text_width = (width - 36.).clamp(100., 1100.);
        let layout = (width, size, self.state.serif);
        if self.layout != Some(layout) {
            self.layout = Some(layout);
            self.heights = vec![0.; self.section.blocks.len()];
        }
        let jump = self.jump.take();
        let mut anchor = None;
        let result = scroll.show(ui, |ui| {
            let top = ui.cursor().top();
            ui.add_space(18.);
            ui.spacing_mut().item_spacing.y = size * 0.65;
            for (i, b) in self.section.blocks.iter().enumerate() {
                if jump == Some(i) {
                    anchor = Some(ui.cursor().top() - top)
                }
                // Reuse measured off-screen rows on long chapters. Keep the full scroll extent.
                let row_top = ui.cursor().top();
                let height = self.heights[i];
                if height > 0.
                    && (row_top + height < ui.clip_rect().top()
                        || row_top > ui.clip_rect().bottom())
                {
                    ui.add_space(height);
                    continue;
                }
                if let Some(href) = &b.image {
                    let texture = self.textures.entry(href.clone()).or_insert_with(|| {
                        self.book
                            .image(index, href)
                            .map(|image| ui.ctx().load_texture(href, image, Default::default()))
                            .map_err(|e| e.to_string())
                    });
                    match texture {
                        Ok(tex) => {
                            let original = tex.size_vec2();
                            let single = self.section.blocks.len() == 1;
                            let w = if single {
                                width.min(
                                    (ui.clip_rect().height() - 42.).max(80.) * original.x
                                        / original.y,
                                ) * size
                                    / self.image_base
                            } else {
                                width.min(original.x)
                            };
                            let mut open_lb = false;
                            ui.horizontal(|ui| {
                                ui.add_space(((width - w) * 0.5).max(0.) + 12.);
                                let resp = ui
                                    .add(
                                        egui::Image::new((tex.id(), original * (w / original.x)))
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_cursor(egui::CursorIcon::ZoomIn);
                                let fixed = matches!(self.book.source, source::Source::Pdf(_) | source::Source::Comic(..));
                                if (fixed && resp.double_clicked())
                                    || (!fixed && resp.clicked())
                                {
                                    open_lb = true;
                                }
                            });
                            if open_lb {
                                self.lightbox = Some(ImageView {
                                    href: href.clone(),
                                    zoom: 1.,
                                    pan: egui::Vec2::ZERO,
                                    fit: true,
                                });
                            }
                        }
                        Err(e) => {
                            ui.label(format!("{}  [{e}]", b.text));
                        }
                    }
                    continue;
                }
                ui.push_id(i, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.add_space((width - text_width) * 0.5 + 12.);
                        ui.vertical(|ui| {
                            ui.set_width(text_width);
                            let em = size
                                * match b.level {
                                    1 => 2.,
                                    2 => 1.5,
                                    3 => 1.17,
                                    _ => 1.,
                                };
                            let hit = self.panel == Some(Panel::Search)
                                && !self.query.trim().is_empty()
                                && b.text
                                    .to_lowercase()
                                    .contains(&self.query.trim().to_lowercase());
                            let mut job = egui::text::LayoutJob::default();
                            job.justify = !b.heading && !b.centered;
                            let mut start = 0;
                            let mut style = (b.heading, false);
                            for &(end, bold, italic) in
                                b.runs
                                    .iter()
                                    .chain(std::iter::once(&(b.text.len(), false, false)))
                            {
                                if end > start {
                                    let family = if self.state.serif {
                                        egui::FontFamily::Name(
                                            match style {
                                                (true, true) => "BoldItalic",
                                                (true, false) => "Bold",
                                                (false, true) => "Italic",
                                                _ => "Book",
                                            }
                                            .into(),
                                        )
                                    } else {
                                        egui::FontFamily::Proportional
                                    };
                                    job.append(
                                        &b.text[start..end],
                                        0.,
                                        egui::TextFormat {
                                            font_id: egui::FontId::new(em, family),
                                            line_height: Some(em * 1.34),
                                            italics: !self.state.serif && style.1,
                                            color: if hit {
                                                Color32::BLACK
                                            } else {
                                                ui.visuals().text_color()
                                            },
                                            background: if hit {
                                                Color32::from_rgb(248, 218, 134)
                                            } else {
                                                Color32::TRANSPARENT
                                            },
                                            ..Default::default()
                                        },
                                    );
                                }
                                style = (bold || b.heading, italic);
                                start = end;
                            }
                            let label = egui::Label::new(job).wrap().selectable(true);
                            if b.centered {
                                ui.vertical_centered(|ui| ui.add(label));
                            } else {
                                ui.add(label);
                            }
                            for (label, href) in &b.links {
                                if let Some(target) = self.book.target(index, href)
                                    && ui.link(format!("↗ {label}")).clicked()
                                {
                                    dest = Some(target)
                                }
                            }
                        });
                    })
                });
                self.heights[i] = ui.cursor().top() - row_top;
            }
            ui.add_space(40.);
        });
        if self.state.place.offset != result.state.offset.y
            || self.page_height != result.inner_rect.height()
        {
            ui.ctx().request_repaint();
        }
        self.state.place.offset = result.state.offset.y;
        self.page_height = result.inner_rect.height();
        self.extent = (result.content_size.y - self.page_height).max(0.);
        if self.end_on_load {
            self.end_on_load = false;
            self.restore = Some(self.extent);
            ui.ctx().request_repaint();
        }
        if let Some(y) = anchor {
            self.restore = Some(y);
            ui.ctx().request_repaint()
        }
        if let Some((i, id)) = dest {
            self.navigate(i, &id)
        }
    }
    fn show_lightbox(&mut self, ctx: &egui::Context) {
        let Some(mut lb) = self.lightbox.take() else {
            return;
        };
        let Some(Ok(tex)) = self.textures.get(&lb.href) else {
            return;
        };
        let tex_id = tex.id();
        let original = tex.size_vec2().max(egui::vec2(1., 1.));
        let screen = ctx.content_rect();
        let bar_h = 34.;
        let stage = egui::Rect::from_min_max(
            egui::pos2(screen.min.x, screen.min.y + bar_h),
            screen.max,
        );
        let fit_zoom = ((stage.width() - 32.).max(1.) / original.x)
            .min((stage.height() - 32.).max(1.) / original.y)
            .min(8.);
        let min_zoom = (fit_zoom * 0.5).min(0.1);
        if lb.fit {
            lb.zoom = fit_zoom;
            lb.pan = egui::Vec2::ZERO;
            lb.fit = false;
        }
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape) || i.pointer.secondary_clicked());
        let zoom_by = |lb: &mut ImageView, factor: f32, anchor: egui::Pos2| {
            let next = (lb.zoom * factor).clamp(min_zoom, 16.);
            let ratio = next / lb.zoom;
            let rel = anchor - stage.center();
            lb.pan = rel - (rel - lb.pan) * ratio;
            lb.zoom = next;
        };
        if ctx.input(|i| i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)) {
            zoom_by(&mut lb, 1.25, stage.center());
        }
        if ctx.input(|i| i.key_pressed(Key::Minus)) {
            zoom_by(&mut lb, 1. / 1.25, stage.center());
        }
        if ctx.input(|i| i.key_pressed(Key::Num0)) {
            lb.zoom = fit_zoom;
            lb.pan = egui::Vec2::ZERO;
        }
        if ctx.input(|i| i.key_pressed(Key::Num1)) {
            lb.zoom = 1.;
            lb.pan = egui::Vec2::ZERO;
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) {
            lb.pan.x += 60.;
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowRight)) {
            lb.pan.x -= 60.;
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
            lb.pan.y += 60.;
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
            lb.pan.y -= 60.;
        }
        egui::Area::new("lightbox".into())
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                let painter = ui.painter();
                painter.rect_filled(screen, 0., Color32::from_rgba_unmultiplied(0, 0, 0, 224));
                let bar_rect = egui::Rect::from_min_max(
                    screen.min,
                    egui::pos2(screen.max.x, screen.min.y + bar_h),
                );
                painter.rect_filled(bar_rect, 0., ui.visuals().panel_fill);
                ui.scope_builder(egui::UiBuilder::new().max_rect(bar_rect), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.add_space(10.);
                        if ui.button("−").clicked() {
                            zoom_by(&mut lb, 1. / 1.25, stage.center());
                        }
                        ui.label(format!("{:.0}%", lb.zoom * 100.));
                        if ui.button("+").clicked() {
                            zoom_by(&mut lb, 1.25, stage.center());
                        }
                        if ui.button("Fit").clicked() {
                            lb.zoom = fit_zoom;
                            lb.pan = egui::Vec2::ZERO;
                        }
                        if ui.button("1:1").clicked() {
                            lb.zoom = 1.;
                            lb.pan = egui::Vec2::ZERO;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(10.);
                            if ui.button("Close").clicked() {
                                close = true;
                            }
                        });
                    });
                });
                let resp = ui.allocate_rect(stage, egui::Sense::click_and_drag());
                if resp.dragged() {
                    lb.pan += resp.drag_delta();
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                if resp.hovered() {
                    let scroll_y = ui.input(|i| i.raw_scroll_delta.y);
                    if scroll_y != 0. {
                        let factor = if scroll_y > 0. { 1.2 } else { 1. / 1.2 };
                        let pos = ui
                            .input(|i| i.pointer.hover_pos())
                            .unwrap_or_else(|| stage.center());
                        zoom_by(&mut lb, factor, pos);
                    }
                }
                if resp.double_clicked() {
                    if (lb.zoom - fit_zoom).abs() < 0.01 {
                        let pos = resp.interact_pointer_pos().unwrap_or_else(|| stage.center());
                        let factor = (fit_zoom * 2.).max(1.) / lb.zoom;
                        zoom_by(&mut lb, factor, pos);
                    } else {
                        lb.zoom = fit_zoom;
                        lb.pan = egui::Vec2::ZERO;
                    }
                }
                let img_rect =
                    egui::Rect::from_center_size(stage.center() + lb.pan, original * lb.zoom);
                if resp.clicked()
                    && resp
                        .interact_pointer_pos()
                        .is_some_and(|p| !img_rect.contains(p))
                {
                    close = true;
                }
                let stage_painter = ui.painter_at(stage);
                stage_painter.rect_filled(img_rect, 0., ui.visuals().panel_fill);
                stage_painter.image(
                    tex_id,
                    img_rect,
                    egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                    Color32::WHITE,
                );
            });
        if !close {
            self.lightbox = Some(lb);
        }
    }
}
impl eframe::App for Reader {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let night = self.state.dark;
        let mut visuals = if night {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        visuals.panel_fill = if night {
            Color32::from_rgb(0, 0, 0)
        } else {
            Color32::from_rgb(255, 255, 255)
        };
        visuals.override_text_color = Some(if night {
            Color32::from_rgb(238, 238, 238)
        } else {
            Color32::from_rgb(0, 0, 0)
        });
        ctx.set_visuals(visuals);
        let index = self.state.place.index;
        let in_lightbox = self.lightbox.is_some();
        if !in_lightbox && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::F)) {
            self.panel = Some(Panel::Search);
            self.focus = true
        }
        if !in_lightbox {
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL, Key::Plus)
                    || i.consume_key(egui::Modifiers::CTRL, Key::Equals)
            }) {
                self.state.size = (self.state.size + 2.).min(80.);
            }
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, Key::Minus)) {
                self.state.size = (self.state.size - 2.).max(8.);
            }
            if ctx.input(|i| i.pointer.secondary_clicked() || i.key_pressed(Key::Escape)) {
                if self.panel.take().is_none() {
                    self.controls = !self.controls;
                }
            }
        }
        if !in_lightbox && !ctx.wants_keyboard_input() {
            let delta = (self.page_height - self.state.size * 1.34).max(1.);
            if ctx.input(|i| {
                i.key_pressed(Key::PageDown)
                    || i.key_pressed(Key::Space)
                    || i.key_pressed(Key::ArrowRight)
            }) {
                if self.state.place.offset + 1. < self.extent {
                    self.restore = Some((self.state.place.offset + delta).min(self.extent));
                } else if index + 1 < self.book.count {
                    self.go(index + 1, 0., true)
                }
            }
            if ctx.input(|i| i.key_pressed(Key::PageUp) || i.key_pressed(Key::ArrowLeft)) {
                if self.state.place.offset > 1. {
                    self.restore = Some((self.state.place.offset - delta).max(0.));
                } else if index > 0 {
                    self.go(index - 1, 0., true);
                    self.end_on_load = true;
                }
            }
        }
        if self.controls || self.panel.is_some() || !self.message.is_empty() {
            egui::TopBottomPanel::top("tools").show(ctx, |ui| {
                ui.add_space(7.);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!self.history.is_empty(), egui::Button::new("← Back"))
                        .clicked()
                        && let Some(p) = self.history.pop()
                    {
                        self.go(p.index, p.offset, false)
                    }
                    for (panel, label) in [
                        (Panel::Contents, "Contents"),
                        (Panel::Search, "Find"),
                        (Panel::Notes, "Bookmarks & notes"),
                    ] {
                        if ui
                            .selectable_label(self.panel == Some(panel), label)
                            .clicked()
                        {
                            self.toggle(panel)
                        }
                    }
                    ui.separator();
                    if ui.button("A−").clicked() {
                        self.state.size = (self.state.size - 2.).max(8.)
                    }
                    if ui.button("A+").clicked() {
                        self.state.size = (self.state.size + 2.).min(80.)
                    }
                    ui.toggle_value(&mut self.state.serif, "Serif");
                    ui.toggle_value(&mut self.state.dark, "Night");
                    if ui.button("Close controls").clicked() {
                        self.controls = false;
                        self.panel = None;
                        self.message.clear();
                    }
                });
                ui.add_space(7.);
                if !self.message.is_empty() {
                    ui.label(&self.message);
                }
            });
            egui::TopBottomPanel::bottom("progress").show(ctx, |ui| {
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    let mut pos = self.state.place.index + 1;
                    if ui
                        .add_enabled(pos > 1, egui::Button::new("← Previous"))
                        .clicked()
                    {
                        self.go(pos - 2, 0., true)
                    }
                    ui.spacing_mut().slider_width = (ui.available_width() - 200.).max(60.);
                    if ui
                        .add(egui::Slider::new(&mut pos, 1..=self.book.count))
                        .changed()
                    {
                        self.go(pos - 1, 0., true)
                    }
                    ui.label(format!("of {}", self.book.count));
                    if ui
                        .add_enabled(pos < self.book.count, egui::Button::new("Next →"))
                        .clicked()
                    {
                        self.go(pos, 0., true)
                    }
                });
                ui.add_space(6.);
            });
        } else {
            egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .small_button("☰")
                        .on_hover_text("Controls (Esc or right-click)")
                        .clicked()
                    {
                        self.controls = true;
                    }
                    let fraction = if self.extent > 0. {
                        self.state.place.offset / self.extent
                    } else {
                        1.
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.weak(format!(
                            "{:.1}%",
                            100. * (index as f32 + fraction) / self.book.count as f32
                        ));
                    });
                });
            });
        }
        if let Some(panel) = self.panel {
            self.sidebar(ctx, panel)
        }
        self.step_search(ctx);
        egui::CentralPanel::default().show(ctx, |ui| self.reading(ui));
        self.show_lightbox(ctx);
        if let Some(start) = self.bench {
            self.frames += 1;
            if self.frames == 2 {
                if let Some(error) = self.textures.values().find_map(|r| r.as_ref().err()) {
                    eprintln!("Image failed: {error}");
                    std::process::exit(2)
                }
                println!(
                    "Native section rendered in {:.2} ms, {} blocks, {} images",
                    start.elapsed().as_secs_f64() * 1000.,
                    self.section.blocks.len(),
                    self.textures.len()
                );
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
        }
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(path) = &self.save
            && let Err(e) = crate::device::close_reader(&self.path, path, &mut self.state)
        {
            crate::ui::message(&format!("Unable to save reading position and notes: {e:#}"))
        }
    }
}
fn reader_fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let mut family = fonts.families[&egui::FontFamily::Proportional].clone();
    let dir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_default()).join("Fonts");
    for name in ["times.ttf", "Nirmala.ttf", "msyh.ttc"] {
        if let Ok(bytes) = std::fs::read(dir.join(name)) {
            fonts
                .font_data
                .insert(name.into(), egui::FontData::from_owned(bytes).into());
            if name == "times.ttf" {
                family.insert(0, name.into())
            } else {
                family.push(name.into());
                fonts
                    .families
                    .get_mut(&egui::FontFamily::Proportional)
                    .unwrap()
                    .push(name.into())
            }
        }
    }
    for (style, file) in [
        ("Bold", "timesbd.ttf"),
        ("Italic", "timesi.ttf"),
        ("BoldItalic", "timesbi.ttf"),
    ] {
        let mut faces = family.clone();
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(file.into(), egui::FontData::from_owned(bytes).into());
            faces.insert(0, file.into());
        }
        fonts
            .families
            .insert(egui::FontFamily::Name(style.into()), faces);
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("Book".into()), family);
    fonts
}
fn calibre_settings() -> Option<serde_json::Value> {
    let root = PathBuf::from(std::env::var_os("APPDATA")?);
    let bytes = std::fs::read(root.join("calibre/viewer-webengine.json")).ok()?;
    let mut settings: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    Some(settings["session_data"].take())
}
pub fn run(path: Option<&Path>, mut start: Instant, test: bool) -> Result<()> {
    let reflows = |p: &Path| !matches!(crate::ext(p).as_str(), "pdf" | "cbz");
    let mut engine = if path.is_none_or(reflows) {
        paged::Engine::new()
            .map_err(|e| eprintln!("Layout engine unavailable: {e:#}"))
            .ok()
    } else {
        None
    };
    let path = match path {
        Some(p) => p.to_owned(),
        None => {
            if test {
                println!("warm");
                std::io::Write::flush(&mut std::io::stdout())?
            }
            let line = if let Some(e) = &mut engine {
                e.wait_for_path()?
            } else {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                line
            };
            if line.is_empty() {
                return Ok(());
            }
            start = Instant::now();
            serde_json::from_str(&line)?
        }
    };
    // A preloaded WebView owns a Windows event loop. Keep fixed-layout
    // rendering in a fresh process if a pipe client sends it a PDF or comic.
    if engine.is_some() && !reflows(&path) {
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .arg(if test { "--bench-reader" } else { "open" })
            .arg(&path)
            .spawn()?;
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(child.id());
        }
        let status = child.wait()?;
        anyhow::ensure!(status.success(), "Fixed-layout reader failed");
        return Ok(());
    }
    let mut book =
        Publication::open(&path).with_context(|| format!("Cannot read {}", path.display()))?;
    let save = if test {
        None
    } else {
        Some(state::file(&path)?)
    };
    let mut state = save
        .as_deref()
        .map(State::load)
        .transpose()?
        .unwrap_or_default();
    if !test && let Err(e) = crate::device::open_reader(&path, &mut state) {
        crate::ui::message(&format!(
            "Using local notes. Could not load device annotations. {e:#}"
        ));
    }
    state.place.index = state.place.index.min(book.count - 1);

    if save.as_ref().is_none_or(|p| !p.exists()) {
        if let Some(data) = calibre_settings() {
            if let Some(size) = data["base_font_size"].as_f64() {
                state.size = (size as f32).clamp(8., 80.);
            }
            state.dark = matches!(
                data["current_color_scheme"].as_str(),
                Some("black" | "dark")
            );
        }
    }
    if reflows(&path)
        && let Some(engine) = engine.take()
    {
        return engine.read(book, state, save, path, start, test);
    }
    drop(engine);
    let fonts = reader_fonts();
    let section = book.section(state.place.index)?;
    let title = format!("{} — E-book viewer — Leaf", book.title);
    if test {
        anyhow::ensure!(!section.blocks.is_empty(), "First section is empty");
    }
    let reader = Reader {
        book,
        section,
        textures: HashMap::new(),
        restore: Some(state.place.offset),
        image_base: state.size,
        end_on_load: false,
        state,
        save,
        panel: None,
        jump: None,
        history: vec![],
        query: String::new(),
        hits: vec![],
        search: None,
        path,
        pdf_text: None,
        extracting: None,
        focus: false,
        message: String::new(),
        bench: test.then_some(start),
        frames: 0,
        controls: false,
        extent: 0.,
        page_height: 0.,
        heights: vec![],
        layout: None,
        lightbox: None,
    };
    let opts = eframe::NativeOptions {
        vsync: false,
        viewport: egui::ViewportBuilder::default()
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/viewer.png")).unwrap(),
            )
            .with_inner_size([1050., 680.])
            .with_maximized(true)
            .with_min_inner_size([500., 350.]),
        ..Default::default()
    };
    eframe::run_native(
        &title,
        opts,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(fonts);
            Ok(Box::new(reader))
        }),
    )
    .map_err(|e| anyhow::anyhow!("Native reader failed: {e}"))
}

pub fn scan() -> Result<()> {
    let rows = crate::library::load()?;
    let mut good = 0;
    for row in &rows {
        let check = std::panic::catch_unwind(|| -> Result<()> {
            let mut doc = Publication::open(&row.path)?;
            let first = doc.section(0)?;
            anyhow::ensure!(!first.blocks.is_empty(), "Empty first section");
            for b in first.blocks {
                if let Some(src) = b.image {
                    doc.image(0, &src)?;
                }
            }
            Ok(())
        })
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Reader failed")));
        match check {
            Ok(()) => good += 1,
            Err(e) => eprintln!("{} {}: {e:#}", row.id, row.format),
        }
    }
    println!(
        "Decoded first section of {good} of {} library files",
        rows.len()
    );
    Ok(())
}
