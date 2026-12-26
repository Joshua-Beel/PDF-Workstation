import type { Annotation, DocumentAnnotations, Drawing, ViewOnlyAnnotation } from './bridge';
import type { DocumentInfo } from './model';
import { appKey, hasHead, onPage, otherShape, shapeName } from './shapeInput';
import { canChange, otherTextBoxOf, textBoxKey } from './textBoxInput';
import s from './CommentsPanel.module.css';

const typeNames: Record<string, string> = { Text: 'Sticky note', FreeText: 'Text box', Highlight: 'Highlight', Underline: 'Underline', StrikeOut: 'Strikethrough', Squiggly: 'Squiggly underline', Ink: 'Drawing', Line: 'Line', Square: 'Rectangle', Circle: 'Oval', Polygon: 'Polygon', PolyLine: 'Polygon line', Stamp: 'Stamp', Caret: 'Inserted text', FileAttachment: 'Attachment', Redact: 'Redaction mark (not applied)', Sound: 'Media (not played)', Movie: 'Media (not played)', Screen: 'Media (not played)', RichMedia: 'Media (not played)', '3D': '3D content (not shown)', Watermark: 'Watermark', Projection: 'Projection' };

function ViewOnlyList({ items, truncated, onSelectShape, onSelectTextBox }: { items: ViewOnlyAnnotation[]; truncated: number; onSelectShape?: (key: string) => void; onSelectTextBox?: (key: string) => void }) {
  if (!items.length && !truncated) return null;
  // Only a shape or text box the list offers to change gets an Edit button; a refused one shows why.
  const shapes = items.map(item => onSelectShape ? otherShape(item) : null);
  const boxes = items.map(item => onSelectTextBox ? otherTextBoxOf(item) : null);
  const editable = items.map((_, index) => { const shape = shapes[index], box = boxes[index]; return !!shape && (shape.move.allowed || shape.style.allowed) || !!box && canChange(box); });
  const refusal = (index: number) => (shapes[index] ?? boxes[index])?.move.reason?.text ?? (onSelectTextBox && items[index].textBox?.move.reason?.text);
  const changeable = [shapes.some((_, index) => shapes[index] && editable[index]) && 'A shape with an Edit button can be moved or restyled', boxes.some((_, index) => boxes[index] && editable[index]) && 'a text box with an Edit button can be changed'].filter(Boolean).join('; ');
  return <>
    <p>{editable.some(Boolean)
      ? `${items.length + truncated === 1 ? 'This annotation' : `These ${items.length + truncated} annotations`} came with the file. ${changeable.charAt(0).toUpperCase()}${changeable.slice(1)}; anything else is kept as saved.`
      : `${items.length + truncated === 1 ? 'This annotation is shown and kept as saved.' : `These ${items.length + truncated} annotations are shown and kept as saved.`} This build cannot change them yet.`}</p>
    <ul className={s.viewOnly} aria-label={editable.some(Boolean) ? 'Other annotations' : 'Annotations (view only)'}>{items.map((item, index) => <li key={index}>
      <strong>{item.reply ? 'Reply · ' : ''}{item.shape?.arrow ? 'Arrow' : typeNames[item.subtype] ?? 'Annotation'} · Page {item.page + 1}</strong>
      {(item.author || item.modified) && <small>{[item.author, item.modified].filter(Boolean).join(' · ')}</small>}
      {item.contents && <span>{item.contents}</span>}
      {editable[index] && <button type="button" aria-label={`Edit ${(item.shape?.arrow ? 'Arrow' : typeNames[item.subtype] ?? 'shape').toLowerCase()} on page ${item.page + 1}`} onClick={() => boxes[index] ? onSelectTextBox!(boxes[index]!.key) : onSelectShape!(shapes[index]!.key)}>Edit</button>}
      {!editable[index] && refusal(index) && <small>{refusal(index)}</small>}
      {(shapes[index] ?? boxes[index])?.held && <small>{(shapes[index] ?? boxes[index])!.held!.text}</small>}
    </li>)}</ul>
    {truncated > 0 && <p>{truncated} more not listed.</p>}
  </>;
}

export default function CommentsPanel({ document, page, annotations, error, selectedId, onAddComment, onAddHighlight, onSelect, onSelectDrawing, onSelectShape, onSelectTextBox, close }: { document: DocumentInfo; page: number; annotations: DocumentAnnotations | null; error: string; selectedId: string | null; onAddComment: () => void; onAddHighlight: () => void; onSelect: (annotation: Annotation) => void; onSelectDrawing?: (drawing: Drawing) => void; onSelectShape?: (key: string, page: number) => void; onSelectTextBox?: (key: string, page: number) => void; close: () => void }) {
  return <aside className={s.panel} aria-label="Comments">
    <div className={s.heading}><h2>Comments</h2><button aria-label="Close comments" onClick={close}>×</button></div>
    {error ? <p role="alert">{error}</p> : !annotations ? <p role="status">Loading comments…</p> : annotations.status === 'unsupported' ? <><p role="status">Commenting is unavailable. {annotations.reason || 'This PDF has annotations or structure this build does not change.'}</p><ViewOnlyList items={annotations.viewOnly ?? []} truncated={annotations.viewOnlyTruncated ?? 0} /></> : <>
      <button className={s.add} onClick={onAddComment}>Add comment on page {page + 1}</button><button className={s.add} onClick={onAddHighlight}>Add area highlight on page {page + 1}</button>
      {annotations.tagged && <p>This PDF has accessibility tags. New comments are not tagged.</p>}
      {!annotations.annotations.length ? <p>{annotations.viewOnly?.length ? 'No comments or highlights of your own yet.' : 'No comments or highlights yet.'}</p> : <div className={s.notes}>{annotations.annotations.map(annotation => <button key={annotation.id} className={annotation.id === selectedId ? s.selected : ''} onClick={() => onSelect(annotation)}><strong>{annotation.kind === 'note' ? 'Comment' : 'Highlight'} · Page {annotation.page + 1}</strong><span>{annotation.rect ? annotation.contents || 'No description' : `${annotation.contents || 'No description'} (hidden by the current crop)`}</span></button>)}</div>}
      {onSelectDrawing && annotations.drawings?.length ? <div className={s.notes} role="group" aria-label="Drawings">{annotations.drawings.map(drawing => <button key={drawing.id} className={drawing.id === selectedId ? s.selected : ''} onClick={() => onSelectDrawing(drawing)}><strong>Drawing · Page {drawing.page + 1}</strong><span>{drawing.rect ? 'Pen drawing' : 'Pen drawing (hidden by the current crop)'}</span></button>)}</div> : null}
      {onSelectShape && annotations.shapes?.length ? <div className={s.notes} role="group" aria-label="Shapes">{annotations.shapes.map(shape => <button key={shape.id} onClick={() => onSelectShape(appKey(shape.id), shape.page)}><strong>{shapeName(shape.kind, hasHead(shape.endings))} · Page {shape.page + 1}</strong><span>{!shape.rect || onPage(shape.rect) ? 'Shape' : 'Shape (hidden by the current crop)'}</span></button>)}</div> : null}
      {onSelectTextBox && annotations.textBoxes?.length ? <div className={s.notes} role="group" aria-label="Text boxes">{annotations.textBoxes.map(box => <button key={box.id} onClick={() => onSelectTextBox(textBoxKey(box.id), box.page)}><strong>Text box · Page {box.page + 1}</strong><span>{box.text}{!box.rect || onPage(box.rect) ? '' : ' (hidden by the current crop)'}</span>{box.overflow && <span>Some of this text is cut off.</span>}</button>)}</div> : null}
      <ViewOnlyList items={annotations.viewOnly ?? []} truncated={annotations.viewOnlyTruncated ?? 0} onSelectTextBox={onSelectTextBox && (key => onSelectTextBox(key, annotations.viewOnly.find(item => otherTextBoxOf(item)?.key === key)!.page))} onSelectShape={onSelectShape && (key => onSelectShape(key, annotations.viewOnly.find(item => otherShape(item)?.key === key)!.page))} />
    </>}
  </aside>;
}
