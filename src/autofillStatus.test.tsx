import { expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { autofillOffFailed } from './autofillStatus';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

it('reports only a failure the desktop side states', async () => {
  vi.mocked(invoke).mockResolvedValueOnce(true).mockResolvedValueOnce(false).mockRejectedValueOnce(new Error('no desktop'));
  await expect(autofillOffFailed()).resolves.toBe(true);
  await expect(autofillOffFailed()).resolves.toBe(false);
  await expect(autofillOffFailed()).resolves.toBe(false);
  expect(invoke).toHaveBeenCalledWith('autofill_off_failed');
});
