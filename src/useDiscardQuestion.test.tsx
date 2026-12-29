import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { describe, expect, it, vi } from 'vitest';
import CommentEditor, { type AnnotationDraft } from './CommentEditor';
import ConfirmDialog from './ConfirmDialog';
import FillFormsDialog from './FillFormsDialog';
import type { DocumentFormFields } from './bridge';
import type { DocumentInfo } from './model';

const document: DocumentInfo = { id: 4, name: 'form.pdf', path: 'C:/form.pdf', pages: [{ width: 612, height: 792 }], revision: 7, dirty: false, can_undo: false, can_redo: false };
const fields: DocumentFormFields = { documentId: 4, revision: 7, status: 'supported', reason: null, input: 'printable-latin1', valueByteLimit: 4096, fields: [{ kind: 'text', fieldId: 'name', name: 'Name', page: 0, value: 'Ada', maxLength: null }] };
const node = { createNodeMock: (element: { type: unknown }) => element.type === 'dialog' ? { showModal: vi.fn() } : null };
const button = (ui: ReactTestRenderer, label: string) => ui.root.findAllByType('button').find(item => item.children.join('') === label)!;
const escape = (repeat = false) => ({ key: 'Escape', repeat, preventDefault: vi.fn(), stopPropagation: vi.fn() });
const form = (ui: ReactTestRenderer) => ui.root.findAllByType('dialog')[0];
const asked = (ui: ReactTestRenderer) => ui.root.findAllByType(ConfirmDialog);

async function forms() {
  const close = vi.fn();
  let ui!: ReactTestRenderer;
  await act(async () => { ui = create(<FillFormsDialog document={document} formFields={fields} error="" busy={false} fill={vi.fn()} close={close} />, node); });
  const type = (value: string) => act(() => ui.root.findByProps({ 'aria-label': 'Name' }).props.onChange({ target: { value } }));
  return { ui, close, type };
}
const leaves = {
  Escape: (ui: ReactTestRenderer) => form(ui).props.onKeyDown(escape()),
  'a cancel request': (ui: ReactTestRenderer) => form(ui).props.onCancel({ preventDefault: vi.fn() }),
  Cancel: (ui: ReactTestRenderer) => button(ui, 'Cancel').props.onClick(),
};

describe('leaving a dialog with typed work', () => {
  for (const [way, leave] of Object.entries(leaves)) it(`asks before ${way} drops changed form entries, and keeps them on Cancel`, async () => {
    const { ui, close, type } = await forms();
    type('Grace');
    act(() => { leave(ui); });
    expect(close).not.toHaveBeenCalled();
    expect(asked(ui)).toHaveLength(1);
    expect(asked(ui)[0].findAllByType('button').map(item => item.children.join(''))).toEqual(['Cancel', 'Discard entries']);
    const key = escape();
    act(() => asked(ui)[0].findByType('dialog').props.onKeyDown(key));
    expect(key.preventDefault).toHaveBeenCalled();
    expect(asked(ui)).toHaveLength(0);
    expect(ui.root.findByProps({ 'aria-label': 'Name' }).props.value).toBe('Grace');
    expect(close).not.toHaveBeenCalled();
    act(() => { leave(ui); });
    act(() => button(ui, 'Discard entries').props.onClick());
    expect(close).toHaveBeenCalledOnce();
    act(() => ui.unmount());
  });

  it('closes an untouched or reverted form at once, and ignores a repeating Escape', async () => {
    const { ui, close, type } = await forms();
    type('Grace'); type('Ada');
    act(() => form(ui).props.onKeyDown(escape(true)));
    expect(close).not.toHaveBeenCalled();
    act(() => form(ui).props.onKeyDown(escape()));
    expect(close).toHaveBeenCalledOnce();
    expect(asked(ui)).toHaveLength(0);
    act(() => ui.unmount());
  });

  for (const [way, leave] of Object.entries(leaves)) it(`asks before ${way} drops a typed comment`, async () => {
    const close = vi.fn();
    const draft: AnnotationDraft = { kind: 'create', type: 'note', page: 0, rect: { x: 0, y: 0, width: 0.1, height: 0.1 } };
    let ui!: ReactTestRenderer;
    await act(async () => { ui = create(<CommentEditor draft={draft} busy={false} save={vi.fn()} close={close} />, node); });
    act(() => ui.root.findByType('textarea').props.onChange({ target: { value: 'check this figure' } }));
    act(() => { leave(ui); });
    expect(close).not.toHaveBeenCalled();
    act(() => button(ui, 'Discard text').props.onClick());
    expect(close).toHaveBeenCalledOnce();
    act(() => ui.unmount());
  });
});
