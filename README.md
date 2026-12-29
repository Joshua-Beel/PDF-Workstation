# PDF Workstation

A Windows PDF app being built as an alternative to Acrobat, with a familiar layout and tools that work locally. PDF Workstation is the working name for now.

You can already read PDFs, rearrange pages, and save your changes to a new file. There's still plenty to build before it can replace Acrobat for everyday work. Your PDFs stay on your computer: there's no document upload service or telemetry.

## Install

PDF Workstation is free, open-source software under the [MIT License](LICENSE).

Download the Windows setup file from the [latest release](https://github.com/Joshua-Beel/PDF-Workstation/releases/latest). The installer includes the PDF engine. It does not include Microsoft's WebView2 Runtime: on a machine without WebView2, the installer is configured to download it, so that install needs network access once. Installing without WebView2 has not been exercised. Once installed, open a file or choose **Explore a sample PDF** to try it out.

For updates, use **Menu > Check for updates**. The app shows what's new and lets you choose when to install. Save any edited documents first; the app won't install an update while you have unsaved changes.

Version 0.3.1 is the current published release (2026-10-27): publisher-signed installer and app (Joshua Beel), a signed update package, and the OCR engine included. Hosted checks on GitHub runners installed it and exercised the listed flows on controlled fixtures, and published 0.2.0 updated itself to 0.3.1 in-app; arbitrary documents and other machines are not verified. Details: [release and signing status](docs/features.md#release-and-signing-status) and [Releases and signing](docs/releases.md).

## What works

"In 0.3.1" means an installed check exercised the feature on the published 0.3.1 release or its signed rehearsal build; "source build" means no published release has it, or no installed check covered it. Full descriptions and limits: [docs/features.md](docs/features.md).

**[Reading and navigation](docs/features.md#reading-and-navigation)**
- Reading: tabs, scrolling, pan, jump to page, zoom 10–400%, fit width or page; the source build restores each tab's last page for the session.
- Drop to open (source build): drop one `.pdf` onto the window; native drag/drop remains unverified.
- Open with (source build only; not in 0.3.1): open PDFs from Windows; the app never makes itself the default.
- Pages sidebar (source build): renders only nearby rows, with keyboard navigation.
- Page labels (source build): PDF page labels beside physical page numbers. [Guide](docs/tools/page-labels.md)
- Attachments (source build): list files stored in a PDF and save them one at a time; never opened or previewed. [Guide](docs/tools/attachments.md)
- Bookmarks (source build): up to 1,000 nested bookmarks with destination zoom; add, rename, delete, move, indent and outdent save into a new copy (kept for crash recovery; no installed-app check); scroll and zoom feel in the running app unverified.
- Passwords (in 0.3.1): open, retry or cancel; passwords aren't saved and encrypted PDFs stay read-only until Document properties > Security > "Unlock with owner password..." accepts the owner password (source build only; that action is not installed-app verified). Open, retry and cancel were verified in the signed installed app on controlled fixtures.
- Document properties (source build): Ctrl+D shows metadata, sizes, permissions and signature count; signatures aren't validated.

**[Text and search](docs/features.md#text-and-search)**
- Page text (source build): view and copy the current page's embedded text.
- On-page text selection (in 0.3.1): select supported embedded text directly on the page.
- Search (in 0.3.1): Ctrl+F across embedded text, with case matching, one excerpt per matching page (up to 500 pages) and on-page highlights where text geometry is supported.
- Compare files (source build, tried once with synthetic files): list the differences in page text between two open PDFs, including text typed with Fill & Sign. Comments, text boxes, other marks added on top, pictures, drawings, form entries and the place of text on a page are not compared. [Guide](docs/tools/compare.md)

**[OCR](docs/features.md#ocr)** (in the 0.3.1 installer; installed use checked only on the packaged sample, including on the published installer, run 40672496983)
- Current-page OCR: recognize one page into a copyable dialog with a local English engine; accuracy and real-document use unverified.
- Searchable OCR copy (up to 32 pages): save a new 150-DPI raster PDF with an invisible text layer. No installed build has created one in a check, expect 0.3.1 to refuse most real scans without saving a file (source measurements), and real-scan accuracy is unverified.
- In source only, not in any release: a [fix for those refusals and other OCR changes](docs/features.md#ocr), and large-document OCR.

**[Printing](docs/features.md#printing)**
- Ctrl+P prints all pages, the current page, or ranges, with current edits. Verified in the signed installed app with Microsoft Print to PDF; physical paper and other drivers unverified.

**[Pages and documents](docs/features.md#pages-and-documents)**
- Organize pages: rotate, move, delete, extract; 0.3.1 adds Split, Crop, Reset crop, Insert and Replace pages; drag to reorder and Move to page are source build. [Guide](docs/tools/organize-pages.md)
- Combine two PDFs into a new copy (in 0.3.1).
- Saving: undo/redo, then **Save a Copy**; the original is never overwritten.
- Create a PDF from one PNG/JPEG image (in 0.3.1) or up to 32 (source build; installed-app behaviour unverified). [Guide](docs/tools/create-pdf.md)
- Replace a strict full-page image in a new copy (source build); installed-app behaviour unverified.
- Replace strict text in a new copy (in the 0.3.1 installer): one Helvetica run in a very narrow file profile, same length and width; installed-app behaviour unverified.
- Export the current page as PNG or JPEG at 72, 150 or 300 DPI (in 0.3.1; the installed check covered PNG at 150 DPI). [Guide](docs/tools/export-page-image.md)
- Raster redaction: mark areas on any number of pages and save a new copy that is one picture per page, searchable again by OCR where the engine is available (source build). [Guide](docs/tools/redaction.md)

**[Annotate and forms](docs/features.md#annotate-and-forms)**
- Comments and highlights: sticky notes and area highlights (in 0.3.1; installed check: add, save a copy, reopen); selected-text highlights (source build). [Guide](docs/tools/comments.md)
- Draw (source build only; not in 0.3.1): freehand pen (**D**) saved as annotations.
- Shapes (source build): rectangle, oval, line and arrow; tried once in the running app. [Guide](docs/tools/comments.md)
- Text boxes (source build): click or drag, then type (**X**); Western European characters only. [Guide](docs/tools/comments.md)
- Fill & Sign (source build): one line of text, a date, ticks, crosses, dots, or a picture of a signature on a page. It is not a digital signature. [Guide](docs/tools/fill-and-sign.md)
- Fill forms (in 0.3.1; installed check: controlled fixtures): fill a strict subset of existing fields into a new copy. [Guide](docs/tools/forms.md)

**[Workspace and privacy](docs/features.md#workspace-and-privacy)**
- Light and dark themes, All tools panel; 0.3.1 remembers preferences and recent files (up to 50). Recovery of unsaved edits (in 0.3.1; installed check: a page rotation restored after the app process was killed; power loss and other edits unverified).

### Handy shortcuts

| Action | Shortcut |
| --- | --- |
| Open / save a copy / find | Ctrl+O / Ctrl+S / Ctrl+F |
| Print (in 0.3.1) / document properties (source build) | Ctrl+P / Ctrl+D |
| Undo / redo | Ctrl+Z / Ctrl+Shift+Z or Ctrl+Y |
| Close a tab / switch tabs | Ctrl+W / Ctrl+Tab |
| Actual size / fit width / fit page | Ctrl+1 / Ctrl+2 / Ctrl+0 |
| Zoom in / zoom out (source build) | Ctrl+plus / Ctrl+minus |
| Previous / next page; first / last page | Page Up / Page Down; Home / End |
| Toggle page list / tools panel | F4 / Shift+F4 |
| Select the hand tool | H |
| Draw / shape tools (source build) | D / S |

## What's still missing

- Not ready yet: general image conversion, arbitrary text and image editing, OCR checked on real documents, certificate signatures, form preparation, content-preserving redaction, replies, author identity, and foreign-annotation interchange.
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

- Pages keep fonts and pictures when their shared resources are wrongly labelled as a page list, after page edits and in Combine, Insert and Replace (SM3; source build).
- A comment placed with the mouse now has the cursor in its text box, so typing right away goes into it (SM3; source build).
- If "Discard text" fails to let the text go, the question now closes so the error can be read (SM3; test only).
- A test now reads the changed-source sentences from the native code, so new wording there fails it (SM3).
- Comments limit how much they copy when pages share one very long list of comments and links, and say so when the comment is made (SM3; source build).
- Fill & Sign limits how much it copies when marked pages share very long lists of fonts and pictures, and says so when the mark is placed (SM3; source build).
- After pages are moved, deleted, extracted or split, page resources that several pages share stay one object in the copy (SM3; source build).
- Page edits, extracting and splitting limit how much they copy for bookmarks and named destinations, and say so in plain words before anything changes (SM3; source build).
- The tool guides for forms, comments, pages and image PDFs no longer call working features unavailable (SM6; docs).
- The feature list now says which comment, redaction and page-move actions 0.3.1 has, adds "Open with", and corrects the Fill forms limits (SM6; docs).
- Several message bars share at most 30% of the window height and scroll, so the status bar stays in reach (SM3; source build).
- Escape and Cancel in Replace strict text ask before typed text is discarded; the comment question was checked in the source build (SM3).
- Under typed text refused because the source changed, the message names the step that works first: copy it, Discard, then save a copy (SM3; source build).
- With many tabs the active one is scrolled into view and one scroll bar shows; the Pages panel buttons are styled (SM3; source build).
- The refusal for a PDF changed or removed on disk now says what to do next (SM3; source build).
- In a low window the quick toolbar is compact and scrolls in its own space, and focus can no longer scroll the whole app (SM3; source build).
- The searchable copy panel and its "Unfinished searchable copies" button have their own row under the top bar and cover nothing (SM3; source build).
- Escape and Cancel in Fill forms and in the comment editor ask before typed work is discarded (SM3; source build).
- The Combine message about attached files says when the Attachments panel does not list them (SM3; source build).
- Combine, Insert and Replace count shared values they write out more than once in the same limit, and keep shared page resources as one object (SM3; source build).
- Combine, Insert and Replace limit how much they copy per file when pages share links, and say so in plain words (SM3; source build).
- Combine, Insert and Replace ignore a second set of document details that MuPDF writes where it has no meaning (SM3; source build).
- Combine, Insert and Replace accept a PDF in which several pages share one link, as some programs write it: each page gets its own link (SM3; source build).
- Combine, Insert and Replace say in plain words what a refused PDF has, such as page labels or layers, and what to do about it (SM3; source build).
- The tests of large OCR jobs wait for the clean-up at the start to end, so they also hold on a busy computer (SM4; tests only).
- A searchable copy that keeps its pages treats a temporary copy left on another drive as a large OCR job does: only its own drive counts, and the app says where it is (SM4; source build).
- The message about a temporary copy left by a large OCR job stays until the file is gone or you close it, and only the file's own drive counts (SM4; source build).
- The message about a kept OCR result now says when OCR may have to run again, and appears only when the result really is kept (SM4; source build).
- What is left of a discarded large OCR job offers only Discard, discarding no longer freezes the window, and an unreadable record of saved parts is asked about (SM4; source build).
- Every try to remove a large OCR job's folder now holds the folder and checks that it is not a link (SM4; source build).
- A temporary copy that a large OCR job cannot remove beside its destination is now named to you and removed at a later start; a missing drive blocks nothing (SM4; source build).
- The test that stops the OCR engine in the middle of a page no longer depends on how fast the engine is (SM4; tests only).
- A test shows that a large OCR job begun by an older build resumes to a copy with the right text on every page (SM4; tests only).
- When memory is too short to save a searchable copy after OCR, the OCR result is now kept and the next try saves it without a new OCR (SM4; source build).
- Discarding a large OCR job reports success only when all its files are gone; if one is in use it says so, and the job can be discarded again (SM4; source build).
- Redacted copies, tests: the made-up tables no longer print one cell over the next (SM2; tests only).
- Redacted copies: stronger cover tests, unit tests for bars and tall boxes, and the guide names Insert pages too (SM2; tests and guide only).
- Second window: the re-check of its web view folder no longer removes a lock file (SM6; source build).
- Second window: its web view folder is checked again once locked; a stale release line is corrected (SM6; source build).
- Test: the two content-only render modes are pinned to draw nothing beyond the page content (SM6; tests only).
- Second window: the place of its own web view folders is now held while it is checked and emptied (SM6, SM7 note; source build).
- Test: a file dropped during a pen stroke or shape drag is refused and the drawing is kept (SM6; front-end test only).
- Docs: the installer OCR section and the roadmap's working rules are up to date; which installer builds are checked is stated exactly (SM6).
- The file dialog library no longer brings in its Linux desktop packages; the dependency audit is clean again (SM0; source build).
- Redacted copies: a marked page gets no text when no line of text lies close to a box; a far one no longer sets the tilt (SM2; source build).
- Redacted copies: the tilt of a page is measured from the lines near each box; a page where those lines are missing or differ too much gets no text (SM2; source build).
- A large OCR test no longer freezes the test run when the PC is very busy (SM0; tests only).
- Redacted copies: dark scan edges, frames, lines and photos no longer hide a page's tilt; a page whose tilt is not clear gets no text (SM2; source build).
- Fixed the searchable PDF test that still expected codes in order of first use (SM3; source build).
- Searchable copies give each page's new characters sorted codes, and are tested with delete, combine and replace (SM3; source build).
- The redaction guide says to share the redacted copy itself, not the original with a redacted page put back (SM0; docs only).
- Merged master (`fe303b5`) into the searchable redaction branch (SM2; source build).
- Redacted copies: tilt is measured without the boxes, pages over 5 degrees get no text, sideways lines count; OCR accepts pages without text (SM2 R2; source build).
- Merged `sm0/integration-k` into the searchable redaction branch (SM2; source build).
- Searchable redacted copies leave out every line that a box touches; this replaces the rule for widely spaced words (SM2 R2; source build).
- Searchable redacted copies also leave out pieces of widely spaced words beside a box, and the app and guide state the limit that remains (SM2 R2 review fixes; source build).
- Merged `sm0/integration-h` into the searchable redaction branch (SM2; source build).
- Redacted copies can be made searchable again by OCR of the blacked pictures; words near a mark are left out, and boxes that something continues past are listed (SM2 R2; source build).
- Removing pages reads a page drawn in several parts as it is drawn, so no picture it shows is taken for unused (SM3; source build).
- Merge: master (large OCR jobs, kept searchable copies) joins the Combine work (SM3; source build).
- Removing pages cleans only real resource lists, and leaves every list whole when a drawing could be read two ways (SM3; source build).
- Removing pages also drops patterns and named properties only they used, and the warning now covers fonts and headings (SM3; source build).
- Combine, Insert and Replace keep chapters in place when bookmarks are joined, and drop anything extra held in document settings (SM3; source build).
- Delete, Extract, Split and Replace leave out pictures that only the removed pages showed, where that can be told for certain (SM3; source build).
- Combine, Insert and Replace keep only text in the description of a linked file (SM3; source build).
- Combine, Insert and Replace name accessibility tags as the reason when they refuse a tagged file (SM3; source build).
- Combine, Insert and Replace keep the bookmarks of both files (SM3; source build).
- Combine, Insert and Replace keep only standard entries on comments, so nothing hidden rides along, and say when something was removed (SM3; source build).
- Combine, Insert and Replace take the first file's viewer settings, language, colour profile and extensions, and say when the second differs (SM3; source build).
- Combine, Insert and Replace drop links to network paths however they are written, and refuse odd pointers to comments (SM3; source build).
- Merge: the opening limits, open-from-Windows and Compare fixes join the Combine, Insert and Replace work, whose new loads are within the limits (SM3; source build).
- Combine, Insert and Replace keep comments and ordinary links, leave out an empty form, and say which links, scripts and media they remove (SM3; source build).
- Combine, Insert and Replace drop a claim of accessibility tags from a file that has no tag tree, and name files alike in every warning (SM3; source build).
- Combine, Insert and Replace accept files with a tab order, an empty comment list or other programs' private data, and say what they leave out (SM3; source build).
2026-12-26: Cancel, Resume, Save in parts and Save elsewhere of a large OCR job act only on the job they were pressed for (source build).
2026-12-26: The list of unfinished searchable copies is read again when the window gets the focus, and a copy finished elsewhere is no longer called damaged (source build).
2026-12-26: A large OCR job (picture copy) running in one window can no longer be resumed, discarded or cleaned up from another (source build).
2026-12-26: A searchable-copy status query that fails at start no longer raises an alert when no copy is known (source build).
- Two source checks know the new searchable-copy code: no process start is hidden, and redaction draws as before (SM0; tests only).
- The test of cancelling a comparison no longer times its own preparation; Cancel itself was not slow (SM5; tests only).
- Two checks of searchable copies that need real files or a lot of memory are listed as run by hand (SM0).
- The folders that separate windows leave behind are removed at the next normal start (SM1; source build).
- A PDF opened while the app's window hangs now appears in a second window instead of an empty one (SM1; source build).
- Searchable copy: the kept list can be brought back, Discard asks first, a fault shows as paused, every page without text is named (SM4; source build).
- Searchable copy: a stopped PDF engine never counts against a page; other word rules re-read pages; an already saved copy finishes (SM4; source build).
- Searchable copy: the privacy text now says what is not encrypted, what a crash can leave, and that a paused copy is no backup (SM4; source build).
- Searchable copy: tried in a debug source build on 60 made-up pages: pause, close, continue, save, search, cancel (SM4; docs).
- Searchable copy: unreadable pages no longer block a job, light tight covers drop the word, the copy takes its folder's permissions (SM4; source build).
- Searchable copy: guide, privacy text and features list (SM4; docs; source build only).
- Searchable copy: the lockdown test also covers a copy made this way: its actions are kept and none runs in the app's engine (SM4; tests only).
- Make searchable copy (keep pages): menu item, dialog, progress panel and the list of unfinished copies (SM4; source build, app not run).
- Searchable copy: kept work that cannot be read for a moment is kept and can be tried again, not called damaged (SM4; source build).
- Load guard: the searchable copy's exception is now four exact lines (SM4; tests only).
- Searchable copy: a word under a cover in the tone of its ink or background is left out (SM4; source build).
- Searchable copy: a finished copy another program holds pauses the job instead of deleting it (SM4; source build).
- Searchable copy: a failing OCR engine pauses the job, and its failures are tried again on resume (SM4; source build).
- Searchable copy: a half copy left by a crash goes at the next start and at resume; clean-up runs at every start (SM4; source build).
- Searchable copy: the kept document and words are encrypted for the Windows user (SM4; source build).
- Searchable copy (not in the app yet): pause and cancel stop the OCR engine on the page it is reading; tried with the real engine (SM4; source build).
- Searchable copy: tests that an owner-unlocked or scrambled-attachment document gets no job folder (SM4; source build; tests only).
- Searchable copy (not in the app yet): the finished copy must open within the opening limits, and low memory pauses the job (SM4; source build).
- Merged the opening limits, Fill & Sign and opening from Windows into the searchable-copy branch; its own reads use the limits for admitted files (SM4; source build).
- Searchable copy (not in the app yet): the resumable job that reads, adds the text, checks the copy and names it without replacing a file (SM4; source build).
- Searchable copy (not in the app yet): review fixes. Page order is checked against the page tree, check 2 is stricter, and the writer holds about half as much memory (SM4; source build).
- Searchable copy on the original pages, slice 3: only words the reader can see and the page lacks are chosen; the text of each page is compared (SM4; source build; not in the app yet).
- Searchable copy on the original pages, slice 2: the text is appended to an unchanged copy and every added byte is checked (SM4; source build; not in the app yet).
- Searchable copy on the original pages, slice 1: the invisible text can be placed on a page without changing how it looks (SM4; source build; not in the app yet).
- A test recovers bookmark, label, comment and Fill & Sign edits together on a tagged PDF and saves with the tags unchanged (SM3; test only).
- The "Open with" installer check accepts any default PDF app and proves that it stays the same (SM1; scripts only; not yet run on GitHub).
- The eight new crash recovery tests for bookmarks and page labels run in the automatic check, each alone (SM0).
- A test restores a Fill & Sign mark on a tagged PDF from its recovery record and saves it with the tags unchanged (SM5; test and comment only).
- Merge: comments on tagged PDFs with the limits when opening PDFs; a tagged copy that cannot be read back for lack of memory says so (SM5; source build).
- Merge: comments on tagged PDFs with Fill & Sign and deleting after reopening; the check on tagged copies allows the deletions (SM5; source build).
- The check for tagged PDFs goes through an annotation list that several pages share only once (SM5; source build).
- PDFs with accessibility tags can now be commented on; new comments are not tagged, and the Comments panel says so (SM5; source build).
- Checking the copy of a very large tagged PDF takes about a third less time and memory (SM5; source build).
- A copy of a tagged PDF is checked to keep its accessibility tags before it is written; commenting on tagged PDFs is still off (SM5; source build).
- Merge: opening limits, opening PDFs from Windows and the Compare fix, with the crash recovery of bookmark and page-label edits (SM3; source build).
- Merge: Fill & Sign with the crash recovery of bookmark and page-label edits; one record holds and restores all of them together (SM3; source build).
- After a restore, Organize pages knows at once that page-label edits are pending; more tests for restored bookmarks and labels (SM3; source build).
- Panel notes, the recovery-point notice and the guides now say that bookmark and page-label edits are kept for crash recovery, and that typed text is stored plain (SM3; source build).
- Bookmark and page-label edits are kept for crash recovery like page edits; panel texts and guides still say otherwise until the next slice (SM3; source build).
- Tests now hold the exact bytes of crash-recovery versions 4 and 5, taken from the code before version 7 (SM3; tests only).
- The crash-recovery file has a format for edited bookmarks and page labels (version 7); the app does not write or read it yet (SM3; source build).
- Every integration test program builds again, and the CI and capability script tests match the merged code (SM5; tests and scripts only).
- The list of third-party notices matches the packages of the merged branches again (SM0).
- Text read for a comparison is let go of at its end, also when the PDF engine's queue is full (SM5; source build).
- A finished comparison is no longer lost when the PDF engine is busy with an open or a save (SM5; source build).
- Compare tests no longer fail when the PC is busy; the time limits in the app are unchanged (SM5; tests only).
- Editing bookmarks and page labels also asks again after a refusal for low memory (SM5; source build).
- Fill & Sign asks again after a refusal for low memory, instead of staying refused until the PDF is opened again (SM5; source build).
- When memory runs out after OCR, the message now always says that the OCR result was not kept (SM5; source build).
- Merge: Fill & Sign and the lighter Compare files, together with the memory, time and depth limits when opening PDFs (SM5; source build).
- A searchable copy checks memory before OCR starts, and says so when memory runs out after it; the limit messages were seen in a running debug build (SM5; source build).
- Low memory is named as the reason in forms, page labels and attachments, and a new copy that cannot be read back for lack of memory is not written (SM5; source build).
- Unlocked copies and the newest shape, text box and tab changes are read within the memory, time and depth limits too, with the newer messages for unreadable PDFs (SM5; source build).
- A release no longer accepts a security notice check from an earlier attempt or from more than a day ago (SM5; workflow files, not yet run on GitHub).
- Opening a PDF now has memory, time and depth limits, through a changed copy of lopdf kept in `src-tauri/vendor` (SM5; source build).
- Five Rust packages updated to fix published security notices; a new weekly check reports such notices and holds a release until they are dealt with (SM5; source build).
- The installer check waits for the real end of an uninstall (SM1; not run yet).
- PDFs from Windows that could not be opened stay listed until the message is dismissed (SM1; source build).
- A workflow checks install, update and uninstall of the "Open with" entries on a GitHub machine; not run yet (SM1).
- A later start opens its PDFs itself when the first window never came up (SM1; source build).
- The installer adds the app to "Open with" for PDFs without becoming the default; not yet proven on a real install (SM1; source build).
- A PDF from Windows opens in one tab only, waits for every tool in use, and leaves errors on screen (SM1; source build).
- A second start opens its PDFs in the window that is already open, or in its own when that one does not answer (SM1; source build; not in the installer yet).
- The app opens PDFs given to it at the start, one tab each, and says which ones wait or failed (SM1; source build; not in the installer yet).
- Tests only: two script checks follow the interface source after the Fill & Sign and autofill merge (SM0).
- Compare says that text typed with Fill & Sign is compared, and a file with unsaved comments or marks needs less memory too (SM3; source build).
- Comparing encrypted files that open without a password also needs less memory (SM1; source build).
- Moving a text box with the arrow keys no longer scrolls the page between two moves (SM1; source build).
- Compare says that comments, text boxes and other marks added on top of a page are not compared (SM1; source build).
- Compare marks only differences near an unread character as uncertain, and never says "no differences" while there is one (SM1; source build).
- Comparing long files needs much less memory, except for files that ask for a password, because pages are read through a short-lived second document (SM1; source build).
- Moving a shape with the arrow keys no longer scrolls the page between two moves (SM1; source build).
- Compare files says that the place of text on a page is not compared, and waits while refused text is unfinished (SM3; source build).
- Fill & Sign: Combine, Insert and Replace ask about hidden additions; Compare reads typed text; tall signatures stay small; no spelling check on its fields (SM3; source build).
- Merge: Fill & Sign with the warning in "About this build" when autofill stays on (SM3; source build).
- "About this build" warns if autofill could not be switched off; Fill forms choice fields tried in a debug build (SM3; source build).
- Merge: Fill & Sign with autofill and password saving switched off (SM3; source build).
- Merge: Fill & Sign with Compare files, Select as the start tool, deleting saved shapes and text boxes, and the no-recovery tab mark (SM3; source build).
- Fill & Sign tool: text, date, tick, cross, dot and a picture of a signature on a page; not a digital signature (SM3; source build).
- Fill & Sign, back end only: commands to place, change and check text, ticks and signature pictures, with refusals and warnings; no controls yet (SM3; source build).
- WebView2 autofill and password saving are now off, so typed text can't be kept that way (SM3; source build).
- The mark for unsaved bookmark edits stays when a copy left such a bookmark out, or when replies arrive out of order (SM3; source build).
- Three refusals about saved shapes and comments no longer blame other apps wrongly or leave comments out of a count (SM3; source build).
- A tab with unsaved bookmark or page-label edits is marked as without crash recovery until a full copy is saved (SM3; source build).
- Shapes and text boxes the app saved can be deleted after reopening, from the list or the page, also in PDFs with an empty form; the list says when a reply prevents it (SM3; source build).
- The app's own text boxes can be edited and deleted after a saved copy is reopened, under the same rule as shapes; no text box button on this branch (SM3; source build).
- The app's own shapes can be moved, restyled and deleted after a saved copy is reopened, while they are still exactly as the app wrote them (SM3; source build).
- Trial fixes, review follow-up: view-only reason stays with its PDF; unlock and restore messages corrected (SM3; source build).
- Trial fixes: text works right after an owner unlock, Restore says when nothing is stored, unreadable and view-only files are explained plainly (SM3; source build).
- Script tests no longer fail on short hang limits on a busy PC; limits that a test proves are unchanged (SM1; tests only).
- The 50-file limit never drops a starred file, and a history clear that cannot be saved says so (SM1; source build).
- Starts with Select, unbuilt tools listed under Planned, Clear file history asks and keeps starred files (SM1; source build).
- PDF helper: a failure to end a discarded helper is now recorded, and its test watches a held handle, not a process id (SM3; source build).
- The installed reading check follows the text box tool (SM0; test only)
- Fixed: F5 and Ctrl+R no longer reload the app and lose unsaved work; with Comment on, only the edge of a text box takes clicks (SM3; source build).
- Text boxes and the unreachable page-marks groundwork are joined: one crash-recovery record holds and restores both (SM3; source build).
- Text boxes: the tool itself (X): click or drag, type, edit, colour, size, move and delete; typed text counts as unsaved (SM3, P2-8; source build).
- PDFs that carry an empty form with no fields can now be commented on; real forms are still refused (SM3; source build).
- The commenting check for forms stands apart from the one for tagged PDFs; no change for users (SM3).
- The document view keeps its scroll position, zoom and focus after a change, undo and redo (SM1; source build).
- Compare files: a changed minus sign or number range near a line-end hyphen is now always reported, and pages with unexplained characters are named as not read reliably (SM2; source build).
- **Compare files** in All tools lists the text differences between two open PDFs, links each to its pages and names the pages that were not compared (SM2; source build, not tried in the running app).
- Groundwork for comparing the text of two open PDFs: reads both files page by page, finds the differences and writes nothing; no button yet (SM2; source build).
- After an owner unlock, a copy is now also refused when a damaged attachment, or one of its details, could not be decrypted (SM1; source build).
- Merged the crash-recovery, Attachments, view-only, page-marks and arrow work with the text box back end (SM3; source build).
- Text boxes, back end only: new ones and edits of other apps' are saved and crash-recoverable, and your own no longer block deleting or extracting pages; no controls yet (SM3; source build).
- CI runs every native test file, not only the app's own tests and the recovery store; two stale searchable-PDF tests are fixed (SM4).
- Fixed: a saved arrow can be picked by clicking it and made thicker; lines with a head are called arrows (SM3; source build).
- A held Enter or Space no longer runs on from a Menu item into the dialog it opens, and a PDF that waits for crash recovery at start says so (SM1; source build).
- Files the app cannot read completely are now view-only: editing, saving and unlocking refuse with a plain message, viewing is unaffected (SM5; source build).
- The gaps list and changelog describe crash recovery of the unreachable page-marks groundwork correctly (SM3; text only).
- The unreachable page-marks groundwork places marks faster on large files; saving still reads every marked page again (SM3; source build).
- The unreachable page-marks groundwork is kept in crash recovery, encrypted for the Windows user, and what a killed process left there is cleared at the next start (SM3; source build).
- The unreachable page-marks groundwork uses the shared object-number rule, and refuses a mark that could not be saved when it is placed (SM3; source build).
- The unreachable page-marks groundwork limits memory and repeated reading, and drops colours hidden under transparent pixels (SM3; source build).
- Groundwork for typing text, ticks and a signature onto a page: model and writer only, not reachable in the app yet (SM3; source build).
- When crash-recovery storage is filling up, the app now clears old records of finished PDFs at startup; records that hold unsaved edits are never removed (SM5; source build).
- Crash recovery now removes its own leftover temporary files; saved recovery data is not touched (SM5; source build).
- Restore reads crash-recovery data again once it owns it, and bookmark-only tabs are no longer marked as without crash recovery (SM5; source build).
- Merged the crash-recovery ownership work with the Attachments panel; an owner unlock now both refreshes the panel and marks the PDF as without crash recovery (SM1; source build).
- The owner-password unlock also refuses a `/Crypt` filter named through a reference, and tests now cover the attachment check on Combine, page insertion and replacement (SM1; source build).
- Merged the object-numbering, OCR pause and recovery clean-up work with the Attachments panel and its copy checks (SM1; source build).
- The owner-password unlock is refused when it would damage text the security left unencrypted; Fill forms joins the refused copies, which now name the attachments (SM1; source build).
- After an owner-password unlock, Save a Copy is refused when an attachment may still be scrambled, because the copy would hide it (SM1; source build).
- Merged the redaction, shape, drag-reorder and usability work with the Attachments panel; a running attachment save now holds closing and updating (SM1; source build).
- Attachments: refuses any file whose decryption cannot be proven, checks size and damage before the save dialog, and refreshes after an owner unlock (SM1; source build).
- Attachments panel: lists files stored in a PDF and saves one at a time with a cleaned name and the Mark of the Web; never opens them (SM1; source build).
- Set aside refuses crash-recovery data that another open tab is using, and data that restore would refuse is checked again once this copy owns it (SM5; source build).
- A PDF without crash recovery says so for as long as that lasts: a notice over that PDF only, and a mark on its tab (SM5; source build).
- A tab left open after Discard and close could not finish can always be discarded again, and its edits get crash recovery back (SM5; source build).
- A PDF whose crash-recovery data cannot be offered right now opens anyway and says why; messages name another window or copy of the app when that is the owner (SM5; source build).
- A PDF that was moved or changed on disk after editing can now be undone, saved as a copy, discarded and closed (SM5; source build).
- If Discard and close cannot finish, every open PDF now keeps its edits, bookmarks and page labels (SM5; source build).
- Opening a PDF that is already being edited in another tab or another running copy of the app no longer offers or replaces its crash-recovery data (SM5; source build).
- Large-document OCR: a pause or cancel no longer writes the finished pages still waiting; up to 5 are redone on resume (SM4; source build).
- A saved copy no longer gives a new object a number that a broken reference in the file already names, and object numbers above 8,388,607 are refused (SM5; source build).
- Closing the window, closing a tab and installing an update now share one check, which covers shapes and pen strokes under the pointer (SM2; source build).
- Escape now asks before dropping redaction marks; the same key press used to cancel its own question (SM2; source build).
- Installing an update is refused, with the reason, whenever closing the window would be refused or asked about (SM2; source build).
- The window stays open, and says why, while any page has unapplied redaction marks (SM2; source build).
- Redaction: marks work on every page on screen, are never dropped without a question, and a failed save no longer names the folder (SM2; source build).
- Redaction memory measured: private bytes stay flat over 98 and 1,500 synthetic pages (SM2; release test build, documentation only).
- Redaction marks on many pages, saved as an image-only new copy that is checked from disk before it gets its name (SM2; source build, not exercised in the running app).
- Text boxes (groundwork, not wired): review fixes. Text with no colour of its own is black over a fill; spaces no longer add, indent or split lines (SM3; source and tests).
- Text boxes (groundwork, not wired): real Adobe widths for the 12 Latin standard fonts now drive line breaks, alignment and overflow detection (SM3; source and tests).
- Fixed: closing a tab during the first pen stroke no longer loses the stroke (SM3, P2-10 8c; source build).
- Merged the SM1 unsaved-drawing, drag-reorder and usability work with the shape tools (SM3, P2-10 8c; source build).
- Fixed: moving or restyling a shape in a reopened copy no longer stops Save or recovery after a page is deleted (SM3, P2-10 8c; source build).
- Fixed: adding a shape no longer stops Save after deleting or extracting pages, also after reopening the copy (SM3, P2-10 8c; source build).
- Shape review fixes: clicks inside a shape reach the page; locked and read-only annotations are not moved or restyled (SM3, P2-10 8c; source build).
- Shape tools: draw rectangles, ovals, lines and arrows; move and restyle them and other apps' shapes; a drawing in progress blocks closing (SM3, P2-10 8c; source build, not tried in the app).
- The signed-file check that runs stops after a fixed amount of work, and the file then opens read-only (SM3; source build).
- Signed files are recognised in more forms, so page tools, comments, saving and form filling refuse them (SM3; source build).
- Large-document OCR: screen readers hear "Pausing…" when Pause is clicked (SM4; source build).
- OCR tests (SM4, test code only): the cancel, unwind and host-exit tests now fail if the engine is not killed.
- OCR docs: 0.3.1's searchable copy refuses real scans for two reasons; both are now named (review P2-1; SM4; docs only).
- Large-document OCR: Pause now shows "Pausing…" until the job has stopped, which can take many seconds on a slow disk (SM4; source build).
- OCR docs match 0.3.1 and mark what is only in source, including that 0.3.1's searchable copy can refuse real scans (SM4; docs only).
- OCR tests (SM4, test code only): the pause test's waits report instead of hanging, the stop wait and engine timeout are pinned, and fake-engine tests no longer depend on 30 s.
- Test only: each vitest run writes under its own `target/vitest-*` folder, removed when all tests pass and kept when any fails (SM5).
- Test only: the 16 load failures were test deadlines; CPU budgets now count processor time and child-process tests have longer backstops (SM5).
- Internal: the worker's new-render bookkeeping is now one function, shared with the test helper; no behaviour change (SM5).
- Test only: an idle-machine probe and a fixed 2 to 10 s band catch a wrong child reap timeout without a load-dependent assertion (SM5).
- Test only: the guard against starting processes outside the spawn lock now catches multi-line and stored-command forms (SM5).
- Redaction marks can no longer strand the window, and a refused drawing no longer blocks Save a copy (SM1; source build).
- A drawing that cannot be saved no longer traps the tab or window, and closing warns in more cases (SM1; source build).
- Split and Extract of selected pages work again after all page labels are removed (SM1; source build).
- Dropping a PDF on the window is refused while redaction marks are unapplied or any dialog, including Organizer's, is open (SM1; source build).
- Closing Bookmarks or Page labels before an edit finishes no longer leaves the tab unmarked as unsaved (SM1; source build).
- Shortcuts such as Ctrl+W and Ctrl+Z no longer act on the document behind Fill forms or any other open dialog (SM1; source build).
- Pen: a drawing finished while the previous one is still saving is queued and saved after it; a failed save keeps the strokes on screen to retry or undo (SM1; source build).
- Review fixes: dark-theme buttons, Menu Tab and shortcuts, blank form names, form-filling wording (SM1; source build).
- Fill existing fields shows a field's readable name (/TU), cleaned as untrusted text (SM1; source build).
- The close warning no longer says that only page and bookmark edits are lost (SM1; source build).
- Ctrl+plus and Ctrl+minus zoom like the zoom buttons; Ctrl+0 still fits the page (SM1; source build).
- In-app feature texts now come from one list checked against docs/features.md: Comment and OCR are described correctly (SM1; source build).
- Docs: list the Draw tool and Replace strict text; H selects the Hand tool rather than toggling it (SM1).
- Menu keyboard use: focus moves in, arrows work, Escape and outside click close it and return focus (SM1; source build).
- Disabled items now look disabled, the Menu and right rail fit 900x600, dark-theme colours and 10 px text are fixed (SM1; source build).
- Organize pages: a slip near the grid edge or a release outside it no longer moves pages, and undo or any outside change clears the page selection (SM2; source build).
- Organize pages: **Move to page** now takes several selected pages, so a multi-page move works from the keyboard (SM2; source build).
- Organize pages: drag one page or the whole selection to a new place, with a marker, edge scrolling and Escape to cancel; one undo step per drop (SM2; source build).
- Review fixes: every hosted installer build and the publisher signer now refuse a debug-only executable (plain `npm run installer` is not checked); recovery and comments/forms are marked from the 0.3.1 checks (SM6).
- Installer scripts honour `CARGO_TARGET_DIR`, and `release.yml` rechecks the tracked tree after its test gates; not yet run hosted (SM6).
- Release build: `release.yml` now fails if the packaged executable contains either debug-only setting name; not yet run hosted (SM6).
- Docs: features that an installed check exercised on 0.3.1 or its signed rehearsal build are now marked "in 0.3.1" instead of "source build" (SM6).
- Test only: every ignored Rust test must now be classified, the bare-`tar` check reads every PowerShell script under `scripts`, and new test scratch stays off C: (SM6).
- Third-party notices now include Adobe's notice for the Core 14 AFM font widths compiled into the app (SM6; source build).
- PDFium setup and draft reconstruction now run Windows' own `tar.exe` by full path, so a Git `tar` first on PATH no longer breaks extraction (SM6).
- Test only: the ignored-probe test keeps its local scratch off drive C: when the checkout is on another drive; CI is unchanged (SM6).
- Test only: the ignored-probe contract test now reads the Rust module tree, checking full test paths and forms the old scan missed (SM6).
- Recovery data now names the saved notes and drawings you deleted, so deleting the last one and changing pages can be recovered again (SM5; review follow-up; source build).
- Keep recovered edits no longer deletes saved notes or drawings that an older version's recovery data never listed; that data is kept and can be set aside (SM5; source build).
- The old project name is gone from script and test names, variables, paths and doc links; recovery files keep `.smacrec`, and nothing changed for installed copies (SM0).
- Test only: the ignored-probe contract test no longer depends on terminal colour or wrapping, which failed CI on `b906c13` (SM0).
- Shapes review follow-up: refuse patch object 0 and lines with no stroke; AltGr dead keys stay in text fields; more restore tests; 18th ignored probe (SM3, P2-10 8b-p3; source build).
- Test only: load-flake fixes. The cleanup-ordering test hands its backlog to the worker in one piece; child-process and qpdf tests no longer count child start-up against tight clocks (SM5).
- Recovery storage P3s: overflow guards use the shared storage-limit text; app tests pin that closing a tab drops its recovery block (SM5, review nits; source build).
- OCR tests load-tolerant (SM4, test code only): the stderr-allowlist test's fake engine now reads stdin first, and the prompt-pause test times only the stop's own wait (no disk in it) with a latched render.
- Ignored-probe CI: a contract test now compares the probe list with the source's "must run alone" tests, so a new unlisted probe fails CI. The fake-cargo test covers success and crash cases (SM6; tests only).
- The ignored-probe CI step is capped at 10 minutes, so a hung probe fails its step instead of using up the job (SM6; CI and tests only).
- CI runs the 17 ignored PDFium probes one at a time, each needing exactly one pass, and every Rust workflow pins its toolchain to 1.100.1. Cache cleanup can no longer skip E2 (SM6; CI and tests only).
- Shape commands: create, update and delete app shapes, move and restyle other apps' shapes, on the durable comment path; no UI yet (SM3, P2-10 8b part 3; source build).
- Shapes in crash recovery: app shapes and shape patches map into journal v4 bit for bit; restore re-runs the writer's checks and refuses whole on a mismatch (SM3, P2-10 8b part 2; source build).
- Shapes in the editing plan: app shapes and net patches to other apps' shapes, checked by validate_plan and replayed by the writer; no command yet (SM3, P2-10 8b part 1; source build).
- Pen: printable AltGr characters in a text field stay with the field, and Ctrl+Z on the pen's own width or colour control takes back a held stroke (SM3, pen review P3s; source build).
- Recovery storage: the notice now says "Until enough of that data is removed", and Show quarantine folder also appears beside the generic storage-limit message (Joshua 2026-12-07; SM5, source build).
- Pen review fixes: Ctrl+Z and toolbar Undo take back a held stroke; D/H stay out of text fields; D ignored in Organize; scroll-safe strokes (SM3, P2-7b UI).
- Pen frontend, part 2: Draw tool (D); strokes drawn without leaving it become one drawing; red, 1 pt, 100%, palette and custom colour; move, restyle, delete (SM3, P2-7b UI).
