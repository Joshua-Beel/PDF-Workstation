import { beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { createDrawing, deleteDrawing, moveDrawing, restyleDrawing, type Drawing } from './bridge';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: () => true }));

beforeEach(() => { vi.clearAllMocks(); vi.mocked(invoke).mockResolvedValue({}); });

const drawing: Drawing = { id: 'd1', page: 2, rect: { x: .1, y: .1, width: .2, height: .2 }, color: [1, 0, 0], width: 1, opacity: 1 };

it('sends the drawing commands with the native argument names', async () => {
  await createDrawing(3, 7, 2, [[[.1, .2], [.3, .4]], [[.5, .5]]], { color: [1, 0, 0], width: 1, opacity: 1 }, 2);
  await deleteDrawing(3, 8, 'd1', 2);
  await moveDrawing(3, 9, 'd1', .05, -.02, 2);
  await restyleDrawing(3, 10, 'd1', { color: [0, 0, 1], width: 2, opacity: .5 }, 2);
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ['create_drawing', { id: 3, revision: 7, page: 2, strokes: [[[.1, .2], [.3, .4]], [[.5, .5]]], style: { color: [1, 0, 0], width: 1, opacity: 1 }, currentPage: 2 }],
    ['delete_drawing', { id: 3, revision: 8, drawingId: 'd1', currentPage: 2 }],
    ['move_drawing', { id: 3, revision: 9, drawingId: 'd1', dx: .05, dy: -.02, currentPage: 2 }],
    ['restyle_drawing', { id: 3, revision: 10, drawingId: 'd1', style: { color: [0, 0, 1], width: 2, opacity: .5 }, currentPage: 2 }],
  ]);
});

it('sends only the three style fields, which the native side requires exactly', async () => {
  await restyleDrawing(3, 1, drawing.id, drawing, 0);
  await createDrawing(3, 1, 0, [[[.5, .5]]], drawing, 0);
  for (const [, args] of vi.mocked(invoke).mock.calls) expect(Object.keys((args as { style: object }).style)).toEqual(['color', 'width', 'opacity']);
});
