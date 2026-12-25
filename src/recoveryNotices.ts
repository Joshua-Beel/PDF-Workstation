export const RECOVERY_STORAGE_BLOCKED_NOTICE = 'Crash recovery is paused because the recovery folder holds data this version can\'t use, and data set aside in the quarantine folder still counts toward its storage limit. Until enough of that data is removed, edits that need crash recovery are refused. Choose Show quarantine folder to review the recovery folder and remove what you no longer need.';

export const SET_ASIDE_CONFIRMATION = {
  title: 'Set aside crash-recovery data?',
  message: 'The data for this PDF moves to the quarantine folder inside the recovery folder. It is not deleted, and it keeps counting toward the recovery storage limit until you remove it yourself. PDF Workstation will no longer offer those edits for this PDF. Editing here starts again from the PDF as it is now.',
  confirmLabel: 'Set aside',
};

export const RECOVERY_STORAGE_LIMIT_MESSAGE = 'Recovery storage limit was reached.';

export const showsQuarantineFolder = (message: string) => message.includes(RECOVERY_STORAGE_BLOCKED_NOTICE) || message.includes(RECOVERY_STORAGE_LIMIT_MESSAGE);

/** Bookmark and page-label edits never have crash recovery, so a recovery point refused for them is no failure to report. Their tab has the mark already. */
export const neverInRecovery = (reason: unknown) => String(reason).includes('edits are not included in recovery points');

export const withoutCrashRecovery = (names: string[]) => `Edits still open without crash recovery: ${names.join(', ')}. Save a copy to keep them, or choose Discard and close again.`;

export const NO_CRASH_RECOVERY = 'No crash recovery';

/** For a tab whose page edits are covered. */
export const PARTLY_NO_CRASH_RECOVERY = 'No crash recovery for bookmark and page-label edits';

export const OWNER_UNLOCKED_NOTICE = 'Recovery points and OCR are off for this unlocked document so its pages are not written to temporary storage: save a copy to keep edits, and OCR that copy.';

export const DISCARD_UNCONFIRMED_NOTICE = 'The discard could not be confirmed, so nothing was closed. Your edits are still open here. Save a copy to keep them, or choose Discard and close again.';
