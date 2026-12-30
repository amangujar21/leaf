# Leaf guide

Full manual for Leaf. See the [README](../README.md) for an overview and build steps.

Run **Leaf.exe** to open the Calibre library configured in %APPDATA%\calibre\global.py.json (or your last selected library in Leaf). Set LEAF_LIBRARY to a folder containing metadata.db to override it. Leaf normally browses SQLite read-only, shows one row per book with all Calibre columns (Title, Author(s), Date, Size, Rating, Tags, Series, Publisher, Published, Formats), and excludes ORIGINAL_ backups. Use **Refresh** (F5) after changes in Calibre.

- Search supports full Calibre query syntax: plain words, quoted phrases, boolean operators (`AND`, `OR`, `NOT`, `-term`), parentheses, and field prefixes (`title:`, `author:`, `tag:`, `series:`, `publisher:`, `format:`, `rating:>=4`, `isbn:`, `identifiers:`, `comments:`, `cover:true`, `id:`, `size:>5`, `date:`, `pubdate:`, and `#custom:`). Use `=value` for exact matches and `true`/`false` for existence checks. Enter opens the first result. Click any column header to sort.
- Use the left Tag Browser to filter by Authors, Series, Formats, Publishers, Rating, Tags or Identifiers, with book counts per item and multiple expanded groups. Shift-click excludes a term (`NOT`); Ctrl-click applies the new filter to the entire current query, including any OR groups. Half-star ratings are preserved, so a 3.5-star book falls below a four-star minimum. The right Book Details pane shows the cover, metadata, identifiers, comments and a clickable path to open the book folder.
- Right-click any book row for the context menu: View (or View specific format), Edit metadata, Convert books (into the library or to an external file), Save to disk, Open book folder, Similar books (by author, series, publisher or tag), and Remove books. Keyboard shortcuts: `V` View, `E` Edit, `C` Convert, `A` Add books, `S` Save to disk, `O` Open book folder, `Del` Remove, `Ctrl+F` or `/` Search, `Esc` Clear search, `F5` Refresh, `Ctrl+A` Select all.
- Drag and drop one or more book files onto the library window to add them directly. **Add books** also supports multi-select.
- Use **Library** on the toolbar to switch between known libraries, create a new empty library, add an empty (metadata-only) book, or run **Check library** integrity maintenance.
- Use **Connect/share** to start or stop the built-in **Content server** (`http://127.0.0.1:8080`, with an OPDS 1.2 catalog at `/opds`) or sync selected books to a mounted drive or folder. The OPDS catalog shows up to 200 entries per page and preserves the search across pages. You can also run it headless via `.\Leaf.exe server --port 8080 --bind 127.0.0.1`.
- **Convert books** can convert selected books directly into the library (attaching the new format to each book's record) or export to an external file. **Save to disk** copies the original format outside the library. **Open file** reads a file without importing. **Preferences** opens conversion settings.

**View** and double-click open Leaf’s own reader. No Calibre viewer executable is launched.

## Native Rust library editing

**Close Calibre and other library writers before saving.** Keep a separate backup of your library. Leaf writes directly to an existing Calibre database with bundled SQLite. Editing, importing and attaching formats require no Python or Calibre executable.

- **Add book** copies one file into a new record. Review the suggested title and authors before saving. Leaf reads EPUB title and creator metadata where available. Other files start with the filename and Unknown.
- **Edit metadata** opens the selected books. Title, authors, author sort, tags, publisher, series, series index, rating (0 to 10), ISBN and comments apply to all formats. Separate authors with & and tags with commas. A changed author list replaces an unchanged sort value with the entered names. Comments can contain raw HTML.
- **Add format** in the editor attaches another file when you save. Leaf refuses duplicate formats and existing destination files. Cancel closes the editor without saving. The library refreshes when the editor closes.
- Leaf uses a transaction and rejects edits if another connection committed changes while the editor was open. A rolling database snapshot in `.leaf-before-edit.db` in the library root is replaced before committing a save. It contains no book files. Leaf journals file moves for automatic recovery after an interruption.
- Leaf leaves existing folders and embedded book metadata unchanged. New records use a folder under Leaf inside the library. Leaf marks records for Calibre to refresh metadata.opf. English article sorting is approximate. Interoperability was tested with Calibre 7.13.

### Bulk editing, covers and custom columns

Select rows with Ctrl or Shift and choose **Edit metadata**. Each book appears once in the editor, even if you selected several formats. Expand **Selected books** to review the list. Check the fields to change across the selection. Leave other fields unchecked. An empty checked value clears optional text. Authors and title are required. Choose Replace, Add or Remove for tags. The editor saves the selection in one SQLite transaction.

- **Choose cover** previews a JPEG, PNG, GIF, WebP or BMP image and saves it as cover.jpg. **Remove cover** clears it. Both actions apply to the full selection on Save. **Undo cover change** cancels a pending change. Leaf keeps replaced covers under .leaf-trash. Embedded images in book files stay unchanged.
- **Custom columns** supports editable text, tags, comments, integers, decimals, yes/no, ratings, dates, enumerations and series. Use commas for multiple values, YYYY-MM-DD for dates and Name [2.5] for series. Leave a value empty to clear it. Calculated columns are read-only. Library search includes stored custom values.
- **Create a library-wide custom column on save** adds text, tags, integer, decimal, yes/no or comments fields. Enter a unique display name and lowercase lookup key without #. An optional starting value applies only to the selected books. Reopen the editor to see the new field.

### Calculated custom columns

Choose **Calculated** when creating a custom column. Enter a template such as `{series:|[|] }{title} by {authors}` or `{#shelf:uppercase()} / {formats}`. Leaf stores a Calibre composite definition and evaluates it in Rust. Reopen a single book to see its saved result. Library search includes the results after refresh.

- Fields include `id`, `title`, `authors`, `author_sort`, `tags`, `publisher`, `series`, `series_index`, `rating` (five-star scale), `isbn`, `comments`, `formats` and stored custom fields such as `#shelf`.
- Use `uppercase()`, `lowercase()`, conditional `|prefix|suffix` and doubled braces for literal braces. Stored custom values use Leaf's editor representation. Formatting may differ from Calibre. Nested calculated fields, program templates and other functions are unsupported. Leaf rejects unsupported new templates and shows unavailable results for existing ones without running scripts.

### Removing individual formats

Open **Edit metadata** for one book, check the formats to remove, then choose **Save**. Uncheck a format or cancel to keep it. Leaf moves the selected files into `.leaf-trash/change-*` and preserves other formats, the cover and metadata. Keep at least one visible format so the record stays accessible. Hidden ORIGINAL_ backups remain untouched.

### Removing books

Select books, open **Edit metadata** and choose **Remove books**. Review the titles carefully. **Confirm removal** removes every format and discards pending edits. Leaf moves each complete book folder, including extra files, to a numbered folder under .leaf-trash/change-* in the library. Shared, missing or unexpected folders block removal.

Each removal directory contains books.json with the original paths and before-removal.db with the entire pre-removal database. Restoring a completed removal is manual. Replacing the entire database would also undo later edits. Keep backups and close all library writers before restoring anything.

### Automatic recovery

When opening or refreshing a library or opening the editor, Leaf checks for `.leaf-pending.json`. It acquires a SQLite write lock and checks a transaction token in the single-row `leaf_file_commit` table. It reverses uncommitted file moves in reverse order or clears the journal for a completed transaction. This covers book and format removals, imports, attachments and cover changes made by this version. It does not replace the database or undo intentional saves.

If both paths exist, neither exists or file checks fail, recovery stops. Preserve the journal, trash and affected files before investigating. Keep Calibre closed until recovery finishes. Temporary files, empty folders and recovery copies can remain after interruptions. Keep a separate backup against disk damage and power loss.

## Device sync and annotations

1. Close the reader to save recent notes. Select one or more library rows, click **Sync device**, and choose a writable mounted drive or shared folder outside the Calibre library.
2. Leaf copies each selected format under `Leaf Books\<SHA-256>\` with its original filename. Keep the accompanying `annotations.json` with the book. Notes are plain text in that file, so choose a trusted destination.
3. Open the copy in Leaf on another computer. Leaf reads the shared bookmarks and notes on open and writes changes on normal close. Return to the first computer and sync the original selection to the same folder again to bring back changes. For cloud folders, wait for uploads and downloads to finish between computers.

The command-line equivalent accepts an existing folder followed by one or more books.

~~~powershell
.\Leaf.exe sync "E:\Books" "D:\Library\Story.epub" "D:\Library\Notes.pdf"
~~~

Book transfers are one-way. Leaf verifies existing copies, skips identical files, reports unexpected changes and leaves old editions on the device. Different file contents get separate folders. Annotations travel both ways for identical book bytes. Independent bookmarks are retained. For edits to one note the newest timestamp wins, with text order breaking ties. Deletion wins over edits. Keep computer clocks aligned. Reading position and preferences stay local.

Sync works with filesystem paths. It does not access MTP-only devices, vendor annotation databases or Calibre annotations. Plugins remain open.

## Native Rust reader

Leaf embeds the Windows WebView2 runtime for reflowable text and uses egui and Hayro for fixed-layout pages. If WebView2 is unavailable the simpler text renderer is used. Use **Open file**, **View**, or the command line.

~~~powershell
.\Leaf.exe open "D:\Books\Example.epub"
.\Leaf.exe --bench-reader "D:\Books\Scan.pdf"
.\Leaf.exe --scan-reader
~~~

- Press Esc, right-click or click the top or bottom margin to show controls, laid out like Calibre's viewer. **Table of Contents** and **Go to** navigate sections. The arrow keys, Space, Page Up, Page Down and wheel turn pages. F11 toggles full screen. **Preferences** switches the colour scheme, default font and paged or flow mode. Leaf remembers the mode per book and uses text positions to restore bookmarks across layout changes.
- **Search** or Ctrl+F searches reflowable text and extractable PDF text. Press Enter to search. Select a result to jump to its passage or PDF page. Results are limited to 500 passages. Scans and comics have no OCR.
- **Bookmarks** saves a position with an optional note. **Font size** in the controls, or Ctrl with + and −, changes the text size. PDF and comic windows use **A−** and **A+** (or Ctrl with + and −) for zoom.
- Click an image in a reflowable book (or double-click a PDF/comic page) to open it in the image viewer. Use the mouse wheel, `+`/`−`, `Fit` (`0`), `1:1` (`1`), or double-click to zoom, drag or use arrow keys to pan, and press Esc or click outside to close.
- On normal close Leaf saves position, preferences and bookmarks in %LOCALAPPDATA%\Leaf\Reading, keyed by canonical book path and file size. Moving or changing the file can start a new record. Old WebView2 positions are not imported. Changes are local to Leaf and do not update Calibre. When several windows open the same book, Leaf merges notes on close. The last window closed sets the local reading position and preferences.

### Reader compatibility

Reflowable pages follow the layout of Calibre 7.13's viewer: margins, columns, font scaling, forced page breaks, full-page covers and progress weighted by chapter length. Small differences in borders, list bullets and scaled pictures remain because the browser engines differ. Columns per screen always come from local Calibre preferences.

New books inherit the base text size and black or dark theme from local Calibre preferences when available. Saved Leaf preferences take priority. EPUB pages use the original chapter HTML, stylesheets, illustrations and embedded fonts from the manifest. Book scripts are disabled. Differences in engine versions, font availability, font obfuscation and fixed-layout EPUBs may affect fidelity. Pixel offsets from older Leaf versions may reopen at a slightly different passage.

PDF pages retain layout and scans as rendered images. PDF text search uses a separate extractor and can miss text. CBZ reads JPEG, PNG, GIF, BMP and WebP pages in case-insensitive filename order. Kindle (unencrypted MOBI, PRC, AZW and AZW3), DOCX, ODT, FB2, HTML, XHTML, Markdown and TXT use the conversion engine's prose parser. Images and layout can be lost on these paths. KFX and DRM are unsupported. Unsupported files report errors without starting an external viewer.

## Native Rust conversion

Leaf converts in process without invoking Calibre, Python or an external conversion program. Unsupported pairs report errors. This removes the previous automatic Calibre fallback, so formats outside this list are unavailable in Leaf.

| Direction | Formats |
| --- | --- |
| Input | EPUB, PDF with extractable text or supported JPEG scans, unencrypted MOBI, AZW, AZW3 and Mobipocket PRC, TXT, HTML, HTM, XHTML, Markdown (.md or .markdown), DOCX, ODT, FB2 |
| Output | EPUB, PDF, MOBI, AZW3, TXT, HTML, HTM, XHTML, DOCX, ODT, FB2, RTF |

Use Ctrl or Shift to select multiple library rows, then **Convert books**. Choose the first filename and extension and confirm the destination. Other books use their original base names in that folder. Files are processed one at a time. Existing files are protected and failures do not stop later books. **View** and **Save to disk** use the first selected row.

For command-line batches, supply an existing directory, a format and the input paths. The process returns a nonzero exit code if any book fails.

~~~powershell
.\Leaf.exe batch "D:\Exports" epub "D:\Books\Notes.md" "D:\Books\Draft.docx"
.\Leaf.exe convert "D:\Books\Draft.epub" "D:\Exports\Draft.azw3"
~~~

### Advanced conversion settings

Open **Conversion settings** in the library or run `.\Leaf.exe --settings`. Save before starting a conversion. Each single job or batch reads the saved settings once. **Restore defaults** takes effect when saved.

- Choose A4 or US Letter, margins of 12–144 pt, font size of 7–32 pt and line spacing of 110–220% for PDF.
- Optionally apply the same font size and line spacing to generated EPUB and HTML, with justified paragraphs or first-line indents. Readers may override styles.
- Set EPUB compression from 1 to 9 and the TXT chapter target from 16 to 2048 KiB. Splits happen after whole lines. Existing EPUBs copied or passed directly to Kindle retain their original styles.

Settings live in `%LOCALAPPDATA%\Leaf\conversion.json`. Set `LEAF_CONVERSION_SETTINGS` to an existing JSON profile for a particular run. Omitted fields use defaults. For example, `{"letter":true,"margin_pt":36,"font_pt":14,"line_percent":150,"style_web":true,"justify":true,"indent":true,"split_kib":128,"compression":6}`.

### Fidelity limits

- EPUB to Kindle uses the source EPUB directly. Compatibility depends on the EPUB structure and supported resources. EPUB to EPUB validates the package and copies the file.
- Other paths focus on readable prose. HTML and Markdown retain basic headings, emphasis, lists and tables in HTML or EPUB. Scripts, styles, link targets and images are omitted. Image alt text can survive. Office and FB2 export, RTF and PDF use plain paragraphs. Check the output before relying on it, especially for textbooks. Same-format conversion can also lose formatting. Use Save to disk for an exact copy.
- Text and markup inputs expect UTF-8. PDF extraction can change reading order. If an entire PDF has no readable text, EPUB conversion can extract one large JPEG per page in page order. This preserves the image bytes, omitting page margins, rotations and overlays. There is no OCR, DRM handling or KFX support. PDF output defaults to A4 pages and a selection of installed Windows fonts. Missing glyphs may prevent export. Complex script positioning can vary.
- TXT to EPUB and EPUB to TXT process content incrementally. Other conversions can require substantial memory. Reader resources and office body XML are limited to 128 MiB each.

## Build and check

Use current stable Rust on Windows with MSVC build tools and an OpenGL-capable graphics driver.

~~~powershell
cargo build --release --locked
Copy-Item .\target\release\leaf.exe .\Leaf.exe
cargo test --release
# Optional interoperability check with calibredb on PATH and a temporary library
cargo test --release calibre_reads_native_import -- --ignored
python benchmark.py
python benchmark.py "D:\Books\Example.epub"
~~~

The library window follows the Windows app theme. Set LEAF_THEME to `light` or `dark` to override it.

The optional Python script needs Calibre on PATH. It opens and closes benchmark windows and writes temporary files. Library timings start in Rust main and end after updating the list window. Reader timings end during the second native UI update. Preloaded timings begin when the waiting process receives the path and include graphics initialization. These are application milestones, not physical screen measurements. Conversion comparisons include launching each executable. OS disk caches are not flushed.

This is a Windows GUI executable. Use subprocess.run with capture_output=True or Start-Process -Wait to wait for completion. **--scan** checks the first spine resource of each EPUB. **--scan-reader** opens each library format and checks the first section, including image decoding and PDF rasterization. Both report failures by database ID. Neither verifies later pages or writes reading state.

## Artwork

The executable icon and the images in `assets` come from [calibre](https://github.com/kovidgoyal/calibre), as do the control icons and parts of the styling in `src/reader/paged.html`. See the [license and credits](../README.md#license-and-credits).
