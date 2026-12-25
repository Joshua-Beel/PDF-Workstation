import type { DocumentInfo } from './model';

/** Why a tab has no crash recovery, and at which revision that was found. */
export type Unprotected = { notice: string; revision: number; until: 'journaled' | 'closed'; edits: boolean };
export type UnprotectedDocs = Record<number, Unprotected>;

export function withoutUnprotected(current: UnprotectedDocs, ids: Iterable<number>): UnprotectedDocs {
  const drop = new Set(ids);
  if (!Object.keys(current).some(key => drop.has(Number(key)))) return current;
  return Object.fromEntries(Object.entries(current).filter(([key]) => !drop.has(Number(key))));
}

/** A new revision is accepted only once it is kept for recovery, so it ends the state; so does saving the edits it was about. */
export function afterUpdate(current: UnprotectedDocs, info: Pick<DocumentInfo, 'id' | 'revision' | 'dirty'>): UnprotectedDocs {
  const entry = current[info.id];
  if (!entry || entry.until === 'closed' || info.revision === entry.revision && !(entry.edits && !info.dirty)) return current;
  return withoutUnprotected(current, [info.id]);
}
