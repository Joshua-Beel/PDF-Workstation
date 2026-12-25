# Attachments

Source build only. The Attachments panel lists the files stored inside a PDF and saves them one at a time. It never opens, runs, previews or unpacks an attachment, and it never changes the PDF.

## Use it

1. Open **Pages** on the right, then choose **Attachments**.
2. Each row shows the file's name, type, size, description and modified date, when the PDF gives them. A file pinned to a page also shows its page.
3. Choose **Save attachment as…** and pick a place in the Windows save dialog.

## What is listed

- Files in the document's attachment list (`/Names /EmbeddedFiles`) and in its associated files (`/AF` in the catalog). A file in both is shown once.
- File-attachment annotations. Their page number follows page moves in the open document.
- Links to files outside the PDF, marked as not stored in the PDF. PDF Workstation does not follow them.
- Associated files that belong only to a page or another object are not listed.

A size marked "stated by the PDF" is the PDF's own claim. After saving, the panel shows the real size and says if the claim was wrong. Dates are shown as written, without converting the time zone.

## Safety

- The suggested name is cleaned: folders, invisible and direction-changing characters, characters Windows does not allow, and trailing dots and spaces are removed or replaced, and device names such as `CON` get a leading `_`. The type shown is always the real last extension, so `invoice.pdf.exe` shows as `.exe`.
- File types that can run programs, change settings or hold files that do, such as `.exe`, `.html` and `.zip`, show a warning.
- Saved files are marked as coming from the internet (Mark of the Web), so Windows can warn when they are opened. A drive that cannot hold the mark, such as many USB sticks, still gets the file, and the panel says so.
- An existing file is replaced only after Windows asks in the save dialog. A PDF that is open in PDF Workstation is never replaced.
- Data that is damaged, incomplete or too large is refused before the save dialog, and no partial file is left behind.
- In a protected PDF, an attachment is saved only when its decryption is proven, by its compression checksum or by matching the exact size the PDF gives. Any other attachment is refused, also after the owner password has lifted the security. The size counts only when decryption changed the data. This can refuse a good file whose size the PDF leaves out.
- After the owner password has lifted the security, every way of making a copy is refused if an attachment may still be scrambled, because the copy would not show it. The message names the attachments, and the original PDF is unchanged. This can refuse a PDF whose attachments are good: when the PDF leaves out the size of an uncompressed one, when one is stored in a form PDF Workstation cannot read, when one of its details, such as a date, could not be decrypted, or when there are more than 4,096.
- Copies made after an owner unlock by earlier source builds did not have this check. Make them again from the original PDF. Version 0.3.1 has no owner unlock.
- The owner password cannot lift security that leaves the pages or their text unencrypted, for example when only the attachments are encrypted. Removing it would damage the text. The PDF still opens for viewing.

## Limits

- 32 MiB per attachment after unpacking.
- 1,000 listed files; the panel says when a document has more.
- Stored data must be plain or use Flate, ASCIIHex or ASCII85 without a predictor.
- A protected PDF must allow text and graphics extraction. A PDF that needs a password to open has no attachments available until its owner password is used in Document properties > Security, because PDF Workstation does not keep the password. The panel lists again after the owner password is accepted.
