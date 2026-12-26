import { useCallback, useEffect, useRef, useState } from 'react';
import type { OpenResult } from './bridge';
import { cancelWaitingFiles, checkWaitingFile, onFilesFromWindows, openWaitingFile, stopTakingFiles, takeFilesAgain, waitingFiles, type WaitingFile } from './waitingFilesBridge';

const LOOK_AGAIN = 250;
/** A file whose server is slow lets the next one go first after this time. */
const SLOW_CHECK = 2000;
/** In a search or page number field, a pause this long means that the typing is over. */
const TYPING_PAUSE = 2000;
const QUIET_FIELDS = ['Search recent files', 'Search tools', 'Find in document', 'Page number'];

export type Failure = { name: string; reason: string };

/** One message for all files, with the files that failed for the same reason together. */
export function failureText(failures: Failure[], unnamed = 0): string {
  const groups = new Map<string, string[]>();
  for (const { name, reason } of failures) groups.set(reason, [...groups.get(reason) ?? [], name]);
  const count = failures.length + unnamed;
  if (!count) return '';
  const reasons = [...groups].map(([reason, names]) => `${names.join(', ')}: ${reason}`);
  if (unnamed) reasons.push(`and ${unnamed} more.`);
  return `${count === 1 ? 'A file' : `${count} files`} from Windows could not be opened. ${reasons.join(' ')}`;
}

let lastKey = 0;
const noteKey = () => { lastKey = Date.now(); };

/** Whether opening a tab now would take away something being typed. */
export function typing(now = Date.now()): boolean {
  const page = globalThis.document;
  if (page?.querySelector?.('[data-draft="true"]')) return true;
  const field = page?.activeElement;
  if (!field?.matches?.('input:not([type="checkbox"]):not([type="radio"]):not([type="color"]):not([type="range"]), textarea, [contenteditable="true"]')) return false;
  if (now - lastKey < TYPING_PAUSE) return true;
  return !QUIET_FIELDS.includes(field.getAttribute('aria-label') ?? '') && ((field as HTMLInputElement).value ?? field.textContent ?? '') !== '';
}

type Check = { since: number; done: null | { state: 'ready' } | { state: 'open'; document: number } };
type Options = {
  enabled: boolean;
  /** The engine can open files. Until then they are listed and wait. */
  ready: boolean;
  /** Read at the moment it is asked. While it is true nothing is touched: the files wait. */
  blocked: () => boolean;
  /** Shows the tab; false when it is no longer there. */
  show: (document: number) => boolean;
  accept: (result: OpenResult) => void;
  setBusy: (busy: boolean) => void;
};

/** Opens the PDFs that Windows asked for, one at a time and only when nothing else is going on. Never closes or answers anything. */
export function useWaitingFiles(options: Options) {
  const [files, setFiles] = useState<WaitingFile[]>([]);
  const now = useRef(options);
  now.current = options;
  const list = useRef(files);
  /** Nothing the user does holds them up: the app reads them, or waits for a server. */
  const [reading, setReading] = useState(true);
  const checks = useRef(new Map<number, Check>());
  const opening = useRef(false);
  /** Kept until the user dismisses the message: files of one selection arrive one after another. */
  const failures = useRef<Failure[]>([]);
  const unnamed = useRef(0);
  const unread = useRef('');
  const [failure, setFailure] = useState('');
  const change = useCallback((next: WaitingFile[]) => { list.current = next; setFiles(next); }, []);
  const settle = useCallback(() => setFailure([unread.current, failureText(failures.current, unnamed.current)].filter(Boolean).join(' ')), []);
  const dismiss = useCallback(() => { failures.current = []; unnamed.current = 0; unread.current = ''; setFailure(''); }, []);
  const drop = useCallback((id: number, reason?: unknown) => {
    const file = list.current.find(item => item.id === id);
    checks.current.delete(id);
    if (file && reason !== undefined) failures.current.push({ name: file.name, reason: String(reason) });
    change(list.current.filter(item => item.id !== id));
    settle();
  }, [change, settle]);
  const refresh = useCallback(async () => {
    try {
      const waiting = await waitingFiles();
      if (!Array.isArray(waiting?.files)) return;
      for (const name of waiting.refused) failures.current.push({ name, reason: 'Only PDF files with a full path can be opened from Windows.' });
      for (const name of waiting.tooMany) failures.current.push({ name, reason: 'Up to 32 PDFs can wait at once.' });
      unnamed.current += waiting.unnamed;
      change(waiting.files);
      if (waiting.refused.length || waiting.tooMany.length || waiting.unnamed) settle();
    } catch (reason) {
      // Outside the desktop app nothing waits.
      if ((globalThis as { isTauri?: boolean }).isTauri) { unread.current = `PDFs from Windows could not be opened. ${String(reason)}`; settle(); }
    }
  }, [change, settle]);
  const step = useCallback(() => {
    if (opening.current) return;
    const blocked = now.current.ready && now.current.blocked();
    setReading(!blocked);
    if (blocked || !now.current.ready) return;
    for (const { id, name } of list.current) {
      const check = checks.current.get(id);
      if (!check) {
        const started: Check = { since: Date.now(), done: null };
        checks.current.set(id, started);
        checkWaitingFile(id).then(result => { if (checks.current.get(id) !== started) return; if (result.state === 'gone') drop(id); else started.done = result; }, reason => { if (checks.current.get(id) === started) drop(id, reason); });
        return;
      }
      if (!check.done) { if (Date.now() - check.since < SLOW_CHECK) return; continue; }
      if (check.done.state === 'open') {
        // A tab closed since then: look again.
        if (!now.current.show(check.done.document)) { checks.current.delete(id); return; }
        void cancelWaitingFiles([id]).catch(() => {});
        drop(id);
        return;
      }
      opening.current = true;
      now.current.setBusy(true);
      // It no longer waits, so the notice leaves it out.
      checks.current.delete(id);
      change(list.current.filter(item => item.id !== id));
      openWaitingFile(id).then(result => {
        if (!result) return;
        if ('status' in result) now.current.accept(result);
        else if (!now.current.show(result.document)) failures.current.push({ name, reason: 'Its tab is closed. Open it again.' });
      }, reason => { failures.current.push({ name, reason: String(reason) }); })
        .finally(() => { opening.current = false; now.current.setBusy(false); settle(); });
      return;
    }
  }, [change, drop, settle]);
  const cancel = useCallback(() => {
    const ids = list.current.map(file => file.id);
    checks.current.clear();
    change([]);
    settle();
    void cancelWaitingFiles(ids).catch(() => {});
  }, [change, settle]);
  const { enabled } = options;
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let stop: (() => void) | null = null;
    // Listens first, so that no file falls between.
    void (async () => onFilesFromWindows(() => void refresh()))().then(unlisten => { if (disposed) unlisten(); else stop = unlisten; }, () => {}).then(refresh);
    return () => { disposed = true; stop?.(); };
  }, [enabled, refresh]);
  useEffect(() => {
    globalThis.document?.addEventListener?.('keydown', noteKey, true);
    return () => globalThis.document?.removeEventListener?.('keydown', noteKey, true);
  }, []);
  const some = enabled && files.length > 0;
  useEffect(() => {
    if (!some) return;
    step();
    const timer = setInterval(step, LOOK_AGAIN);
    return () => clearInterval(timer);
  }, [some, step]);
  /** True when the window may close: no more files are taken, and the user knows of all that wait. */
  const stop = useCallback(async () => {
    let stopped: unknown = true;
    try { stopped = await stopTakingFiles(list.current.map(file => file.id)); } catch { /* Nothing waits outside the desktop app. */ }
    if (stopped === false) await refresh();
    return stopped !== false;
  }, [refresh]);
  const resume = useCallback(() => { void (async () => takeFilesAgain())().catch(() => {}); }, []);
  return { stop, resume, files, reading, failure, dismiss, waiting: useCallback(() => list.current.length > 0, []), cancel, refresh };
}
