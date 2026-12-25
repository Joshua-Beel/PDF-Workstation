# Raster redaction

The source build can create a new PDF copy with black rectangles over the areas you mark, on as many pages as you like. The copy is one picture per page.

## Use it

1. Open a PDF, go to **All tools** and choose **Redact a PDF**.
2. Go to a page and drag rectangles over what must go. Scroll to other pages and mark those too.
3. To mark the same place on other pages, choose **Repeat** beside an area. It uses the pages you type (such as `1-3, 5`), or all pages. Only the position is repeated: the content there can differ, so check each page. Pages of another displayed size (more than 0.01 pt different), and pages that are already full, are skipped and listed.
4. Choose **Review**. The review lists every marked page with its number of areas, the pages without marks (they keep everything visible), any skipped pages, and the suggested filename. If the name itself gives something away, change it in the next step.
5. Choose **Create redacted copy** and pick a name. The panel shows progress and the expected size, and you can cancel until the file gets its name.

The copy opens in a new tab. The source file and its tab stay as they were. Escape, H, Select, Pan or × leaves the tool while no copy is being made, and asks first when areas are marked. A finished large OCR copy cannot be opened while areas are marked. Canceling the save picker or an error keeps the marks.

Marks show, and can be drawn, on every page on screen. To repeat or remove areas on a page that is not the current one, choose **Show** beside it under **All marked pages**.

## What the copy holds

- Every page of the current document, in its current order, at a fixed 150 DPI, with the marked areas black.
- No searchable or editable text, vector content, forms, annotations, metadata, bookmarks or attachments. This applies to pages without marks too.
- What the viewer shows. Pages are rendered with the viewer's own settings, not print settings: content hidden on screen but set to print stays out, and a cover that shows on screen still covers. Content visible on screen but not set to print is in the copy; mark it if it must go. Layers are used in their default viewing state.

The width of a box can help someone guess what was under it. For sensitive words, cover the whole line. Anything that sticks out past a box stays visible.

## Limits

- 1 to 4,096 pages, 1 to 256 areas on a page and 4,096 areas in one copy.
- 32 megapixels for a page at 150 DPI (a 24 x 36 inch page fits), and 16,384 pixels for its longer side (about 109 inches). A larger page is refused with its page number and the limit it passes; it is never made smaller.
- The copy can be at most 1 GiB, and must fit beside the PDFs already open. After 16 pages the job stops early if the expected size is more than twice the limit.
- An area may reach 0.01 pt past the page edge through rounding and is cut there. Any other area that is not added is reported.
- Encrypted, restricted, signed or certified PDFs are refused. For a PDF opened with its owner password, save an unlocked copy first and redact that.

## If something goes wrong

Any problem on any page stops the whole job: a render or write error, a changed or closed document, a failed check or a cancel. Nothing is saved and the work file is deleted. There is no resume and no partial copy.

The unfinished file is kept in the app's data folder, in `redaction-jobs`. It holds pages whose marks are already black, and no source name, destination or list of marks. Pages without marks are in it in full, as they are in the copy. If the app is killed, the folder is removed at the next start. A save to another drive first puts a temporary copy of the finished file beside the destination, and for that moment the folder also holds that copy's path, so that the next start can remove both.

## How the copy is checked

Before the file gets its name, separate code, which has only the compression library in common with the writer, reads it back from disk. It checks that every byte belongs to an expected object, that nothing but the page pictures is in the file, that the pages match the plan in order and size, and that every pixel under every mark is black. PDFium then reopens it and must find no text. A copy never replaces an existing file.

## Not covered

This is source-build evidence from synthetic files. Drawing marks with a pointer and saving in the installed app, arbitrary real PDFs, and other viewers have not been checked. The tool has no text search, adjustable DPI or draft undo.
