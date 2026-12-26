# Fill & Sign

Fill & Sign (source build) puts text, a date, ticks, crosses, dots, or a picture of a signature on a page that has no form fields for them. Choose **Fill & Sign** on the quick toolbar or in All tools.

A signature made here is a picture. It does not prove who signed or protect the file from changes, and anyone with a PDF editor can remove or copy it.

## Add something

Choose what to add in the bar, then click a page. **Place on page** puts it halfway down the current page, for use with the keyboard; text and dates start near the left edge.

- **Text** and **Date:** click where the line starts and type. A date starts as today's and can be changed first. **Enter**, **Escape**, **Add**, or a click elsewhere adds it; that click does nothing else. **Discard** drops it, after a question if there is text. It is one line of Helvetica, in Western European characters. A line that does not fit on the page is refused with the reason, and what you typed stays on screen.
- **Tick**, **Cross** and **Dot:** one click places one.
- **Signature:** choose **Create signature**, then type a name, draw, or choose a PNG or JPEG of up to 10 MB. A click places it, as often as you need. A white background in a picture stays white. A tall signature is made at most half as high as the chosen width. A large picture is made smaller, which makes very fine lines fainter; the preview shows it. The file's name and hidden details are not kept.

The bar sets the size and colour of what you add next. An addition is shown with a dashed outline until the app has checked it. If the page cannot take it, it disappears and the app says why.

Text being typed counts as unsaved: saving, printing, OCR, exporting a page image, redaction, changing the tab and closing wait until it is added or discarded. Until then it is not covered by crash recovery.

## Change something

While Fill & Sign is on, click an addition to change its text, size or colour, move it, or delete it. Drag it to move it. With the keyboard, **Tab** reaches each one, **Enter** opens it, the arrow keys move it (with **Shift**, further), and **Delete** removes it. **Undo** and **Redo** work as for other edits.

This works only until you save. In the saved copy the additions are part of the page and can no longer be moved or deleted with this tool; the open document keeps them editable. If a crop would hide an addition, or a form field or comment would cover it, the app asks before it saves, also when it combines files or inserts or replaces pages. Hidden is not removed: other people can find what a crop hides.

## Which PDFs

Signed or certified PDFs, encrypted PDFs, XFA forms, and files that say they follow PDF/A are refused, as are pages whose content this app cannot read completely. For a PDF with form fields, fill the form first and save the copy, then add text, marks or a signature to that copy. A PDF with accessibility tags can take additions; its tags stay as they were, the additions are not tagged, and the copy is checked before it is written. A PDF unlocked with its owner password can take additions, but the copy has no password and the additions are not kept for crash recovery.

## Where your signature is kept

A signature is not remembered for the next time you open the app, and there is no setting for it. **Remove signature** takes it out of the bar. Placed text, marks and signatures that are not saved yet are kept in the crash-recovery record on this PC, encrypted for your Windows account. Saving a copy does not remove them; undoing them or discarding the edits does. Records that were set aside stay until you delete them.

Redaction of several pages and OCR write pictures of the pages to a work folder while they run, and those show your additions. If the app stops during OCR, that picture can stay in the Windows temporary folder until OCR is used again a day or more later. OCR of a large document can outlast the app, so it does not start or resume while the document has any: save a copy first, then run OCR on that copy.

Screen readers do not announce the additions in the saved copy. The output has not been tested in Acrobat. **Find text** and text selection do not see text you added until you open the saved copy; **Compare files** does, but it does not compare where the text is.
