use anyhow::{Context, Result, ensure};
use krilla::{
    Document,
    geom::Point,
    page::PageSettings,
    text::{Font, TextDirection},
};
use std::{fs, io::Write, path::PathBuf};
use ttf_parser::Face;

struct Run {
    font: usize,
    x: f32,
    text: String,
}

fn measure(faces: &[Face<'_>], c: char, size: f32) -> Result<(usize, f32)> {
    for (i, face) in faces.iter().enumerate() {
        if let Some(id) = face.glyph_index(c) {
            return Ok((
                i,
                size * f32::from(face.glyph_hor_advance(id).unwrap_or_default())
                    / f32::from(face.units_per_em()),
            ));
        }
    }
    anyhow::bail!("No installed PDF font for U+{:04X}", c as u32)
}

pub(super) fn write(text: &str, out: &mut impl Write, settings: &super::Settings) -> Result<()> {
    let (w, h) = if settings.letter {
        (612., 792.)
    } else {
        (595., 842.)
    };
    let size = f32::from(settings.font_pt);
    let margin = f32::from(settings.margin_pt);
    let leading = size * f32::from(settings.line_percent) / 100.;
    let width_limit = w - 2. * margin;
    let capacity = ((h - 2. * margin) / leading).floor() as usize;
    let root = PathBuf::from(std::env::var_os("WINDIR").context("Missing Windows directory")?)
        .join("Fonts");
    let data: Vec<_> = [
        "arial.ttf",
        "Nirmala.ttf",
        "seguisym.ttf",
        "msyh.ttc",
        "msgothic.ttc",
        "malgun.ttf",
    ]
    .iter()
    .filter_map(|name| fs::read(root.join(name)).ok())
    .collect();
    ensure!(!data.is_empty(), "Missing Windows fonts");
    let faces = data
        .iter()
        .map(|d| Face::parse(d, 0).ok().context("Cannot read PDF font"))
        .collect::<Result<Vec<_>>>()?;
    let fonts = data
        .iter()
        .map(|d| Font::new(d.clone().into(), 0).context("Cannot embed PDF font"))
        .collect::<Result<Vec<_>>>()?;
    let mut pdf = Document::new();
    let mut lines: Vec<Vec<Run>> = Vec::new();
    let space = measure(&faces, ' ', size)?.1;
    for line in text.trim().lines() {
        let mut row: Vec<Run> = Vec::new();
        let mut x = 0.;
        for word in line.split_whitespace() {
            let width = word
                .chars()
                .try_fold(0., |sum, c| measure(&faces, c, size).map(|(_, w)| sum + w))?;
            if x > 0. && x + space + width > width_limit {
                lines.push(std::mem::take(&mut row));
                x = 0.;
            }
            if let Some(last) = row.last_mut() {
                last.text.push(' ');
                x += space;
            }
            for c in word.chars() {
                let (font, w) = measure(&faces, c, size)?;
                if x + w > width_limit {
                    lines.push(std::mem::take(&mut row));
                    x = 0.;
                }
                if row.last().is_none_or(|r| r.font != font) {
                    row.push(Run {
                        font,
                        x,
                        text: String::new(),
                    });
                }
                row.last_mut().unwrap().text.push(c);
                x += w;
            }
        }
        lines.push(row);
    }
    for rows in lines.chunks(capacity) {
        let mut page = pdf.start_page_with(PageSettings::from_wh(w, h).unwrap());
        let mut surface = page.surface();
        for (i, row) in rows.iter().enumerate() {
            for run in row {
                surface.draw_text(
                    Point::from_xy(margin + run.x, margin + size + leading * i as f32),
                    fonts[run.font].clone(),
                    size,
                    &run.text,
                    false,
                    TextDirection::Auto,
                );
            }
        }
    }
    out.write_all(
        &pdf.finish()
            .map_err(|e| anyhow::anyhow!("PDF creation failed: {e:?}"))?,
    )?;
    Ok(())
}
