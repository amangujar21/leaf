use crate::{
    book::{Book, resolve},
    convert::convert,
};
use std::fs;

#[test]
fn text_round_trip_splits_and_preserves_entities() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("Tom & Jerry.txt");
    let epub = tmp.path().join("out.epub");
    let out = tmp.path().join("out.txt");
    let line = "Chapter <one> & café नमस्ते\n";
    fs::write(&src, line.repeat(12000)).unwrap();
    assert_eq!(convert(&src, &epub).unwrap(), "Rust");
    let mut book = Book::open(&epub).unwrap();
    assert_eq!(book.title, "Tom & Jerry");
    assert!(book.spine.len() > 1);
    assert_eq!(book.chapters().unwrap().len(), book.spine.len());
    convert(&epub, &out).unwrap();
    assert_eq!(
        fs::read_to_string(out).unwrap().matches(line).count(),
        12000
    );
}
#[test]
fn html_preserves_inline_formatting() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("story.html");
    let epub = tmp.path().join("story.epub");
    fs::write(
        &src,
        "<html><body><p>One <em>two</em> &amp; three</p></body></html>",
    )
    .unwrap();
    assert_eq!(convert(&src, &epub).unwrap(), "Rust");
    let mut book = Book::open(&epub).unwrap();
    assert!(
        String::from_utf8(book.read("part1.xhtml").unwrap())
            .unwrap()
            .contains("<em>two</em> &amp; three")
    );
    assert!(book.read("META-INF/container.xml").is_err());
}
#[test]
fn package_relative_paths() {
    assert_eq!(
        resolve("OPS/Text/toc.xhtml", "../A%20B.xhtml#p1").unwrap(),
        "OPS/A B.xhtml"
    );
    assert!(resolve("book.opf", "https://elsewhere.invalid/test").is_err());
}
#[test]
fn failed_conversions_leave_no_partial_file() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("invalid.txt");
    let epub = tmp.path().join("output.epub");
    fs::write(&src, b"bad\0xml").unwrap();
    assert!(convert(&src, &epub).is_err());
    assert!(!epub.exists());
    fs::write(&epub, b"keep").unwrap();
    assert!(convert(&src, &epub).is_err());
    assert_eq!(fs::read(epub).unwrap(), b"keep");
}

#[test]
fn native_prose_round_trips() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("sample.md");
    fs::write(
        &input,
        "# Opening\n\nA **bold** & multilingual café नमस्ते story.\n\nLast sentence.",
    )
    .unwrap();
    for kind in [
        "html", "xhtml", "epub", "docx", "odt", "fb2", "azw3", "mobi",
    ] {
        let dest = tmp.path().join(format!("sample.{kind}"));
        let output = tmp.path().join(format!("{kind}.txt"));
        assert_eq!(
            convert(&input, &dest).unwrap_or_else(|e| panic!("{kind}: {e:#}")),
            "Rust"
        );
        convert(&dest, &output).unwrap_or_else(|e| panic!("{kind}: {e:#}"));
        let text = fs::read_to_string(output).unwrap();
        assert!(
            text.contains("bold & multilingual café नमस्ते story.")
                && text.contains("Last sentence."),
            "{kind} {text}"
        );
    }
}
#[test]
fn repairs_html_and_omits_active_content() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("test.HTM");
    let dest = tmp.path().join("out.epub");
    fs::write(&src,"<!doctype html><title>One &amp; Two</title><p onclick='evil()'>Apple<br>Orange<script>evil()</script><p>Peach &copy;").unwrap();
    convert(&src, &dest).unwrap();
    let mut book = Book::open(&dest).unwrap();
    assert_eq!(book.title, "One & Two");
    let part = String::from_utf8(book.read("part1.xhtml").unwrap()).unwrap();
    roxmltree::Document::parse(&part).unwrap();
    assert!(
        part.contains("Apple<br/>Orange") && part.contains("Peach ©") && !part.contains("evil")
    );
}
#[test]
fn unsupported_formats_do_not_publish_files() {
    let tmp = tempfile::tempdir().unwrap();
    for (from, to) in [
        ("foo", "epub"),
        ("txt", "foo"),
        ("pdf", "txt"),
        ("docx", "html"),
    ] {
        let src = tmp.path().join(format!("src.{from}"));
        let dest = tmp.path().join(format!("out.{to}"));
        fs::write(&src, "broken").unwrap();
        assert!(convert(&src, &dest).is_err());
        assert!(!dest.exists());
    }
}

#[test]
fn batch_keeps_existing_files_and_continues() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("story.txt");
    fs::write(&src, "a story").unwrap();
    let taken = tmp.path().join("first.epub");
    let output = tmp.path().join("last.epub");
    fs::write(&taken, "keep").unwrap();
    let mut failures = 0;
    assert_eq!(
        crate::convert::batch(
            &[(src.clone(), taken.clone()), (src, output.clone())],
            |_, _| failures += 1
        ),
        1
    );
    assert_eq!(failures, 1);
    assert_eq!(fs::read(taken).unwrap(), b"keep");
    Book::open(&output).unwrap();
}
#[test]
fn paginated_pdf_extracts_text() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("pages.txt");
    let pdf = tmp.path().join("pages.pdf");
    fs::write(
        &input,
        format!(
            "Opening\n{}Closing",
            "Long paragraph with spaces and punctuation.\n".repeat(110)
        ),
    )
    .unwrap();
    convert(&input, &pdf).unwrap();
    let pages = pdf_extract::extract_text_by_pages(&pdf).unwrap();
    assert!(pages.len() >= 3);
    let text = pages.join("");
    assert!(text.contains("Opening") && text.contains("Closing"));
}
#[test]
fn advanced_output_settings() -> anyhow::Result<()> {
    use crate::convert::{configured, settings::Settings};
    let tmp = tempfile::tempdir()?;
    let input = tmp.path().join("sample.txt");
    fs::write(
        &input,
        "one two three four five six seven eight nine ten\n".repeat(400),
    )?;
    let options = Settings {
        style_web: true,
        font_pt: 20,
        letter: true,
        margin_pt: 95,
        justify: true,
        indent: true,
        split_kib: 16,
        compression: 8,
        ..Default::default()
    };
    let epub = tmp.path().join("styled.epub");
    configured(&input, &epub, &options)?;
    let mut book = Book::open(&epub)?;
    assert!(book.spine.len() > 1);
    let html = tmp.path().join("styled.html");
    configured(&input, &html, &options)?;
    let web = fs::read_to_string(html)?;
    assert!(web.contains("font-size:20pt") && web.contains("text-align:justify"));
    let part = book.read(&book.spine[0].clone())?;
    assert!(String::from_utf8_lossy(&part).contains("text-indent:1em"));
    let pdf = tmp.path().join("styled.pdf");
    configured(&input, &pdf, &options)?;
    let standard = tmp.path().join("standard.pdf");
    convert(&input, &standard)?;
    assert!(
        pdf_extract::Document::load(pdf)?.get_pages().len()
            > pdf_extract::Document::load(standard)?.get_pages().len()
    );
    Ok(())
}
