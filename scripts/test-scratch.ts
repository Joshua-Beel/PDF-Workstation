import { mkdirSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

export function scratchParent(env: Record<string, string | undefined>, temporary: string, checkout: string): string {
  const onC = (path: string) => /^c:/i.test(path);
  return env.CI || !onC(temporary) || onC(checkout) ? temporary : join(checkout, 'node_modules', '.cache');
}

export function scratchFolder(prefix: string): string {
  const parent = scratchParent(process.env, tmpdir(), process.cwd());
  mkdirSync(parent, { recursive: true });
  return mkdtempSync(join(parent, prefix));
}
