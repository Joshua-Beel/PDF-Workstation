import { expect, test } from 'vitest';
import type { RecoveryBlocked } from './bridge';
import { withoutBlocked } from './recoveryBlocked';

const damaged: RecoveryBlocked = { kind: 'damaged', notice: 'Damaged.' };
const newer: RecoveryBlocked = { kind: 'newer', notice: 'Newer.' };

test('set aside clears every tab the worker unblocked and keeps an unrelated tab', () => {
  const current = { 3: damaged, 5: damaged, 9: newer };
  expect(withoutBlocked(current, [3, 5])).toEqual({ 9: newer });
  expect(current).toEqual({ 3: damaged, 5: damaged, 9: newer });
});

test('a closed tab drops only its own entry', () => {
  expect(withoutBlocked({ 3: damaged, 9: newer }, [9])).toEqual({ 3: damaged });
});

test('ids that are not blocked return the same object, so React skips the update', () => {
  const current = { 3: damaged };
  expect(withoutBlocked(current, [7])).toBe(current);
  expect(withoutBlocked(current, [])).toBe(current);
  const empty = {};
  expect(withoutBlocked(empty, [3])).toBe(empty);
});
