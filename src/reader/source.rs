use crate::{
    book::{Book, decoded, resolve},
    convert::prose,
    ext,
};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui::ColorImage;
use ego_tree::iter::Edge;
use hayro::hayro_syntax::Pdf;
use scraper::{Html, Node, Selector};
use std::{
    collections::HashMap,
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

pub enum Source {
    Epub(Box<Book>),
    Text(Vec<String>),
    Pdf(Box<Pdf>),
    Comic(Box<zip::ZipArchive<File>>, Vec<String>),
}
pub struct Publication {
    pub title: String,
    pub contents: Vec<(String, usize, String)>,
    pub count: usize,
    pub(super) source: Source,
}
#[derive(Default)]
pub struct Block {
    pub text: String,
    pub heading: bool,
    pub level: u8,
    pub centered: bool,
    pub runs: Vec<(usize, bool, bool)>,
    pub image: Option<String>,
    pub links: Vec<(String, String)>,
}
#[derive(Default)]
pub struct Section {
    pub blocks: Vec<Block>,
    pub anchors: HashMap<String, usize>,
}
fn parse(html: &str) -> Section {
    // In XHTML a self-closing title is empty, but an HTML parser consumes the rest as title text.
    let html = html
        .replace("<title/>", "<title></title>")
        .replace("<title />", "<title></title>");
    let dom = Html::parse_document(&html);
    let mut section = Section::default();
    let Some(body) = dom.select(&Selector::parse("body").unwrap()).next() else {
        return section;
    };
    let mut block = Block::default();
    let flush = |section: &mut Section, b: &mut Block| {
        if !b.text.trim().is_empty() || b.image.is_some() || !b.links.is_empty() {
            let end = b.text.trim_end_matches(' ').len();
            b.text.truncate(end);
            b.runs.retain(|r| r.0 < end);
            section.blocks.push(std::mem::take(b));
        }
    };
    let mut skip = None;
    for edge in body.traverse() {
        let (node, open) = match edge {
            Edge::Open(n) => (n, true),
            Edge::Close(n) => (n, false),
        };
        if let Some(id) = skip {
            if !open && node.id() == id {
                skip = None
            }
            continue;
        }
        match node.value() {
            Node::Text(t) if open => {
                let (mut bold, mut italic) = (false, false);
                for el in node.ancestors().filter_map(scraper::ElementRef::wrap) {
                    match el.value().name() {
                        "b" | "strong" => bold = true,
                        "i" | "em" | "cite" => italic = true,
                        _ => {}
                    }
                }
                if block
                    .runs
                    .last()
                    .is_none_or(|&(_, b, i)| b != bold || i != italic)
                {
                    block.runs.push((block.text.len(), bold, italic));
                }
                for c in t.chars() {
                    if c.is_ascii_whitespace() {
                        if !block.text.is_empty() && !block.text.ends_with(' ') {
                            block.text.push(' ')
                        }
                    } else {
                        block.text.push(c)
                    }
                }
            }
            Node::Element(e) => {
                let tag = e.name();
                if open
                    && (matches!(
                        tag,
                        "script" | "style" | "template" | "iframe" | "object" | "noscript"
                    ) || e.attr("hidden").is_some())
                {
                    skip = Some(node.id());
                    continue;
                }
                let heading = matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
                if heading
                    || matches!(
                        tag,
                        "p" | "div"
                            | "section"
                            | "article"
                            | "li"
                            | "tr"
                            | "blockquote"
                            | "pre"
                            | "figure"
                            | "figcaption"
                            | "br"
                            | "hr"
                    )
                {
                    flush(&mut section, &mut block);
                    block.heading = open && heading;
                    if block.heading {
                        block.level = tag.as_bytes()[1] - b'0';
                    }
                    if open {
                        block.centered = e.attr("align") == Some("center")
                            || e.attr("style")
                                .is_some_and(|v| v.replace(' ', "").contains("text-align:center"));
                    }
                }
                if !open {
                    continue;
                }
                if let Some(id) = e.attr("id").or_else(|| e.attr("name")) {
                    section.anchors.insert(id.to_owned(), section.blocks.len());
                }
                match tag {
                    "li" => block.text.push_str("• "),
                    "td" | "th" => block.text.push(' '),
                    "a" => {
                        if let Some(href) = e.attr("href") {
                            let label = scraper::ElementRef::wrap(node)
                                .unwrap()
                                .text()
                                .collect::<String>();
                            block.links.push((label, href.to_owned()));
                        }
                    }
                    "img" | "image" | "svg:image" => {
                        flush(&mut section, &mut block);
                        block.image = e
                            .attr("src")
                            .or_else(|| {
                                e.attrs()
                                    .find(|(k, _)| *k == "href" || *k == "xlink:href")
                                    .map(|(_, v)| v)
                            })
                            .map(String::from);
                        block.text = e.attr("alt").unwrap_or_default().to_owned();
                        flush(&mut section, &mut block);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    flush(&mut section, &mut block);
    section
}
// Relative chapter length: visible characters, with each picture worth 1000.
fn weight(html: &str) -> usize {
    let start = html.find("<body").unwrap_or(0);
    let mut rest = &html[start..];
    let mut total = 0;
    while let Some(i) = rest.find('<') {
        total += letters(&rest[..i]);
        rest = &rest[i..];
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|e| e + 3)
        } else {
            let name = rest[1..]
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or("");
            match name {
                "img" | "svg" => {
                    total += 1000;
                    rest.find('>').map(|e| e + 1)
                }
                "script" | "style" => rest.find(&format!("</{name}")),
                _ => rest.find('>').map(|e| e + 1),
            }
        };
        let Some(end) = end else { return total };
        rest = &rest[end..];
    }
    total + letters(rest)
}
fn letters(text: &str) -> usize {
    let mut entity = false;
    text.chars()
        .filter(|&c| {
            if entity {
                entity = c != ';';
                return false;
            }
            entity = c == '&';
            !c.is_whitespace()
        })
        .count()
}
impl Publication {
    pub fn weights(&mut self) -> Vec<usize> {
        match &mut self.source {
            Source::Epub(book) => (0..self.count)
                .map(|i| {
                    let name = book.spine[i].clone();
                    if book.types[&name].starts_with("image/") {
                        return 1000;
                    }
                    book.read(&name)
                        .map(|d| weight(&String::from_utf8_lossy(&d)))
                        .unwrap_or_default()
                })
                .collect(),
            Source::Text(parts) => parts.iter().map(|p| weight(p)).collect(),
            _ => vec![1; self.count],
        }
    }
    pub fn open(path: &Path) -> Result<Self> {
        let mut title = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut contents = vec![];
        let (source, count) = match ext(path).as_str() {
            "epub" => {
                let mut book = Book::open(path)?;
                title = book.title.clone();
                for (label, name, id) in book.chapters().unwrap_or_default() {
                    if let Some(i) = book.spine.iter().position(|n| *n == name) {
                        contents.push((label, i, id))
                    }
                }
                let count = book.spine.len();
                (Source::Epub(Box::new(book)), count)
            }
            "pdf" => {
                let pdf = Pdf::new(std::fs::read(path)?)
                    .map_err(|e| anyhow::anyhow!("Cannot open PDF: {e:?}"))?;
                let count = pdf.pages().len();
                (Source::Pdf(Box::new(pdf)), count)
            }
            "cbz" => {
                let zip = zip::ZipArchive::new(File::open(path)?)?;
                let mut names: Vec<_> = zip
                    .file_names()
                    .filter(|n| {
                        matches!(
                            ext(Path::new(n)).as_str(),
                            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp"
                        )
                    })
                    .map(String::from)
                    .collect();
                names.sort_by_cached_key(|n| n.to_lowercase());
                let count = names.len();
                (Source::Comic(Box::new(zip), names), count)
            }
            _ => {
                let doc = prose::read(path)?;
                title = doc.title;
                let count = doc.parts.len();
                (Source::Text(doc.parts), count)
            }
        };
        ensure!(count > 0, "No readable pages");
        if contents.is_empty() {
            let unit = if matches!(source, Source::Pdf(_) | Source::Comic(..)) {
                "Page"
            } else {
                "Section"
            };
            contents = (0..count)
                .map(|i| (format!("{unit} {}", i + 1), i, String::new()))
                .collect();
        }
        Ok(Self {
            title,
            contents,
            count,
            source,
        })
    }
    pub fn target(&self, index: usize, href: &str) -> Option<(usize, String)> {
        let Source::Epub(book) = &self.source else {
            return None;
        };
        let name = resolve(&book.spine[index], href).ok()?;
        let anchor = href
            .split_once('#')
            .and_then(|(_, id)| decoded(id).ok())
            .unwrap_or_default();
        Some((book.spine.iter().position(|n| *n == name)?, anchor))
    }
    pub fn section(&mut self, index: usize) -> Result<Section> {
        Ok(match &mut self.source {
            Source::Epub(book) => {
                let name = book.spine[index].clone();
                if book.types[&name].starts_with("image/") && !name.ends_with(".svg") {
                    return Ok(page());
                }
                parse(std::str::from_utf8(&book.read(&name)?)?)
            }
            Source::Text(parts) => parse(&parts[index]),
            _ => page(),
        })
    }
    pub fn image(&mut self, index: usize, href: &str) -> Result<ColorImage> {
        let bytes = match &mut self.source {
            Source::Pdf(pdf) => {
                let page = &pdf.pages()[index];
                let (w, h) = page.render_dimensions();
                ensure!(
                    w.is_finite() && h.is_finite() && w > 0. && h > 0.,
                    "Invalid PDF dimensions"
                );
                let scale = 2400. / w.max(h);
                let pix = hayro::render(
                    page,
                    &hayro::RenderCache::new(),
                    &Default::default(),
                    &Default::default(),
                    &hayro::PixmapSettings {
                        x_scale: scale,
                        y_scale: scale,
                        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
                    },
                );
                return Ok(ColorImage::from_rgba_premultiplied(
                    [pix.width() as usize, pix.height() as usize],
                    pix.data_as_u8_slice(),
                ));
            }
            Source::Comic(zip, names) => {
                let entry = zip.by_name(&names[index])?;
                let mut data = vec![];
                entry.take((128 << 20) + 1).read_to_end(&mut data)?;
                ensure!(data.len() <= 128 << 20, "Image too large");
                data
            }
            Source::Epub(book) => book.read(&resolve(&book.spine[index], href)?)?,
            _ => bail!("No embedded image"),
        };
        let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(192 << 20);
        reader.limits(limits);
        let img = reader.decode().context("Unsupported illustration")?;
        let img = if img.width().max(img.height()) > 3072 {
            img.thumbnail(3072, 3072)
        } else {
            img
        };
        Ok(ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            &img.to_rgba8(),
        ))
    }
}
fn page() -> Section {
    Section {
        blocks: vec![Block {
            image: Some(String::new()),
            ..Default::default()
        }],
        ..Default::default()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_pages_and_links() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("story.txt");
        std::fs::write(&input, "Read this page.\n".repeat(80))?;
        let pdf = dir.path().join("story.pdf");
        crate::convert::convert(&input, &pdf)?;
        let mut doc = Publication::open(&pdf)?;
        assert!(doc.count > 1);
        let raster = doc.image(1, "")?;
        assert!(raster.pixels.iter().any(|p| p.r() < 120));
        let epub = dir.path().join("story.epub");
        crate::convert::convert(&input, &epub)?;
        let mut doc = Publication::open(&epub)?;
        assert_eq!(doc.target(0, "#part%201"), Some((0, "part 1".into())));
        assert!(doc.target(0, "https://example.org").is_none());
        assert!(
            doc.section(0)?
                .blocks
                .iter()
                .any(|b| b.text.contains("Read this page."))
        );
        Ok(())
    }
    #[test]
    fn chapter_weights() {
        assert_eq!(
            weight(
                "<title>no</title><body><style>p{}</style><p>a b&amp;c <!-- x > --><img src='i'/></p></body>"
            ),
            1004
        );
    }
    #[test]
    fn xhtml_cover_variants() {
        for html in [
            r#"<head><title/></head><body><img src="cover.jpg"/></body>"#,
            r#"<body><svg:svg><svg:image xlink:href="cover.jpg"/></svg:svg></body>"#,
        ] {
            assert_eq!(parse(html).blocks[0].image.as_deref(), Some("cover.jpg"));
        }
    }
    #[test]
    fn emphasis() {
        let s = parse(
            "<h2 align='center'>Title</h2><p>  A <strong>bold <em>word</em></strong> &amp; more&nbsp;text</p>",
        );
        assert!(s.blocks[0].centered);
        assert_eq!(s.blocks[0].level, 2);
        assert_eq!(s.blocks[1].text, "A bold word & more\u{a0}text");
        assert_eq!(
            s.blocks[1].runs,
            [
                (0, false, false),
                (2, true, false),
                (7, true, true),
                (11, false, false)
            ]
        );
    }
    #[test]
    fn markup() {
        let s = parse(
            r##"<style>hidden</style><h1 id="here">Part &amp; I</h1><p>Read <a href="#here">again</a></p><script>bad()</script><svg xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="cover.jpg"/></svg>"##,
        );
        assert_eq!(s.anchors["here"], 0);
        assert!(s.blocks[0].heading);
        assert_eq!(s.blocks[0].text, "Part & I");
        assert_eq!(s.blocks[1].text, "Read again");
        assert_eq!(s.blocks[1].links[0].1, "#here");
        assert_eq!(s.blocks[2].image.as_deref(), Some("cover.jpg"));
        assert_eq!(s.blocks.len(), 3);
    }
}
