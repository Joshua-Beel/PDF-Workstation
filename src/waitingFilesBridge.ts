import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { OpenResult } from './bridge';

export type WaitingFile = { id: number; name: string };
/** `refused`, `tooMany` and `unnamed` are handed out once. */
export type WaitingFiles = { files: WaitingFile[]; refused: string[]; tooMany: string[]; unnamed: number };
export type CheckedFile = { state: 'gone' } | { state: 'ready' } | { state: 'open'; document: number };
export const waitingFiles = () => invoke<WaitingFiles>('waiting_files');
export const checkWaitingFile = (id: number) => invoke<CheckedFile>('check_waiting_file', { id });
export const openWaitingFile = (id: number) => invoke<OpenResult | { state: 'open'; document: number } | null>('open_waiting_file', { id });
/** Before the window closes: false when a file came that is not in `known`. */
export const stopTakingFiles = (known: number[]) => invoke<boolean>('stop_taking_files', { known });
export const takeFilesAgain = () => invoke<void>('take_files_again');
export const onFilesFromWindows = (look: () => void) => listen('files-from-windows', look);
export const cancelWaitingFiles = (ids: number[]) => invoke<void>('cancel_waiting_files', { ids });
