# Raster redaction

The source build can create a new PDF copy with black rectangles over the areas you mark, on as many pages as you like. The copy is one picture per page. Where the OCR engine is part of the build, the copy can be made searchable again from those pictures.

## Use it

1. Open a PDF, go to **All tools** and choose **Redact a PDF**.
2. Go to a page and drag rectangles over what must go. Scroll to other pages and mark those too.
3. To mark the same place on other pages, choose **Repeat** beside an area. It uses the pages you type (such as `1-3, 5`), or all pages. Only the position is repeated: the content there can differ, so check each page. Pages of another displayed size (more than 0.01 pt different), and pages that are already full, are skipped and listed.
4. Choose **Review**. The review lists every marked page with its number of areas, the pages without marks (they keep everything visible), any skipped pages, and the suggested filename. If the name itself gives something away, change it in the next step.
   - The review first looks at the marked pages. It lists each box where something continues past the edge: part of a word may still show. Table lines cause this too. Look at each one, then tick **I looked at these boxes**, or go back and make the box larger.
   - **Make the copy searchable** is on when the OCR engine is available. Turn it off for pictures only. Pages too large for the engine, and marked pages that are too tilted or too dark, are listed; tick the box to leave those as pictures, or turn it off.
5. Choose **Create redacted copy** and pick a name. The panel shows progress and the expected size, and you can cancel until the file gets its name.

The copy opens in a new tab. The source file and its tab stay as they were. Escape, H, Select, Pan or × leaves the tool while no copy is being made, and asks first when areas are marked. A finished large OCR copy cannot be opened while areas are marked. Canceling the save picker or an error keeps the marks.

Marks show, and can be drawn, on every page on screen. To repeat or remove areas on a page that is not the current one, choose **Show** beside it under **All marked pages**.

## What the copy holds

- Every page of the current document, in its current order, at a fixed 150 DPI, with the marked areas black.
- No original text, editable text, vector content, forms, annotations, metadata, bookmarks or attachments. This applies to pages without marks too.
- What the viewer shows. Pages are rendered with the viewer's own settings, not print settings: content hidden on screen but set to print stays out, and a cover that shows on screen still covers. Content visible on screen but not set to print is in the copy; mark it if it must go. Layers are used in their default viewing state.

### Searchable text

The text comes only from recognising the finished pictures, with the marks already black. The text, forms, comments, bookmarks and properties of the source are never used. It is invisible, and some words may be wrong or missing.

Lines with a mark are left out of the searchable text. Every word at the height of a mark is left out, on both sides and across table columns and text columns, because it can be the remains of a covered word. For text that runs up or down the page, the same goes for every word above and below the mark. Words just above or below a mark, or joined to it by ink, are left out too. On a tilted or crowded page this can take a neighbouring line as well, and a word far along a tilted line can stay. The notice after saving says how many words were left out, never which.

A marked page whose text is tilted by more than 5 degrees, or that is too dark to measure, gets no searchable text at all, because its lines cannot be followed. The tilt is measured from the lines of text near each box. When no line of at least eight letters lies close to a box, or when the lines near the boxes differ too much, as on a strongly curved page, the page gets no searchable text either. The same happens with a box taller than about a quarter of the page when no text lies beside it. The review names these pages and asks before you go on. The boxes, the dark edges of a scan, frames, lines and photos do not count when the tilt is measured.

Part of a word can still remain, for example when a word is split at the end of a line, in a stamp that is tilted differently from the rest of the page, or in letters set one above the other or in steps. Cover such text completely. Anything outside a box stays visible and may be searchable. When a box ends in a gap between two letters, nothing crosses its edge, so the review does not list it. Make sure each box covers the whole word.

Very faint text that sticks out past a box may not be listed. Zoom in and check the edges yourself.

If recognition fails on any page, takes too long, or finds more different characters than the copy can hold, nothing is saved. The panel says why and offers a copy without searchable text as a separate button.

The width of a box can help someone guess what was under it. For sensitive words, cover the whole line. Anything that sticks out past a box stays visible.

## Limits

- 1 to 4,096 pages, 1 to 256 areas on a page and 4,096 areas in one copy.
- 32 megapixels for a page at 150 DPI (a 24 x 36 inch page fits), and 16,384 pixels for its longer side (about 109 inches). A larger page is refused with its page number and the limit it passes; it is never made smaller.
- About 5.59 megapixels for a page to be made searchable: 11 x 17 inches fits, 17 x 22 inches does not.
- The copy can be at most 1 GiB, and must fit beside the PDFs already open. After 16 pages the job stops early if the expected size is more than twice the limit.
- An area may reach 0.01 pt past the page edge through rounding and is cut there. Any other area that is not added is reported.
- Encrypted, restricted, signed or certified PDFs are refused. For a PDF opened with its owner password, save an unlocked copy first and redact that.
- Do not put a redacted page back into the original file with **Replace pages**, **Insert pages** or **Combine files** and treat the result as redacted. Parts of the old page, and the file's properties and bookmarks, can stay inside. Share the redacted copy itself.

## If something goes wrong

Any problem on any page stops the whole job: a render or write error, a changed or closed document, a failed check or a cancel. Nothing is saved and the work file is deleted. There is no resume and no partial copy.

The unfinished file is kept in the app's data folder, in `redaction-jobs`. It holds pages whose marks are already black, and no source name, destination or list of marks. Pages without marks are in it in full, as they are in the copy. If the app is killed, the folder is removed at the next start. A save to another drive first puts a temporary copy of the finished file beside the destination, and for that moment the folder also holds that copy's path, so that the next start can remove both.

While text is being recognised, two more things are kept in the Windows temporary folder:

- `pdf-workstation-ocr-…`, the OCR engine's working folder. The app puts nothing in it and removes it after each page. One left behind by a crash is removed by a later OCR run once it is a day old.
- `lp.…`, a file the OCR engine's image library can make of the page it is reading. The marks in it are already black, but it holds the rest of the page, or all of a page without marks. Windows removes it when the engine closes it or is stopped. A power cut could leave it behind.

## How the copy is checked

Before the file gets its name, separate code, which has only the compression library in common with the writer, reads it back from disk. It checks that every byte belongs to an expected object, that nothing but the page pictures and the planned invisible words is in the file, that no word is close to a mark, that the pages match the plan in order and size, and that every pixel under every mark is black. PDFium then reopens it. It must find exactly the planned words, or no text at all in a copy of pictures only, and no character may touch a mark. A copy never replaces an existing file.

Before a release that offers searchable copies, run the tests that need the real engine; CI has no engine and does not run them. One makes pairs of files that differ only under the marks and requires identical copies. The others cover parts of words, on tilted, sideways and crowded pages and beside a second large box too, and require that no piece is kept:

```powershell
$env:PDF_WORKSTATION_OCR_ENGINE_DIR = '<folder with bin/tesseract.exe and tessdata>'
cargo test --manifest-path src-tauri/Cargo.toml --bins redaction_text -- --ignored --test-threads=1
```

## Not covered

This is source-build evidence from synthetic files. Drawing marks with a pointer and saving in the installed app, arbitrary real PDFs, and other viewers have not been checked. Searchable copies were made by the tests with the real engine, not in the running app. The tool has no text search, adjustable DPI or draft undo.
