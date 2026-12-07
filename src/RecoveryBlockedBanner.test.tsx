import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { beforeEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import RecoveryBlockedBanner from './RecoveryBlockedBanner';
import { setAsideRecovery, showQuarantineFolder } from './bridge';
import { RECOVERY_STORAGE_BLOCKED_NOTICE, RECOVERY_STORAGE_LIMIT_MESSAGE, SET_ASIDE_CONFIRMATION, showsQuarantineFolder } from './recoveryNotices';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(), isTauri: () => true }));
beforeEach(() => vi.clearAllMocks());

const buttons = (ui: ReactTestRenderer) => ui.root.findAllByType('button');
const button = (ui: ReactTestRenderer, label: string) => buttons(ui).find(item => item.children.join('') === label)!;

it('sets aside only after the user confirms, and never without asking', () => {
  const setAside = vi.fn(); const showFolder = vi.fn(); let ui!: ReactTestRenderer;
  act(() => { ui = create(<RecoveryBlockedBanner className="banner" notice="Blocked." busy={false} setAside={setAside} showFolder={showFolder} />); });
  expect(ui.root.findByProps({ role: 'status' }).findAllByType('span')[0].children).toEqual(['Blocked.']);
  act(() => button(ui, 'Set aside…').props.onClick());
  expect(setAside).not.toHaveBeenCalled();
  expect(ui.root.findByType('h2').children).toEqual([SET_ASIDE_CONFIRMATION.title]);
  act(() => button(ui, 'Cancel').props.onClick());
  expect(setAside).not.toHaveBeenCalled();
  expect(ui.root.findAllByType('h2')).toHaveLength(0);
  act(() => button(ui, 'Set aside…').props.onClick());
  act(() => button(ui, SET_ASIDE_CONFIRMATION.confirmLabel).props.onClick());
  expect(setAside).toHaveBeenCalledOnce();
  act(() => button(ui, 'Show quarantine folder').props.onClick());
  expect(showFolder).toHaveBeenCalledOnce();
});

it('disables both actions while the app is busy', () => {
  let ui!: ReactTestRenderer;
  act(() => { ui = create(<RecoveryBlockedBanner className="banner" notice="Blocked." busy setAside={vi.fn()} showFolder={vi.fn()} />); });
  expect(buttons(ui).every(item => item.props.disabled)).toBe(true);
});

it('sends only the document id to set aside, and nothing to show the folder', async () => {
  vi.mocked(invoke).mockResolvedValue(null);
  await setAsideRecovery(7);
  await showQuarantineFolder();
  expect(vi.mocked(invoke).mock.calls).toEqual([['set_aside_recovery', { id: 7 }], ['show_quarantine_folder']]);
});

it('offers the quarantine folder for the storage notice and the generic limit message only, and never mentions support', () => {
  expect(showsQuarantineFolder(`Could not save. ${RECOVERY_STORAGE_BLOCKED_NOTICE}`)).toBe(true);
  expect(RECOVERY_STORAGE_BLOCKED_NOTICE).toContain('Until enough of that data is removed, edits');
  expect(showsQuarantineFolder(`Could not save. ${RECOVERY_STORAGE_LIMIT_MESSAGE}`)).toBe(true);
  expect(RECOVERY_STORAGE_LIMIT_MESSAGE).toBe('Recovery storage limit was reached.');
  expect(showsQuarantineFolder('Recovery storage is busy in another process.')).toBe(false);
  expect(showsQuarantineFolder('Recovery quarantine is full.')).toBe(false);
  for (const text of [RECOVERY_STORAGE_BLOCKED_NOTICE, SET_ASIDE_CONFIRMATION.message]) expect(text.toLowerCase()).not.toContain('contact support');
});
