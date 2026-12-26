import { useEffect, useRef, useState, type PointerEvent } from 'react';
import { chooseSignaturePicture, signaturePicturePreview, type ShapePoint } from './bridge';
import { SIGNATURE_LINE } from './FillSignTool';
import { addPoint, drawnSignature, MAX_SIGNATURE_STROKES, type SignatureToPlace } from './fillSignInput';
import { blankText } from './textBoxInput';
import s from './PenTool.module.css';

type Way = 'type' | 'draw' | 'picture';
const PAD = { width: 440, height: 150 };
const path = (stroke: ShapePoint[]) => stroke.length === 1 ? `M${stroke[0]} l0.01 0` : `M${stroke.map(point => point.join(' ')).join(' L')}`;

/** Makes a signature to place: typed, drawn or from a picture. `cancel(true)` says that a newly chosen picture has replaced the one held natively. */
export default function SignatureDialog({ use, cancel }: { use: (signature: SignatureToPlace) => void; cancel: (replaced: boolean) => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [way, setWay] = useState<Way>('type');
  const [text, setText] = useState('');
  const strokes = useRef<ShapePoint[][]>([]);
  const [, redraw] = useState(0);
  const pen = useRef<number | null>(null);
  const [picture, setPicture] = useState<{ picture: string; width: number; height: number; url: string } | null>(null);
  const held = useRef<string | null>(null);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState('');
  const [leaving, setLeaving] = useState(false);
  const gone = useRef(false);
  const replaced = useRef(false);
  useEffect(() => { gone.current = false; dialog.current?.showModal?.(); return () => { gone.current = true; if (held.current) URL.revokeObjectURL(held.current); }; }, []);
  const at = (event: PointerEvent<SVGSVGElement>): ShapePoint | null => {
    const bounds = event.currentTarget.getBoundingClientRect();
    if (!(bounds.width > 0) || !(bounds.height > 0)) return null;
    const share = (value: number) => Math.max(0, Math.min(1, value));
    return [share((event.clientX - bounds.left) / bounds.width) * PAD.width, share((event.clientY - bounds.top) / bounds.height) * PAD.height];
  };
  const changed = () => { setLeaving(false); setError(''); redraw(value => value + 1); };
  const draw = (event: PointerEvent<SVGSVGElement>) => { const point = at(event); if (point && !addPoint(strokes.current, point)) setError('This drawing has reached its size limit. Undo a line to draw more.'); redraw(value => value + 1); };
  const down = (event: PointerEvent<SVGSVGElement>) => {
    if (event.button !== 0 || pen.current !== null) return;
    if (strokes.current.length >= MAX_SIGNATURE_STROKES) { setError('This drawing has reached its size limit. Undo a line to draw more.'); return; }
    event.preventDefault(); event.currentTarget.setPointerCapture?.(event.pointerId);
    pen.current = event.pointerId; strokes.current.push([]); changed(); draw(event);
    if (!strokes.current[strokes.current.length - 1].length) strokes.current.pop();
  };
  const up = (event: PointerEvent<SVGSVGElement>) => { if (pen.current === event.pointerId) { draw(event); pen.current = null; } };
  const choose = async () => {
    if (working) return;
    setWorking(true); setError(''); setLeaving(false);
    try {
      const chosen = await chooseSignaturePicture();
      if (!chosen || gone.current) return;
      replaced.current = true;
      const url = URL.createObjectURL(new Blob([await signaturePicturePreview(chosen.picture)], { type: 'image/png' }));
      if (gone.current) { URL.revokeObjectURL(url); return; }
      if (held.current) URL.revokeObjectURL(held.current);
      held.current = url; setPicture({ ...chosen, url });
    } catch (reason) { if (!gone.current) setError(String(reason)); } finally { if (!gone.current) setWorking(false); }
  };
  const ready: SignatureToPlace | null = way === 'type' ? blankText(text) ? null : { kind: 'text', text: text.trim() } : way === 'draw' ? drawnSignature(strokes.current) : picture && { kind: 'picture', picture: picture.picture, aspect: picture.width / picture.height, url: picture.url };
  const accept = () => { if (!ready || working) return; if (ready.kind === 'picture') held.current = null; use(ready); };
  const leave = () => { if (working) return; if (!leaving && (!blankText(text) || strokes.current.length)) setLeaving(true); else cancel(replaced.current); };
  return <dialog ref={dialog} className={s.dialog} aria-labelledby="signature-title" onCancel={event => { event.preventDefault(); leave(); }}>
    <h2 id="signature-title">Create a signature</h2>
    <fieldset><legend>How</legend>{([['type', 'Type'], ['draw', 'Draw'], ['picture', 'Picture']] as const).map(([value, name]) => <button key={value} type="button" className={way === value ? s.chosen : ''} aria-pressed={way === value} disabled={working} onClick={() => { setWay(value); setError(''); setLeaving(false); }}>{name}</button>)}</fieldset>
    {way === 'type' && <input className={s.signatureText} type="text" aria-label="Name to sign with" maxLength={200} spellCheck={false} autoComplete="off" value={text} onChange={event => { setText(event.target.value); setLeaving(false); setError(''); }} onKeyDown={event => { if (event.key === 'Enter' && !event.nativeEvent?.isComposing) { event.preventDefault(); accept(); } }} />}
    {way === 'draw' && <>
      <svg className={s.signaturePad} role="img" aria-label="Signature drawing area. Draw with a mouse, pen or finger. With the keyboard, use Type or Picture." viewBox={`0 0 ${PAD.width} ${PAD.height}`} onPointerDown={down} onPointerMove={event => { if (pen.current === event.pointerId) draw(event); }} onPointerUp={up} onPointerCancel={() => { pen.current = null; }}>{strokes.current.map((stroke, index) => <path key={index} d={path(stroke)} />)}</svg>
      <fieldset><button type="button" disabled={!strokes.current.length} onClick={() => { strokes.current.pop(); changed(); }}>Undo line</button><button type="button" disabled={!strokes.current.length} onClick={() => { strokes.current = []; changed(); }}>Clear</button></fieldset>
    </>}
    {way === 'picture' && <>
      <fieldset><button type="button" disabled={working} onClick={() => void choose()}>{picture ? 'Choose another picture\u2026' : 'Choose picture\u2026'}</button></fieldset>
      {picture && <img className={s.signaturePicture} src={picture.url} alt="The chosen signature picture" />}
      <p>PNG or JPEG, up to 10 MB. A white background stays white.</p>
    </>}
    {working && <p role="status">Reading the picture…</p>}
    {error && <p role="alert">{error}</p>}
    <p>{SIGNATURE_LINE}</p>
    {leaving && <p role="alert">This signature will be lost. Choose Discard signature to close.</p>}
    <div className={s.actions}><span /><button type="button" disabled={working} onClick={leave}>{leaving ? 'Discard signature' : 'Cancel'}</button><button type="button" className={s.confirm} disabled={!ready || working} onClick={accept}>Use signature</button></div>
  </dialog>;
}
