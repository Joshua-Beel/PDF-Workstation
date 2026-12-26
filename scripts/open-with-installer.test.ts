import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';

const KEY = 'Software\\Classes\\local.pdfworkstation.desktop.pdf';
const LIST = 'Software\\Classes\\.pdf\\OpenWithProgids';
const COMMAND = `'"$INSTDIR\\pdf-workstation.exe" "%1"'`;
const config = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
const code = readFileSync('src-tauri/installer/open-with.nsh', 'utf8').split(/\r?\n/).map(line => line.trim()).filter(line => line && !line.startsWith(';'));
const macro = (name: string) => { const start = code.indexOf(`!macro ${name}`); expect(start).toBeGreaterThanOrEqual(0); return code.slice(start + 1, code.indexOf('!macroend', start)); };

describe('the "Open with" entry of the installer', () => {
  it('is per user and leaves the default to the user: no file association of the bundler', () => {
    expect(config.bundle.windows.nsis).toEqual({ installMode: 'currentUser', installerHooks: 'installer/open-with.nsh' });
    expect(JSON.stringify(config)).not.toContain('fileAssociations');
    expect(config.identifier).toBe('local.pdfworkstation.desktop');
    expect(readFileSync('src-tauri/Cargo.toml', 'utf8')).toMatch(/^name = "pdf-workstation"$/m);
    expect(config.mainBinaryName).toBeUndefined();
  });

  it('writes exactly these entries on install and update', () => {
    expect(macro('NSIS_HOOK_POSTINSTALL')).toEqual([
      `WriteRegStr HKCU "${KEY}" "" "PDF document"`,
      `WriteRegStr HKCU "${KEY}\\DefaultIcon" "" '"$INSTDIR\\pdf-workstation.exe",0'`,
      `WriteRegStr HKCU "${KEY}\\shell\\open\\command" "" ${COMMAND}`,
      `WriteRegStr HKCU "${LIST}" "local.pdfworkstation.desktop.pdf" ""`,
      '!insertmacro OPEN_WITH_TELL_WINDOWS',
    ]);
  });

  it('removes only its own entries, after an uninstall that is not an update, and only for this folder', () => {
    expect(macro('NSIS_HOOK_POSTUNINSTALL')).toEqual([
      '${If} $UpdateMode <> 1',
      `ReadRegStr $R0 HKCU "${KEY}\\shell\\open\\command" ""`,
      `\${If} $R0 == ${COMMAND}`,
      `DeleteRegKey HKCU "${KEY}"`,
      `DeleteRegValue HKCU "${LIST}" "local.pdfworkstation.desktop.pdf"`,
      '!insertmacro OPEN_WITH_TELL_WINDOWS',
      '${EndIf}',
      '${EndIf}',
    ]);
  });

  it('touches nothing else', () => {
    expect(code.filter(line => line.startsWith('!macro ')).map(line => line.slice(7))).toEqual(['OPEN_WITH_TELL_WINDOWS', 'NSIS_HOOK_POSTINSTALL', 'NSIS_HOOK_POSTUNINSTALL']);
    expect(macro('OPEN_WITH_TELL_WINDOWS')).toEqual([`System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'`]);
    const all = code.join('\n');
    for (const forbidden of [/UserChoice/i, /AllowSilentDefaultTakeOver/i, /HKLM|HKCR|SHCTX|SHELL_CONTEXT/, /"Software\\Classes\\\.pdf"/, /\bExec/]) expect(all).not.toMatch(forbidden);
    // Key names hold no variable.
    for (const line of code.filter(line => /Reg(Str|Key|Value) /.test(line))) expect(line.match(/HKCU "([^"]+)"/)![1]).not.toContain('$');
  });
});
