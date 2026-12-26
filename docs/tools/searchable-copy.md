# Searchable copy that keeps the pages

The source build can save a new copy of a PDF that looks the same and has invisible text over its scanned words, so they can be searched, selected and copied. It is not in any release.

## Use it

1. Open a PDF. In the menu, choose **Make searchable copy (keep pages)…**.
2. Read what the copy holds, choose **Choose file and start**, and pick a new name. An existing file is never replaced.
3. A panel shows the progress. **Pause** keeps the work; **Cancel and discard** deletes it, after asking. You can keep reading.
4. When it says **Saved**, choose **Open copy**. The panel names the pages that received no text.

A paused or interrupted copy is listed every time the app starts, with the document's name and its age. **Continue** carries on, **Continue to another file…** lets you pick another name, and **Discard** deletes it, after asking. **Not now** folds the list away; the button **Unfinished searchable copies** brings it back. It does not need the document to be open, and it uses the document as it was when you started.

## What the copy holds

- The pages as they are, with their bookmarks, links, comments, forms and attachments, and your unsaved changes at the moment you started. The document you have open is not changed.
- Added text only where a page had none. A page that already has text keeps it, and only missing words are added. A page this app has already made searchable gets nothing.
- Scripts and open actions of the document. The app does not run them. The flattened picture copy (**Create searchable OCR copy**) removes them.
- In a tagged document, the added text is not tagged.

**This is not a redaction.** Hidden, covered and cropped-away content stays in the copy. To remove content, use [Redact](redaction.md). If you are making a redacted copy, choose searchable text there instead of running this on it later.

## What is stored while it runs

While the copy is being made or is paused, this computer keeps a full copy of the document, unsaved changes included, and the words read so far, in the app's local data folder. Both are encrypted for your Windows account. This keeps them from other accounts and from copies of the folder, not from programs running as you. While the finished file is being written it is not encrypted. The document's name and the chosen file's path are kept unencrypted.

A paused copy is not a backup: after a Windows password reset or in a new profile it may no longer be readable.

The work is deleted when the copy is saved, cancelled or discarded. A paused one is deleted when the app next starts after 7 days. If the app is killed or crashes, an unencrypted file, half written or a whole copy, may be left in the folder you chose, where others can read it if the folder is shared. It is removed the next time the app starts and can reach that folder.

## Limits and refusals

- Signed, certified, encrypted and restricted documents, documents that forbid copying text, and view-only documents are refused. A document unlocked with the owner password must be saved as an unlocked copy first.
- A word that something covers, or may cover, gets no text.
- A page whose text cannot be recognised is named when the copy is saved. Several in a row pause the job; on **Continue** they are tried once more, and are left without text if the engine still reads other pages.
- If a page would look different with its text, it is left without.
- The English OCR engine only. Recognition accuracy on real scans is not verified.
