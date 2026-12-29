use anyhow::{Context, Result, ensure};
use roxmltree::{Document, ParsingOptions};
use std::{collections::HashMap, fs::File, io::Read, path::Path};
use url::Url;
use zip::ZipArchive;

pub struct Book {
    zip: ZipArchive<File>,
    pub title: String,
    pub authors: String,
    pub spine: Vec<String>,
    pub types: HashMap<String, String>,
    pub toc: Option<String>,
}
pub fn decoded(s: &str) -> Result<String> {
    Ok(percent_encoding::percent_decode_str(s)
        .decode_utf8()?
        .into_owned())
}
fn resource(zip: &mut ZipArchive<File>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let mut entry = zip
        .by_name(name)
        .with_context(|| format!("Missing {name}"))?;
    ensure!(entry.size() <= limit, "Resource too large: {name}");
    let mut data = Vec::with_capacity(entry.size() as usize);
    (&mut entry).take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "Invalid size");
    Ok(data)
}
fn xml(s: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(
        s,
        ParsingOptions {
            allow_dtd: true,
            nodes_limit: 500_000,
            ..Default::default()
        },
    )?)
}
pub fn resolve(base: &str, href: &str) -> Result<String> {
    let mut url = Url::parse("https://book.invalid/")?;
    url.set_path(&base.replace('%', "%25"));
    let target = url.join(href)?;
    ensure!(url.origin() == target.origin(), "External entry");
    decoded(&target.path()[1..])
}
impl Book {
    pub fn open(path: &Path) -> Result<Self> {
        let mut zip = ZipArchive::new(File::open(path)?)?;
        let container =
            String::from_utf8(resource(&mut zip, "META-INF/container.xml", 1024 * 1024)?)?;
        let doc = xml(&container)?;
        let opf = doc
            .descendants()
            .find(|n| n.has_tag_name("rootfile"))
            .and_then(|n| n.attribute("full-path"))
            .context("Missing package")?;
        let data = String::from_utf8(resource(&mut zip, opf, 16 << 20)?)?;
        let package = xml(&data)?;
        let title = package
            .descendants()
            .find(|n| n.has_tag_name("title"))
            .and_then(|n| n.text())
            .unwrap_or("Untitled")
            .to_owned();
        let mut ids = HashMap::new();
        let mut types = HashMap::new();
        let mut toc = None;
        for item in package.descendants().filter(|n| n.has_tag_name("item")) {
            if let (Some(id), Some(href)) = (item.attribute("id"), item.attribute("href")) {
                let Ok(name) = resolve(opf, href) else {
                    continue;
                };
                let mime = item
                    .attribute("media-type")
                    .unwrap_or("application/octet-stream");
                if item
                    .attribute("properties")
                    .unwrap_or("")
                    .split_whitespace()
                    .any(|s| s == "nav")
                    || (toc.is_none() && mime == "application/x-dtbncx+xml")
                {
                    toc = Some(name.clone())
                }
                types.insert(name.clone(), mime.to_owned());
                ids.insert(id, name);
            }
        }
        let spine: Vec<_> = package
            .descendants()
            .filter(|n| n.has_tag_name("itemref"))
            .map(|n| {
                ids.get(n.attribute("idref").unwrap_or(""))
                    .cloned()
                    .context("Broken spine")
            })
            .collect::<Result<_>>()?;
        ensure!(!spine.is_empty(), "Empty spine");
        Ok(Self {
            zip,
            title,
            authors: package
                .descendants()
                .filter(|n| n.has_tag_name("creator"))
                .filter_map(|n| n.text())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" & "),
            spine,
            types,
            toc,
        })
    }
    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        ensure!(self.types.contains_key(name), "Unlisted resource");
        resource(&mut self.zip, name, 128 << 20)
    }
    pub fn chapters(&mut self) -> Result<Vec<(String, String, String)>> {
        let path = self.toc.clone().context("No contents")?;
        let data = String::from_utf8(self.read(&path)?)?;
        let doc = xml(&data)?;
        let mut result = vec![];
        for node in doc.descendants() {
            let (label, href) = if node.has_tag_name("navPoint") {
                (
                    node.children().find(|n| n.has_tag_name("navLabel")),
                    node.children()
                        .find(|n| n.has_tag_name("content"))
                        .and_then(|n| n.attribute("src")),
                )
            } else if node.has_tag_name("a") && node.ancestors().any(|n| n.has_tag_name("nav")) {
                (Some(node), node.attribute("href"))
            } else {
                continue;
            };
            if let (Some(label), Some(href)) = (label, href) {
                let Ok(name) = resolve(&path, href) else {
                    continue;
                };
                let text = label
                    .descendants()
                    .filter(|n| n.is_text())
                    .filter_map(|n| n.text())
                    .collect::<String>();
                if self.types.contains_key(&name) {
                    result.push((
                        text,
                        name,
                        href.split_once('#')
                            .and_then(|(_, id)| decoded(id).ok())
                            .unwrap_or_default(),
                    ))
                }
            }
        }
        Ok(result)
    }
}
