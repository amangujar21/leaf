use super::*;
use anyhow::{Context, bail};
use ego_tree::iter::Edge;
use scraper::{Html, Node, Selector};
use std::{fs, io::Read};

pub(crate) struct Document {
    pub title: String,
    pub parts: Vec<String>,
}

fn valid(c: char) -> bool {
    (c >= ' ' || matches!(c, '\t' | '\r' | '\n')) && !matches!(c, '\u{fffe}' | '\u{ffff}')
}

// Rebuild from a small element allowlist. Never fetch links or copy executable attributes.
fn html(source: &str) -> Result<(Option<String>, String)> {
    let dom = Html::parse_document(source);
    let title = dom
        .select(&Selector::parse("title").unwrap())
        .next()
        .map(|t| t.text().collect::<String>())
        .filter(|s| !s.trim().is_empty());
    let body = dom
        .select(&Selector::parse("body").unwrap())
        .next()
        .context("Missing HTML body")?;
    let mut out = String::new();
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
            Node::Text(t) if open => out.push_str(&escape(&**t)),
            Node::Element(e) => match e.name() {
                "script" | "style" | "template" | "iframe" | "object" | "noscript" | "svg"
                | "math"
                    if open =>
                {
                    skip = Some(node.id())
                }
                "img" if open => out.push_str(&escape(e.attr("alt").unwrap_or(""))),
                "br" | "hr" if open => out.push_str(&format!("<{}/>", e.name())),
                tag @ ("section" | "article" | "p" | "div" | "span" | "strong" | "b" | "i"
                | "em" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "li" | "ol"
                | "blockquote" | "pre" | "code" | "sub" | "sup" | "table" | "thead"
                | "tbody" | "tr" | "th" | "td" | "u" | "s" | "del" | "figure"
                | "figcaption") => {
                    out.push('<');
                    if !open {
                        out.push('/')
                    }
                    out.push_str(tag);
                    if open
                        && (e.attr("align") == Some("center")
                            || e.attr("style")
                                .is_some_and(|v| v.replace(' ', "").contains("text-align:center")))
                    {
                        out.push_str(r#" style="text-align:center""#);
                    }
                    out.push('>');
                }
                _ => {}
            },
            _ => {}
        }
    }
    Ok((title, out))
}

fn paragraphs(text: &str) -> String {
    text.lines()
        .map(|line| format!("<p>{}</p>", escape(line)))
        .collect()
}

fn office(input: &Path, docx: bool) -> Result<String> {
    let mut zip = zip::ZipArchive::new(File::open(input)?)?;
    let mut xml = String::new();
    zip.by_name(if docx {
        "word/document.xml"
    } else {
        "content.xml"
    })?
    .take((128 << 20) + 1)
    .read_to_string(&mut xml)?;
    ensure!(xml.len() <= 128 << 20, "Office document too large");
    let doc = roxmltree::Document::parse(&xml)?;
    let mut out = String::new();
    for p in doc
        .descendants()
        .filter(|n| n.is_element() && matches!(n.tag_name().name(), "p" | "h"))
    {
        out.push_str("<p>");
        for n in p.descendants() {
            if n.is_text()
                && (!docx
                    || n.parent_element()
                        .is_some_and(|p| p.tag_name().name() == "t"))
            {
                out.push_str(&escape(n.text().unwrap_or_default()));
            } else if n.is_element() {
                match n.tag_name().name() {
                    "br" | "cr" | "line-break" => out.push_str("<br/>"),
                    "tab" => out.push('\t'),
                    "s" if !docx => out.push(' '),
                    _ => {}
                }
            }
        }
        out.push_str("</p>");
    }
    Ok(out)
}

pub(crate) fn read(input: &Path) -> Result<Document> {
    let mut title = input
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut parts = Vec::new();
    let kind = ext(input);
    match kind.as_str() {
        "epub" => {
            let mut book = Book::open(input)?;
            title = book.title.clone();
            for name in book.spine.clone() {
                let data = book.read(&name)?;
                parts.push(html(std::str::from_utf8(&data)?)?.1);
            }
        }
        "txt" => parts.push(paragraphs(&fs::read_to_string(input)?)),
        "md" | "markdown" | "html" | "htm" | "xhtml" => {
            let mut source = fs::read_to_string(input)?;
            if matches!(kind.as_str(), "md" | "markdown") {
                let mut rendered = String::new();
                pulldown_cmark::html::push_html(
                    &mut rendered,
                    pulldown_cmark::Parser::new_ext(
                        &source,
                        pulldown_cmark::Options::ENABLE_TABLES,
                    ),
                );
                source = rendered;
            }
            let (name, body) = html(&source)?;
            if let Some(name) = name {
                title = name
            }
            parts.push(body)
        }
        "mobi" | "prc" | "azw" | "azw3" => {
            let book = mobi::load_bytes(&fs::read(input)?)?;
            ensure!(
                !book.is_encrypted(),
                "Encrypted Kindle books are unsupported"
            );
            for part in mobi::parse_rawml(&book)?.markup {
                parts.push(html(std::str::from_utf8(&part.data)?.trim_end_matches('\0'))?.1);
            }
        }
        "pdf" => {
            let text = pdf_extract::extract_text(input)?;
            for page in text.split('\x0c').filter(|s| !s.trim().is_empty()) {
                parts.push(paragraphs(
                    &page.chars().filter(|&c| valid(c)).collect::<String>(),
                ));
            }
        }
        "docx" | "odt" => parts.push(office(input, kind == "docx")?),
        "fb2" => {
            let xml = fs::read_to_string(input)?;
            let doc = roxmltree::Document::parse(&xml)?;
            for node in doc.descendants().filter(|n| n.is_element()) {
                match node.tag_name().name() {
                    "book-title" => {
                        if let Some(t) = node.text() {
                            title = t.to_owned()
                        }
                    }
                    "body" => parts.push(html(&xml[node.range()])?.1),
                    _ => {}
                }
            }
        }
        _ => bail!(
            "Unsupported native input .{kind}. Choose EPUB, PDF, MOBI, AZW3, AZW, PRC, DOCX, ODT, FB2, Markdown, HTML or TXT"
        ),
    }
    ensure!(
        title.chars().all(valid) && parts.iter().all(|s| s.chars().all(valid)),
        "Invalid XML character"
    );
    ensure!(
        (kind == "pdf" && parts.is_empty())
            || parts.iter().any(|s| s.split('>').any(|t| !t
                .split('<')
                .next()
                .unwrap_or_default()
                .trim()
                .is_empty())),
        "No readable text found. Scanned pages require OCR."
    );
    Ok(Document { title, parts })
}

pub(super) fn export(input: &Path, dest: &Path, settings: &super::Settings) -> Result<()> {
    let doc = read(input)?;
    ensure!(
        !doc.parts.is_empty(),
        "No readable text found. Try EPUB for single JPEG scans or use OCR."
    );
    let title = escape(&doc.title);
    let style = settings.style();
    let kind = ext(dest);
    let mut out = BufWriter::new(File::create(dest)?);
    if matches!(kind.as_str(), "html" | "htm" | "xhtml") {
        write!(
            out,
            r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><meta charset="utf-8"/><title>{title}</title>{style}</head><body>"#
        )?;
        for part in doc.parts {
            write!(out, "<section>{part}</section>")?
        }
        write!(out, "</body></html>")?;
        return Ok(out.flush()?);
    }
    let mut text = Vec::new();
    for part in doc.parts {
        write_text(format!("<body>{part}</body>").as_bytes(), &mut text)?;
    }
    let text = String::from_utf8(text)?;
    match kind.as_str() {
        "pdf" => super::pdf::write(&text, &mut out, settings)?,
        "txt" => out.write_all(text.as_bytes())?,
        "rtf" => {
            out.write_all(br"{\rtf1\ansi\uc1 ")?;
            for unit in text.encode_utf16() {
                match unit {
                    10 => out.write_all(b"\\par\n")?,
                    9 => out.write_all(br"\tab ")?,
                    13 => {}
                    92 | 123 | 125 => out.write_all(&[92, unit as u8])?,
                    32..=126 => out.write_all(&[unit as u8])?,
                    _ => write!(out, "\\u{}?", unit as i16)?,
                }
            }
            out.write_all(b"}")?;
        }
        "fb2" => {
            write!(
                out,
                r#"<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><description><title-info><genre>other</genre><author><nickname>Unknown</nickname></author><book-title>{title}</book-title><lang>und</lang></title-info><document-info><author><nickname>Leaf</nickname></author><date>{}</date><id>leaf-{}</id><version>1.0</version></document-info></description><body><section>"#,
                time::OffsetDateTime::now_utc().date(),
                time::OffsetDateTime::now_utc().unix_timestamp_nanos()
            )?;
            for line in text.lines() {
                if line.is_empty() {
                    write!(out, "<empty-line/>")?
                } else {
                    write!(out, "<p>{}</p>", escape(line))?
                }
            }
            write!(out, "</section></body></FictionBook>")?;
        }
        "docx" | "odt" => write_office(&mut out, &text, kind == "docx")?,
        _ => bail!("Unsupported output .{kind}"),
    }
    Ok(out.flush()?)
}

fn write_office(out: &mut BufWriter<File>, text: &str, docx: bool) -> Result<()> {
    let mut zip = ZipWriter::new(out);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    if docx {
        zip.start_file("[Content_Types].xml", opts)?;
        write!(
            zip,
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
        )?;
        zip.start_file("_rels/.rels", opts)?;
        write!(
            zip,
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#
        )?;
        zip.start_file("word/document.xml", opts)?;
        write!(
            zip,
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>"#
        )?;
        for line in text.lines() {
            write!(
                zip,
                r#"<w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#,
                escape(line)
            )?;
        }
        write!(zip, "</w:body></w:document>")?;
    } else {
        let mime = "application/vnd.oasis.opendocument.text";
        zip.start_file(
            "mimetype",
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(mime.as_bytes())?;
        zip.start_file("META-INF/manifest.xml", opts)?;
        write!(
            zip,
            r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2"><manifest:file-entry manifest:full-path="/" manifest:media-type="{mime}"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#
        )?;
        zip.start_file("content.xml", opts)?;
        write!(
            zip,
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:text>"#
        )?;
        for line in text.lines() {
            write!(zip, "<text:p>{}</text:p>", escape(line))?
        }
        write!(
            zip,
            "</office:text></office:body></office:document-content>"
        )?;
    }
    zip.finish()?;
    Ok(())
}
