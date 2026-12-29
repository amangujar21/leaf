# Leaf

A fast Windows library browser, e-book reader and converter written in Rust. Leaf opens your existing [calibre](https://calibre-ebook.com) library and does its own reading, editing and conversion, without launching calibre or Python.

![A book page in Leaf](docs/reader.png)

## What it does

- **Browse.** Search and filter a calibre library by title, author, series, tag, publisher or format.
- **Read.** EPUB, PDF, CBZ, unencrypted Kindle files, DOCX, ODT, FB2, HTML, Markdown and TXT. EPUB pages are laid out like calibre's own viewer.
- **Annotate.** Bookmarks with notes, full-text search and a remembered reading position.
- **Edit.** Metadata, covers and custom columns, for one book or many at once.
- **Convert.** Between EPUB, PDF, MOBI, AZW3, DOCX, ODT, FB2, HTML and TXT, plus RTF output, singly or in batches.
- **Sync.** Copy books to a drive or shared folder and carry bookmarks between computers.

Leaf does not open DRM-protected books or KFX files.

> **Before you edit a library:** close calibre and keep a backup. Leaf writes directly to calibre's database. Browsing and reading do not change your books.

## Download

Get `Leaf.exe` from the [latest release](https://github.com/amangujar21/leaf/releases/latest) and run it. There is nothing to install. The reader uses Microsoft's WebView2 runtime, which is already on most Windows PCs.

The file is not code-signed, so Windows SmartScreen may warn you the first time. Choose **More info**, then **Run anyway**, if you trust it, or build it yourself.

## Build it

You need Windows, current stable [Rust](https://rustup.rs) with the MSVC build tools, and the Windows SDK.

```powershell
git clone https://github.com/amangujar21/leaf.git
cd leaf
cargo build --release --locked
.\target\release\leaf.exe
```

Leaf opens the library that calibre is set to use. To use another one, set `LEAF_LIBRARY` to the folder that contains its `metadata.db`.

## Use it

Double-click a book to read it. Press Esc or right-click for the reader controls.

![The reader controls](docs/controls.png)

Leaf also works from the command line:

```powershell
.\leaf.exe open "D:\Books\Example.epub"
.\leaf.exe convert "D:\Books\Draft.docx" "D:\Exports\Draft.epub"
.\leaf.exe batch "D:\Exports" epub "D:\Books\Notes.md" "D:\Books\Draft.docx"
```

The [guide](docs/GUIDE.md) covers editing, recovery, sync, conversion settings and known limits.

## License and credits

Leaf is released under the [GNU General Public License v3.0](LICENSE).

It is an independent project, not affiliated with or endorsed by calibre. The application icon, toolbar images, reader control icons and parts of the reader styling come from [calibre](https://github.com/kovidgoyal/calibre) by Kovid Goyal, also under GPL v3. See calibre's [credits](https://github.com/kovidgoyal/calibre/blob/master/COPYRIGHT) for the original artists.
