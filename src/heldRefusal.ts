/**
 * The message under typed text that was refused. The native advice to save a copy cannot be followed while that text
 * is still open, because Save asks for it to be finished or discarded first, so this names that step before the save.
 */
export function heldRefusal(what: string, reason: string): string {
  const changed = /^(.*?recovery was not updated\.) (.*)$/.exec(reason);
  if (!changed) return `${what} ${reason}`;
  const reopen = changed[2].includes('open the file again') ? ', close this tab and open the file again' : '';
  return `${what} ${changed[1]} A saved copy will not include this text: copy it if you need it, choose Discard, then save a copy of any unsaved edits${reopen}.`;
}
