import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createShape, deleteShape, moveOtherShape, restyleOtherShape, updateShape, type AppShape, type DocumentAnnotations, type ShapeInput, type ShapePoint, type ShapeStyleInput } from './bridge';
import type { DocumentInfo } from './model';
import { appKey, createInput, hasFill, otherShape, SHAPE_DEFAULT_STYLE, SHAPE_TOOLS, updateInput, type OtherShape, type ShapeStyle, type ShapeTool } from './shapeInput';
import type { ShapeView } from './ShapeLayer';
import { ColourSwatches, OpacitySelect, WidthSelect } from './ShapeStylePanel';
import s from './PenTool.module.css';

type Mutate = (operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => Promise<void>;
export type ShapeSelection = { type: 'app'; key: string; shape: AppShape } | { type: 'other'; key: string; shape: OtherShape };
export type ShapeToolState = ReturnType<typeof useShapeTool>;

/**
 * The shape tools' state (P2-10 8c, Joshua 168): rectangle, oval, line and arrow drawn by dragging; the app's own
 * shapes, saved ones included, move, restyle and delete through `update_shape` and `delete_shape`; other apps' shapes move
 * and restyle only, as far as the list offers it.
 */
export function useShapeTool({ doc, busy, annotations, active, setActive, otherToolActive, selecting, loadError = '', mutate, report }: { doc: DocumentInfo | undefined; busy: boolean; annotations: DocumentAnnotations | null; active: boolean; setActive: (active: boolean) => void; otherToolActive: boolean; selecting: boolean; loadError?: string; mutate: Mutate; report: (message: string) => void }) {
  const [tool, setTool] = useState<ShapeTool>('rectangle');
  const [style, setStyle] = useState<ShapeStyle>(SHAPE_DEFAULT_STYLE);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [drawing, setDrawing] = useState(false);
  const refocus = useRef<string | null>(null);
  const latest = useRef({ mutate, report, tool, style });
  latest.current = { mutate, report, tool, style };
  const supported = annotations?.status === 'supported';
  const own = useMemo(() => supported ? annotations?.shapes ?? [] : [], [annotations, supported]);
  const others = useMemo(() => supported ? (annotations?.viewOnly ?? []).map(otherShape).filter((shape): shape is OtherShape => shape !== null) : [], [annotations, supported]);
  const find = (key: string): ShapeSelection | null => {
    const mine = own.find(shape => appKey(shape.id) === key);
    if (mine) return { type: 'app', key, shape: mine };
    const other = others.find(shape => shape.key === key);
    return other ? { type: 'other', key, shape: other } : null;
  };
  const selectedRef = useRef<ShapeSelection | null>(null);
  const selected = selectedKey === null ? null : find(selectedKey) ?? (selectedRef.current?.key === selectedKey ? selectedRef.current : null);
  selectedRef.current = selected;

  const run = useCallback((failure: string, operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => {
    void latest.current.mutate(operation).catch(reason => latest.current.report(`${failure} ${String(reason)}`));
  }, []);
  const create = useCallback((page: number, start: ShapePoint, end: ShapePoint, pageWidth: number, pageHeight: number) => {
    const input = createInput(latest.current.tool, start, end, latest.current.style, pageWidth, pageHeight);
    if (input) run('The shape was not added.', (document, currentPage) => createShape(document.id, document.revision, page, input, currentPage));
  }, [run]);
  const move = useCallback((selection: ShapeSelection, dx: number, dy: number) => {
    if (selection.type === 'other') {
      const { page, object } = selection.shape;
      run('The shape was not moved.', (document, currentPage) => moveOtherShape(document.id, document.revision, page, object, dx, dy, currentPage));
      return;
    }
    const input = updateInput(selection.shape, { dx, dy });
    if (input) run('The shape was not moved.', (document, currentPage) => updateShape(document.id, document.revision, selection.shape.id, input, currentPage));
  }, [run]);
  const select = useCallback((selection: ShapeSelection) => { selectedRef.current = selection; setSelectedKey(selection.key); }, []);

  useEffect(() => { if (otherToolActive) setActive(false); }, [otherToolActive]);
  useEffect(() => { setActive(false); setSelectedKey(null); setDrawing(false); refocus.current = null; }, [doc?.id]);
  useEffect(() => { if (!selecting) refocus.current = null; }, [selecting]);

  const available = active && !!doc && supported;
  const view = useMemo<ShapeView | undefined>(() => !doc || !supported ? undefined : { active: available && !busy, tool, style, shapes: own, others, selectable: selecting && !busy, onCreate: create, onSelect: select, onMove: move, onDrawing: setDrawing, refocus }, [doc, supported, available, busy, tool, style, own, others, selecting, create, select, move]);
  return {
    // Why dragging does nothing yet, while the list of this page's annotations is not there.
    waiting: !active || !doc || annotations ? null : loadError ? `Drawing is unavailable. ${loadError}` : 'Loading this page\u2019s annotations\u2026',
    active, available, busy: busy || !supported, tool, setTool, style, setStyle, view, drawing, selected,
    reason: !active || !doc || !annotations || supported ? null : `Drawing is unavailable. ${annotations.reason || 'This PDF has annotations or structure this build does not change.'}`,
    selectKey: (key: string) => { const found = find(key); if (found) select(found); },
    closeEditor: () => setSelectedKey(null),
    /** Whether a shape moved with the keyboard still has to take focus back. */
    refocusing: () => refocus.current !== null,
    move: (selection: ShapeSelection, dx: number, dy: number) => latest.current.mutate((document, currentPage) => {
      if (selection.type === 'other') return moveOtherShape(document.id, document.revision, selection.shape.page, selection.shape.object, dx, dy, currentPage);
      const input = updateInput(selection.shape, { dx, dy });
      return input ? updateShape(document.id, document.revision, selection.shape.id, input, currentPage) : Promise.reject(new Error('This shape cannot be read on this page.'));
    }),
    update: (shape: AppShape, input: ShapeInput) => latest.current.mutate((document, currentPage) => updateShape(document.id, document.revision, shape.id, input, currentPage)),
    restyleOther: (shape: OtherShape, change: ShapeStyleInput) => latest.current.mutate((document, currentPage) => restyleOtherShape(document.id, document.revision, shape.page, shape.object, change, currentPage)),
    remove: (shape: AppShape) => latest.current.mutate((document, currentPage) => deleteShape(document.id, document.revision, shape.id, currentPage)),
  };
}

/** The shape tools' options bar, shown while a shape tool is active. */
export function ShapeOptions({ shapes }: { shapes: ShapeToolState }) {
  if (!shapes.active) return null;
  const { style, setStyle, tool, busy } = shapes;
  const kind = tool === 'rectangle' ? 'square' : tool === 'oval' ? 'circle' : 'line';
  return <div className={s.options} role="toolbar" aria-label="Shape options">
    {shapes.reason ? <p role="status">{shapes.reason}</p> : <>
      <div role="group" aria-label="Shape">{SHAPE_TOOLS.map(entry => <button key={entry.tool} type="button" className={`${s.done} ${entry.tool === tool ? s.chosen : ''}`} aria-pressed={entry.tool === tool} onClick={() => shapes.setTool(entry.tool)}>{entry.name}</button>)}</div>
      <ColourSwatches legend="Shape colour" custom="Custom shape colour" value={style.stroke} disabled={busy} change={stroke => setStyle({ ...style, stroke })} />
      {hasFill(kind) && <ColourSwatches legend="Fill colour" custom="Custom fill colour" value={style.interior} disabled={busy} none="No fill" change={interior => setStyle({ ...style, interior })} />}
      <WidthSelect label="Shape width" value={style.width} disabled={busy} change={width => { if (width !== undefined) setStyle({ ...style, width }); }} />
      <OpacitySelect label="Shape opacity" value={style.opacity} disabled={busy} change={opacity => setStyle({ ...style, opacity })} />
      <p role="status">{shapes.waiting ?? 'Drag on a page to draw. Escape cancels a drag.'}</p>
    </>}
  </div>;
}
