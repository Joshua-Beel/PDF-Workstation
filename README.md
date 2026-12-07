# PDF Workstation

A Windows PDF app being built as an alternative to Acrobat, with a familiar layout and tools that work locally. PDF Workstation is the working name for now.

You can already read PDFs, rearrange pages, and save your changes to a new file. There's still plenty to build before it can replace Acrobat for everyday work. Your PDFs stay on your computer: there's no document upload service or telemetry.

## Install

PDF Workstation is free, open-source software under the [MIT License](LICENSE).

Download the Windows setup file from the [latest release](https://github.com/Joshua-Beel/PDF-Workstation/releases/latest). The installer includes the PDF engine. It does not include Microsoft's WebView2 Runtime: on a machine without WebView2, the installer is configured to download it, so that install needs network access once. Installing without WebView2 has not been exercised. Once installed, open a file or choose **Explore a sample PDF** to try it out.

For updates, use **Menu > Check for updates**. The app shows what's new and lets you choose when to install. Save any edited documents first; the app won't install an update while you have unsaved changes.

Version 0.3.1 is the current published release (2026-10-27): publisher-signed installer and app (Joshua Beel), a signed update package, and the OCR engine included. Hosted checks on GitHub runners installed it and exercised the listed flows on controlled fixtures, and published 0.2.0 updated itself to 0.3.1 in-app; arbitrary documents and other machines are not verified. Details: [release and signing status](docs/features.md#release-and-signing-status) and [Releases and signing](docs/releases.md).

## What works

"Source build" means the feature is in the code but not yet in a published release. Full descriptions and limits: [docs/features.md](docs/features.md).

**[Reading and navigation](docs/features.md#reading-and-navigation)**
- Reading: tabs, scrolling, pan, jump to page, zoom 10–400%, fit width or page; the source build restores each tab's last page for the session.
- Drop to open (source build): drop one `.pdf` onto the window; native drag/drop remains unverified.
- Pages sidebar (source build): renders only nearby rows, with keyboard navigation.
- Page labels (source build): PDF page labels beside physical page numbers. [Guide](docs/tools/page-labels.md)
- Bookmarks (source build): up to 1,000 nested bookmarks with destination zoom; add, rename, delete, move, indent and outdent save into a new copy (not in recovery points; no installed-app check); scroll and zoom feel in the running app unverified.
- Passwords (source build): open, retry or cancel; passwords aren't saved and encrypted PDFs stay read-only until Document properties > Security > "Unlock with owner password..." accepts the owner password (source build only; that action is not installed-app verified). Open, retry and cancel were verified in the signed installed app on controlled fixtures.
- Document properties (source build): Ctrl+D shows metadata, sizes, permissions and signature count; signatures aren't validated.

**[Text and search](docs/features.md#text-and-search)**
- Page text (source build): view and copy the current page's embedded text.
- On-page text selection (source build): select supported embedded text directly on the page.
- Search (source build): Ctrl+F across embedded text, with case matching, one excerpt per matching page (up to 500 pages) and on-page highlights where text geometry is supported.

**[OCR](docs/features.md#ocr)** (in the 0.3.1 installer; installed use checked only on the packaged sample, including on the published installer, run 40672496983)
- Current-page OCR: recognize one page into a copyable dialog with a local English engine; accuracy and real-document use unverified.
- Searchable OCR copy: save a new 150-DPI raster PDF with an invisible text layer; real-scan accuracy unverified.

**[Printing](docs/features.md#printing)**
- Ctrl+P prints all pages, the current page, or ranges, with current edits. Verified in the signed installed app with Microsoft Print to PDF; physical paper and other drivers unverified.

**[Pages and documents](docs/features.md#pages-and-documents)**
- Organize pages: rotate, move, delete, extract; the source build adds Move to page, Split, Crop, Reset crop, Insert and Replace pages. [Guide](docs/tools/organize-pages.md)
- Combine two PDFs into a new copy (source build).
- Saving: undo/redo, then **Save a Copy**; the original is never overwritten.
- Create a PDF from one or up to 32 PNG/JPEG images (source build); installed-app and release behaviour unverified. [Guide](docs/tools/create-pdf.md)
- Replace a strict full-page image in a new copy (source build); installed-app behaviour unverified.
- Export the current page as PNG or JPEG at 72, 150 or 300 DPI (source build). [Guide](docs/tools/export-page-image.md)
- Raster redaction of rectangles on one page into a fully rasterized new copy (source build). [Guide](docs/tools/redaction.md)

**[Annotate and forms](docs/features.md#annotate-and-forms)**
- Comments and highlights (current source work): sticky notes, area highlights and selected-text highlights. [Guide](docs/tools/comments.md)
- Fill forms (current source work): fill a strict subset of existing fields into a new copy. [Guide](docs/tools/forms.md)

**[Workspace and privacy](docs/features.md#workspace-and-privacy)**
- Light and dark themes, All tools panel; the source build remembers preferences and up to 50 recent files. Recovery of unsaved edits after a restart remains unverified.

### Handy shortcuts

| Action | Shortcut |
| --- | --- |
| Open / save a copy / find | Ctrl+O / Ctrl+S / Ctrl+F |
| Print / document properties (source build) | Ctrl+P / Ctrl+D |
| Undo / redo | Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y |
| Close a tab / switch tabs | Ctrl+W / Ctrl+Tab |
| Actual size / fit width / fit page | Ctrl+1 / Ctrl+2 / Ctrl+0 |
| Previous / next page; first / last page | Page Up / Page Down; Home / End |
| Toggle page list / tools panel | F4 / Shift+F4 |
| Toggle hand tool | H |

## What's still missing

- Not ready yet: general image conversion, arbitrary text and image editing, OCR checked on real documents, signatures, form preparation, content-preserving or multi-page redaction, replies, author identity, and foreign-annotation interchange.
- Saving always writes a new copy; some page operations are blocked on signed, form, tagged, bookmarked or annotated files ([Organize Pages guide](docs/tools/organize-pages.md)).
- Printing is unverified on physical paper and non-Microsoft drivers; more real-document testing is needed.
- Per-tool limits: [Known limits](docs/features.md#known-limits). Priorities: [Known gaps](docs/gaps.md) and the [development roadmap](docs/development-roadmap.md).

## Run from source

You'll need Windows, Node.js, Rust with the MSVC toolchain, Visual Studio C++ build tools, and WebView2. If you've just installed Rust, open a new terminal so `cargo` is available.

From the project folder, run these commands in PowerShell:

```powershell
npm ci
npm run fixtures
./scripts/setup-pdfium.ps1
npm run tauri -- dev
```

To build a standalone development executable:

```powershell
npm run tauri -- build --debug --no-bundle
```

You'll find it at `src-tauri/target/debug/pdf-workstation.exe`. Keep the `resources` folder beside it. This build runs without a development server.

To run the tests:

```powershell
cargo fetch --locked --target x86_64-pc-windows-msvc --manifest-path src-tauri/Cargo.toml
npm test
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

To build an installer, see [Releases and signing](docs/releases.md). That guide covers signing prerequisites, GitHub Actions configuration, and publishing updates.

## Under the hood

Tauri 2, React 18, TypeScript and CSS Modules, with Rust for PDF work: PDFium renders pages on a dedicated thread and lopdf writes edited copies. The viewer renders pages near the viewport, with a native cache budget of 512 MiB covering PNG data and estimated decoded pixels.

An open document keeps a snapshot of its original bytes. Before saving, the app checks that PDFium can open the output and that the page count is right, then writes a new file without replacing an existing one.

More: [architecture notes](docs/decisions.md), [PDFium documentation](https://docs.rs/pdfium-render/0.9.4/pdfium_render/), and the [current Acrobat workspace](https://helpx.adobe.com/acrobat/desktop/get-started/learn-the-basics/workspace.html) the interface follows.

## Recent changes

Full history: [docs/changelog.md](docs/changelog.md)

- Native commands to create and delete the app's own pen drawings (several strokes each), journalled for crash recovery; no pen tool in the UI yet (SM3, P2-7b commit 4).
- Crash recovery can hold and restore the app's own drawings; records with shapes or patches to other apps' objects are still kept untouched and not restored (SM3, P2-7b commit 3, journal S2).
- The editing plan can hold the app's own drawings: caps shared with notes, one 2,097,152-point document total, written after the page's notes (nothing creates one yet) (SM3, P2-7b commit 2).
- Drawing size limit set to the crash-recovery budget: 2,097,152 drawing points per document, down from 4 M (Joshua item 169a; the pen tool does not exist yet, so nothing changes in the app) (SM3, P2-7b).
- Recovery journal review follow-ups (tests only): page-label and bookmark changes are now tested as refused on a view-only PDF, and empty lists or explicit nulls in a record are tested as refused.
- Recovery S0 follow-up: recovery data this version reads but can't restore is no longer offered, and Open Original or Discard can no longer overwrite it; the PDF opens for viewing only, as with a newer version's data.
- Recovery S0: a PDF whose recovery data this version can't read now opens for viewing only, with editing turned off so the data is kept (notice wording is a placeholder for Joshua); setting the data aside is built but not yet offered.
- Drawing survey groundwork (nothing offered in the app yet): the annotation list now says, for each of another app's drawings, whether it could be moved or recoloured and why not, from a fixed list of reasons, within its own read budget (SM3, P2-7c slice 1; source and tests only).
- Shape and drawing review fixes (nothing offered in the app yet): the annotation list maps a page's shapes in one page load and lists a shape with no rectangle instead of failing when mapping fails; more tests (SM3; source and tests only).
- Recovery journal v4 review fix: empty Ink strokes are refused while a record is read, and the canonical check no longer copies the record, so a hostile 32 MiB record stays under the 128 MiB memory budget.
- Recovery journal v4 format (nothing writes it yet): drawings, shapes and patches to other apps' shapes and drawings can be recorded, with points stored bit-exact, bounded parsing and a 1M-iteration mutation check; a record holding them refuses restore until wired (SM5, S1; source and tests only).
- Shape wiring groundwork (nothing offered in the app yet): the annotation list says, for each of another app's shapes, whether it could be moved or restyled and why not, from a fixed list of reasons, and new helpers map page points under rotation and crop (SM3, P2-10 8a; source and tests only).
- Test tooling: a manual, counts-only census of the total drawing (Ink) points per real file, to size the drawing survey's read budget (SM3, P2-7c K6; tests only).
- Drawing groundwork (not wired yet): a colour or width edit of another app's drawing now refuses an empty colour and a new width outside 0.1-100; existing widths still read (SM3, P2-7c K5; source and tests only).
- Test fix: the shapes render check now draws the current generator's output, the committed shapes fixture must match a fresh build, and rectangles and ovals must stay within 5% of PDFium's own drawing (SM3, P2-10 commit 4 review; tests only).
- Text box groundwork review fixes: rich text with no alignment now counts as left-aligned, the step bound is tightened to 4 per byte and also checked on refusals, plus tests for a stream `/RC` and `&` in attributes (SM3, P2-8 3b; tests and source only).
- Text box groundwork (not wired yet): a strict reader for a small subset of rich text (`/RC`). A box whose rich text has one style matching its plain appearance can change its fill and its text; the app rewrites `/RC` from typed values. How Acrobat reads that rewritten `/RC` is unverified (SM3, P2-8 3b; source and tests only).
- Test tooling: the manual annotation census counts the rich-text (`/RC`) elements, attributes, CSS and entities of real text boxes against fixed labels, ahead of the rich-text tokenizer; nothing seen needs a wider subset (SM3, P2-8 3b step 1; tests only).
- Text box groundwork review fixes: a form font with any encoding other than WinAnsi keeps the box move-only (SM7), an unchanged text colour leaves `/DA` as it was, and new tests pin overflow from width, the `/DA` byte filter and the 8 KiB text cap (SM3, P2-8 review P3s; source and tests only).
