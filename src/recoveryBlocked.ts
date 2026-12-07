import type { RecoveryBlocked } from './bridge';

export type RecoveryBlockedDocs = Record<number, RecoveryBlocked>;

export function withoutBlocked(current: RecoveryBlockedDocs, ids: Iterable<number>): RecoveryBlockedDocs {
  const drop = new Set(ids);
  if (!Object.keys(current).some(key => drop.has(Number(key)))) return current;
  return Object.fromEntries(Object.entries(current).filter(([key]) => !drop.has(Number(key))));
}
