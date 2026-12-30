# Leaf

Windows library browser, e-book reader and converter for existing calibre libraries. Rust, edition 2024, MSVC toolchain. `README.md` is the overview and `docs/GUIDE.md` is the user manual. Update the guide when behaviour changes.

## Mandatory Build Rule

- **`Leaf.exe` in the project root is the copy the user runs.** It is git-ignored.
- **After EVERY code change, you MUST build the release binary (`cargo build --release --locked`) and copy `target\release\leaf.exe` over `.\Leaf.exe` before finishing your turn.** If `Leaf.exe` is currently running and locked, move the old file aside first, then copy the new one in place. Never leave the user with a stale `Leaf.exe` in the project folder.

## Commands

```powershell
cargo build --release --locked      # target\release\leaf.exe
cargo test --release --locked
cargo test --release calibre_reads_native_import -- --ignored   # needs calibredb on PATH
.\release.ps1                       # publishable exe in target\dist\release
python benchmark.py                 # times .\Leaf.exe against calibre
```

- Leaf is a GUI executable, so a shell may not wait for it. Capture its output to see messages.
- `--bench-reader BOOK` opens a book, prints the render time and exits without saving reading state. Set `LEAF_NO_PRELOAD=1` to stop the library starting a waiting reader.

## Layout

- `src/main.rs`: command line. The library, editor and reader run as separate processes of the same executable.
- `src/ui.rs`, `src/ui/`: library window, written directly against Win32.
- `src/library.rs`: reads `metadata.db`.
- `src/editor.rs`, `src/editor/`: metadata, covers, custom columns, file moves and crash recovery.
- `src/reader.rs`: opens books. Also the egui renderer for PDF and comics, and the fallback when WebView2 is unavailable.
- `src/reader/paged.rs`, `paged.html`: WebView2 reader for reflowable books. Rust serves book files and saves state. The page does layout and controls.
- `src/reader/source.rs`: book formats, sections and chapter weights.
- `src/convert.rs`, `src/convert/`: in-process conversion.
- `src/device.rs`: device sync and bookmark merging.

## Library safety

Leaf edits real calibre databases.

- Never test against the user's library. Use a temporary folder, or set `LEAF_LIBRARY` to a copy.
- Never overwrite or delete book files. Removed files go to `.leaf-trash`, and file moves are journaled in `.leaf-pending.json` so `src/editor/recovery.rs` can undo them. Keep the journal, the file moves and the SQLite commit in that order.
- Do not launch calibre or Python from the application.

## Reader

The WebView2 reader is meant to match calibre's own viewer pixel for pixel (compared with 7.13). Check layout or styling changes against `ebook-viewer.exe` with the same book, window size, font size and theme.

- Calibre rules reproduced in `paged.html`: 20px margins, absolute font sizes converted to `rem` from a 16px base, `page-break-*: always` turned into column breaks, a picture-only first page shown edge to edge, and columns taken from calibre's preferences.
- Default font sizes are set through the DevTools method `Page.setFontSizes`, because CSS cannot change what tables and monospace text fall back to.
- Progress counts non-space characters per chapter, plus 1000 for each picture.
- Text smoothing depends on layers. The iframe has its own layer and the header and footer are painted before it. Moving them changes ClearType to grey text.
- WebView2 will not share a data folder between processes with different browser arguments, and Leaf then silently falls back to the simple renderer. Rename the `WebView2-...` folder in `paged.rs` whenever those arguments change.
- Books are untrusted. Keep the iframe sandbox, both Content-Security-Policy headers and the rule that only manifest files are served.
- Real books may contain `META-INF/calibre_bookmarks.txt`, which makes calibre open mid-book. Remove it from test copies before comparing.

## Releases

1. Bump `version` in `Cargo.toml`, build once to update `Cargo.lock`, and run the tests.
2. Run `.\release.ps1`. Do not publish the ordinary build: it needs the Visual C++ runtime and contains the builder's Windows user name.
3. Copy `target\dist\release\leaf.exe` over `.\Leaf.exe` in the project root.
4. Commit, push, then create a `vX.Y.Z` GitHub release with `target\dist\release\leaf.exe` attached as `Leaf.exe`.

This repository is public and licensed GPL-3.0 because it uses calibre's icons and styling. Do not commit books, library data, personal paths or screenshots of a real library.
