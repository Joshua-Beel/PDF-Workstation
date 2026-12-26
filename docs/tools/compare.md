# Compare files

The source build can compare the text of the pages in two open PDFs and list what was added, removed or changed. It only reads: nothing is saved, stored or changed.

## Use it

1. Open both PDFs, go to **All tools** and choose **Compare files**.
2. Choose the **Old file** and the **New file**. The PDF you are looking at starts as the new one.
3. Choose **Compare text**. You can keep reading while it runs, and you can cancel.
4. Each difference shows the old and new text with a few words around it. Choose a page button to go to that page in that file.

Unsaved page changes, such as deleted, moved or cropped pages, are included, and the panel says so. Text typed with **Fill & Sign**, typed signatures included, is compared by its words, saved or not. Comments, text boxes and other marks added on top of a page are not compared, saved or not. If you edit or close either file, the result is discarded; compare again. Going to Home, All tools or Organize pages, or marking areas to redact, also ends the result.

## What counts

- Letters, case, digits, signs, punctuation and currency marks count. "1 000" and "1000" are different.
- The amount of space between words, line breaks, joined letters such as "ﬁ", soft hyphens inside words and the hyphen at the end of a line do not count. Every other hyphen counts, because it can be a minus sign or a range. So a word split at a line end, such as "re-" and "sign", is taken as "resign". A word split over a page break is shown as a difference.
- Text that only moved to another page is not a difference. Text that moved past other text is shown as removed in one place and added in another, but only when the file stores it in a new order.
- Where text is on a page is not compared, and the result says so. **Fill & Sign** stores its text after the page's own text, so an X moved from one box to another is not shown as a difference. Look at the pages of a filled-in form yourself.

## What the result does not cover

- Text typed with **Fill & Sign**, typed signatures included, is compared by its words, not its place. Comments, text boxes and other marks added on top of a page, such as ticks, crosses, dots and drawn or picture signatures, are not compared, in this app or another one. Words in a text box can differ without any sign of it.
- Pictures, drawings and form entries are not compared.
- A page can look different from the text stored in it, and only the stored text is compared. Check important pages yourself.
- A scanned page has no text until OCR adds it. Pages without text are listed as not compared.
- Pages with characters that the file does not explain are listed as not read reliably, never as compared. Some fonts store bullets this way. As long as there is such a page, the result never says that there are no differences.
- Text outside the visible part of a page, for example after a crop, is not compared.
- Programs store text in different orders, so two pages that look the same can show differences.
- Text without spaces between words, such as Chinese or Japanese, is compared line by line, so other line breaks show as differences.

A difference that a page without readable text, or a character that could not be read, may have caused says so. For a single character that means a difference within five words of it. When the file does not show which characters are affected, it means every difference on that page or within five words of it.

## Limits

- 2,000 pages, 1,000,000 words and 8,000,000 characters for each file, 1 MiB of text for a page, 90 seconds for reading and 120 seconds in total. After that, the panel only waits to check that neither file changed. That can take longer while another file is being opened or saved, and it can be cancelled. At a limit, the panel lists the pages of each file that were compared and those that were not.
- The first 1,000 differences are shown, and all are counted. Long passages are cut with "…".
- When finding the exact words takes too long, a difference is shown larger than it is, and the panel says so.
- A PDF that does not allow text extraction is refused.

Invisible and direction-changing characters are shown as their code, such as `[U+202E]`.

This is source-build evidence from synthetic files, with one short trial in the running app. It has not been tried with arbitrary real PDFs.
