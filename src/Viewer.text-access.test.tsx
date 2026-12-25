import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Viewer from './Viewer';
import { pageTextGeometry, renderPage } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ renderPage: vi.fn(), retryPdfEngine: vi.fn(), pageTextGeometry: vi.fn() }));
vi.mock('./CommentLayer', () => ({ default: () => null }));

const info: DocumentInfo = { id: 3, revision: 0, name: 'a.pdf', path: 'C:/a.pdf', pages: [{ width: 612, height: 792 }], dirty: false, can_undo: false, can_redo: false };
const viewport = { scrollTop: 0, scrollLeft: 0, scrollTo: vi.fn(), setPointerCapture: vi.fn() };
const view = (textAccess: number) => <Viewer document={info} textAccess={textAccess} zoom={100} fit="none" target={{ page: 0, token: 0 }} onPage={vi.fn()} hand={false} />;

beforeEach(() => {
  vi.useFakeTimers(); vi.clearAllMocks();
  vi.mocked(renderPage).mockResolvedValue('blob:test');
  vi.mocked(pageTextGeometry).mockRejectedValue('This PDF does not allow text and graphics extraction.');
  vi.stubGlobal('window', { devicePixelRatio: 1, setTimeout, clearTimeout });
  vi.stubGlobal('URL', { revokeObjectURL: vi.fn() });
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

it('passes a change of text access down to the page, which asks for its text again', async () => {
  let ui!: ReactTestRenderer;
  act(() => { ui = create(view(0), { createNodeMock: () => viewport }); });
  await act(async () => { vi.advanceTimersByTime(35); await Promise.resolve(); });
  await act(async () => { ui.root.findByType('img').props.onLoad(); });
  expect(pageTextGeometry).toHaveBeenCalledTimes(1);
  await act(async () => { ui.update(view(1)); });
  expect(pageTextGeometry).toHaveBeenCalledTimes(2);
});
