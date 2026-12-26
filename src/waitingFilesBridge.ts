import { invoke } from '@tauri-apps/api/core';
import type { OpenResult } from './bridge';

export type WaitingFile = { id: number; name: string };
/** `refused`, `tooMany` and `unnamed` are handed out once. */
export type WaitingFiles = { files: WaitingFile[]; refused: string[]; tooMany: string[]; unnamed: number };
export type CheckedFile = { state: 'gone' } | { state: 'ready' } | { state: 'open'; document: number };
export const waitingFiles = () => invoke<WaitingFiles>('waiting_files');
export const checkWaitingFile = (id: number) => invoke<CheckedFile>('check_waiting_file', { id });
export const openWaitingFile = (id: number) => invoke<OpenResult | null>('open_waiting_file', { id });
export const cancelWaitingFiles = (ids: number[]) => invoke<void>('cancel_waiting_files', { ids });
