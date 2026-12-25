//! Placed marks (`fill_items.rs`) to and from the recovery journal's form (`recovery_marks.rs`), one for one. A drawn
//! signature or picture that several marks share stays shared.

use crate::{
    editor::{CropBox, PageSpec},
    fill_items::{FillImage, FillItem, FillKind, FillText, Mark, Signature, Strokes},
    recovery_journal::{MarkContent, MarkDrawing, MarkPicture, MarkedPage, RecoveryMark, RecoveryMarkKind, RecoveryMarks, RecoveryRect, SourceIdentity},
};
use std::{collections::HashMap, sync::Arc};

/// The plan's marks, encrypted for a record of `source`; `None` when it has none.
pub(crate) fn sealed(plan: &[PageSpec], source: SourceIdentity) -> Result<Option<RecoveryMarks>, String> {
    if !crate::fill_write::has_items(plan) { return Ok(None); }
    let mut content = MarkContent::default();
    let (mut drawings, mut pictures) = (HashMap::new(), HashMap::new());
    for spec in plan.iter().filter(|spec| !spec.fills.is_empty()) {
        let items = spec.fills.iter().map(|item| RecoveryMark {
            id: item.id.clone(),
            rect: RecoveryRect { left: item.rect.left, bottom: item.rect.bottom, right: item.rect.right, top: item.rect.top },
            turns: item.turns,
            color: item.colour,
            kind: match &item.kind {
                FillKind::Text(text) => RecoveryMarkKind::Text { text: text.text.clone(), size: text.size },
                FillKind::Mark { mark: Mark::Tick, width } => RecoveryMarkKind::Tick { width: *width },
                FillKind::Mark { mark: Mark::Cross, width } => RecoveryMarkKind::Cross { width: *width },
                FillKind::Mark { mark: Mark::Dot, width } => RecoveryMarkKind::Dot { width: *width },
                FillKind::Mark { mark: Mark::Line, width } => RecoveryMarkKind::Line { width: *width },
                FillKind::Mark { mark: Mark::Box, width } => RecoveryMarkKind::Box { width: *width },
                FillKind::Signature(Signature::Text(text)) => RecoveryMarkKind::SignatureText { text: text.text.clone(), size: text.size },
                FillKind::Signature(Signature::Strokes(strokes)) => RecoveryMarkKind::SignatureDrawing(*drawings.entry(Arc::as_ptr(strokes)).or_insert_with(|| {
                    content.drawings.push(MarkDrawing { strokes: strokes.strokes().to_vec(), width: strokes.width() });
                    content.drawings.len() as u32 - 1
                })),
                FillKind::Signature(Signature::Image(image)) => RecoveryMarkKind::SignaturePicture(*pictures.entry(Arc::as_ptr(image)).or_insert_with(|| {
                    let (width, height) = image.size();
                    content.pictures.push(MarkPicture { width, height, rgb: image.rgb().to_vec(), alpha: image.alpha().map(<[u8]>::to_vec) });
                    content.pictures.len() as u32 - 1
                })),
            },
        }).collect();
        content.pages.push(MarkedPage { source: u32::try_from(spec.source).map_err(|_| "Recovery page mapping is too large.")?, items });
    }
    RecoveryMarks::seal(content, source).map(Some)
}

/// The marks of each source page. Every value goes through the model's own checks: the picture and stroke checks
/// here, the rest in `validate_plan`, which the caller runs on the whole plan.
pub(crate) fn restored(marks: Option<&RecoveryMarks>) -> Result<HashMap<usize, Vec<FillItem>>, String> {
    let Some(marks) = marks else { return Ok(HashMap::new()) };
    let content = marks.content().ok_or("Recovery mark state is invalid.")?;
    let drawings = content.drawings.iter().map(|drawing| Strokes::new(drawing.strokes.clone(), drawing.width).map(Arc::new)).collect::<Result<Vec<_>, _>>()?;
    let pictures = content.pictures.iter().map(|picture| FillImage::from_stored(picture.width, picture.height, &picture.rgb, picture.alpha.as_deref()).map(Arc::new)).collect::<Result<Vec<_>, _>>()?;
    content.pages.iter().map(|page| {
        let items = page.items.iter().map(|item| Ok(FillItem {
            id: item.id.clone(),
            rect: CropBox { left: item.rect.left, bottom: item.rect.bottom, right: item.rect.right, top: item.rect.top },
            turns: item.turns,
            colour: item.color,
            kind: match &item.kind {
                RecoveryMarkKind::Text { text, size } => FillKind::Text(FillText { text: text.clone(), size: *size }),
                RecoveryMarkKind::Tick { width } => FillKind::Mark { mark: Mark::Tick, width: *width },
                RecoveryMarkKind::Cross { width } => FillKind::Mark { mark: Mark::Cross, width: *width },
                RecoveryMarkKind::Dot { width } => FillKind::Mark { mark: Mark::Dot, width: *width },
                RecoveryMarkKind::Line { width } => FillKind::Mark { mark: Mark::Line, width: *width },
                RecoveryMarkKind::Box { width } => FillKind::Mark { mark: Mark::Box, width: *width },
                RecoveryMarkKind::SignatureText { text, size } => FillKind::Signature(Signature::Text(FillText { text: text.clone(), size: *size })),
                RecoveryMarkKind::SignatureDrawing(index) => FillKind::Signature(Signature::Strokes(drawings.get(*index as usize).ok_or("Recovery mark state is invalid.")?.clone())),
                RecoveryMarkKind::SignaturePicture(index) => FillKind::Signature(Signature::Image(pictures.get(*index as usize).ok_or("Recovery mark state is invalid.")?.clone())),
            },
        })).collect::<Result<Vec<_>, String>>()?;
        Ok((usize::try_from(page.source).map_err(|_| "Recovery page mapping is invalid.")?, items))
    }).collect()
}
