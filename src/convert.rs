use crate::{book::Book, ext};
use anyhow::{Result, ensure};
use quick_xml::{
    Reader,
    escape::{escape, unescape},
    events::Event,
};
use std::{
    fs::File,
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

pub mod settings;
use settings::Settings;
#[cfg(test)]
pub fn convert(input: &Path, output: &Path) -> Result<&'static str> {
    configured(input, output, &Settings::default())
}
pub fn configured(input: &Path, output: &Path, settings: &Settings) -> Result<&'static str> {
    ensure!(!output.exists(), "Choose a new output filename");
    let dir = output
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = tempfile::tempdir_in(dir)?;
    let dest = temp.path().join(format!("book.{}", ext(output)));
    let source = ext(input);
    let target = ext(output);
    ensure!(
        matches!(
            target.as_str(),
            "epub"
                | "pdf"
                | "txt"
                | "html"
                | "htm"
                | "xhtml"
                | "docx"
                | "fb2"
                | "odt"
                | "rtf"
                | "mobi"
                | "azw3"
        ),
        "Unsupported output .{target}. Choose EPUB, PDF, TXT, HTML, XHTML, DOCX, ODT, FB2, RTF, MOBI or AZW3"
    );
    std::panic::catch_unwind(|| -> Result<()> {
        match (source.as_str(), target.as_str()) {
            ("epub", "txt") => extract(input, &dest),
            ("epub", "epub") => {
                Book::open(input)?;
                std::fs::copy(input, &dest)?;
                Ok(())
            }
            (_, "azw3" | "mobi") => {
                let intermediate = temp.path().join("source.epub");
                let epub = if source == "epub" {
                    input
                } else {
                    to_epub(input, &intermediate, settings)?;
                    &intermediate
                };
                epub3_kindle::file::convert(epub, &dest, &Default::default())?;
                Ok(())
            }
            (_, "epub") => to_epub(input, &dest, settings),
            _ => prose::export(input, &dest, settings),
        }
    })
    .map_err(|_| anyhow::anyhow!("The Rust converter could not parse this book"))??;
    // Both paths are in the destination directory. Never replace a file created mid-job.
    ensure!(dest.is_file(), "Converter produced no book");
    tempfile::TempPath::try_from_path(dest)?.persist_noclobber(output)?;
    Ok("Rust")
}

mod pdf;
pub(crate) mod prose;
fn to_epub(input: &Path, dest: &Path, settings: &Settings) -> Result<()> {
    let book = if ext(input) == "txt" {
        None
    } else {
        Some(prose::read(input)?)
    };
    let scans = if ext(input) == "pdf" && book.as_ref().is_some_and(|b| b.parts.is_empty()) {
        Some(pdf_extract::Document::load(input)?)
    } else {
        None
    };
    package(input, dest, book, scans.as_ref(), settings)
}
fn package(
    input: &Path,
    dest: &Path,
    body: Option<prose::Document>,
    scans: Option<&pdf_extract::Document>,
    settings: &Settings,
) -> Result<()> {
    let mut zip = ZipWriter::new(BufWriter::new(File::create(dest)?));
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(settings.compression.into()));
    zip.start_file(
        "mimetype",
        SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
    )?;
    zip.write_all(b"application/epub+zip")?;
    zip.start_file("META-INF/container.xml", opts)?;
    write!(
        zip,
        r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#
    )?;
    let fallback = input.file_stem().unwrap_or_default().to_string_lossy();
    let title = escape(
        body.as_ref()
            .map_or(fallback.as_ref(), |b| b.title.as_str()),
    );
    let mut manifest = String::new();
    if let Some(pdf) = scans {
        let pages = pdf.get_pages();
        ensure!(!pages.is_empty(), "PDF contains no pages");
        for (i, id) in pages {
            let images = pdf.get_page_images(id)?;
            let ops = pdf.get_and_decode_page_content(id)?;
            ensure!(
                images.len() == 1
                    && images[0].content.starts_with(&[0xff, 0xd8, 0xff])
                    && images[0].width >= 400
                    && images[0].height >= 400
                    && ops
                        .operations
                        .iter()
                        .rev()
                        .find(|op| op.operator != "Q")
                        .is_some_and(|op| op.operator == "Do")
                    && ops
                        .operations
                        .iter()
                        .filter(|op| op.operator == "Do")
                        .count()
                        == 1,
                "Page {i} requires OCR or rendering. Only single JPEG scans are supported"
            );
            zip.start_file(
                format!("page{i}.jpg"),
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )?;
            zip.write_all(images[0].content)?;
            manifest +=
                &format!(r#"<item id="img{i}" href="page{i}.jpg" media-type="image/jpeg"/>"#);
        }
    }
    let mut spine = String::new();
    let mut nav = String::new();
    let mut count = 0;
    let style = settings.style();
    let mut chapter = |content: &str| -> Result<()> {
        count += 1;
        let i = count;
        zip.start_file(format!("part{i}.xhtml"), opts)?;
        write!(
            zip,
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>{title}</title>{style}</head><body>{content}</body></html>"#
        )?;
        manifest += &format!(
            r#"<item id="p{i}" href="part{i}.xhtml" media-type="application/xhtml+xml"/>"#
        );
        spine += &format!(r#"<itemref idref="p{i}"/>"#);
        nav += &format!(r#"<li><a href="part{i}.xhtml">Part {i}</a></li>"#);
        Ok(())
    };
    if let Some(pdf) = scans {
        for i in pdf.get_pages().keys() {
            chapter(&format!(
                r#"<div><img style="max-width:100%;height:auto" src="page{i}.jpg" alt="Page {i}"/></div>"#
            ))?;
        }
    } else if let Some(html) = &body {
        for part in &html.parts {
            chapter(part)?;
        }
    } else {
        let mut part = String::new();
        let mut any = false;
        for line in BufReader::new(File::open(input)?).lines() {
            let line = line?;
            ensure!(
                !line
                    .chars()
                    .any(|c| c < ' ' && c != '\t' || matches!(c, '\u{fffe}' | '\u{ffff}')),
                "Invalid XML character in text"
            );
            part.push_str("<p style=\"white-space:pre-wrap\">");
            part.push_str(&escape(&line));
            part.push_str("</p>\n");
            if part.len() >= usize::from(settings.split_kib) * 1024 {
                chapter(&part)?;
                part.clear();
                any = true
            }
        }
        if !part.is_empty() || !any {
            chapter(&part)?
        }
    }
    zip.start_file("nav.xhtml", opts)?;
    write!(
        zip,
        r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><title>Contents</title></head><body><nav epub:type="toc"><ol>{nav}</ol></nav></body></html>"#
    )?;
    zip.start_file("book.opf", opts)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    write!(
        zip,
        r#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="uid">leaf-{now}</dc:identifier><dc:title>{title}</dc:title><dc:language>und</dc:language><meta property="dcterms:modified">{}</meta></metadata><manifest><item id="nav" properties="nav" href="nav.xhtml" media-type="application/xhtml+xml"/>{manifest}</manifest><spine>{spine}</spine></package>"#,
        time::OffsetDateTime::now_utc()
            .replace_nanosecond(0)?
            .format(&time::format_description::well_known::Rfc3339)?
    )?;
    zip.finish()?.flush()?;
    Ok(())
}
fn extract(input: &Path, dest: &Path) -> Result<()> {
    let mut book = Book::open(input)?;
    let mut out = BufWriter::new(File::create(dest)?);
    for name in book.spine.clone() {
        let bytes = book.read(&name)?;
        write_text(&bytes, &mut out)?;
    }
    out.flush()?;
    Ok(())
}
fn write_text(bytes: &[u8], mut out: impl Write) -> Result<()> {
    let mut reader = Reader::from_reader(bytes);
    let mut body = false;
    loop {
        match reader.read_event()? {
            Event::Start(n) if matches!(n.local_name().as_ref(), b"script" | b"style") => {
                reader.read_to_end(n.name())?;
            }
            Event::Start(n) if n.local_name().as_ref() == b"body" => body = true,
            Event::End(n) if n.local_name().as_ref() == b"body" => body = false,
            Event::End(n)
                if body
                    && matches!(
                        n.local_name().as_ref(),
                        b"p" | b"div"
                            | b"li"
                            | b"h1"
                            | b"h2"
                            | b"h3"
                            | b"h4"
                            | b"h5"
                            | b"h6"
                            | b"tr"
                            | b"pre"
                    ) =>
            {
                writeln!(out)?
            }
            Event::Empty(n) if body && n.local_name().as_ref() == b"br" => writeln!(out)?,
            Event::Text(t) if body => out.write_all(t.decode()?.as_bytes())?,
            Event::CData(t) if body => out.write_all(t.decode()?.as_bytes())?,
            Event::GeneralRef(t) if body => {
                write!(out, "{}", unescape(&format!("&{};", t.decode()?))?)?
            }
            Event::Eof => break,
            _ => {}
        }
    }
    writeln!(out)?;
    Ok(())
}

// Process sequentially so peak memory does not grow with the selection size.
#[cfg(test)]
pub fn batch(
    jobs: &[(std::path::PathBuf, std::path::PathBuf)],
    report: impl FnMut(&Path, anyhow::Error),
) -> usize {
    batch_with(&Settings::default(), jobs, report)
}
pub fn batch_with(
    settings: &Settings,
    jobs: &[(std::path::PathBuf, std::path::PathBuf)],
    mut report: impl FnMut(&Path, anyhow::Error),
) -> usize {
    let mut saved = 0;
    for (input, dest) in jobs {
        match configured(input, dest, settings) {
            Ok(_) => saved += 1,
            Err(e) => report(input, e),
        }
    }
    saved
}
