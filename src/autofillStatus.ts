import { invoke } from '@tauri-apps/api/core';

/** Outside the desktop app there is nothing to report. */
export const autofillOffFailed = async () => {
  try { return await invoke<boolean>('autofill_off_failed') === true; }
  catch { return false; }
};
