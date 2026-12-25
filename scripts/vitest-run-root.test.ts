import { existsSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { describe, expect, it, vi } from 'vitest';
import { createRunRoot, finishRunRoot, testRunRoot } from './vitest-run-root';

describe('the per-run test folder', () => {
  it('is what this run writes into, directly under target/', () => {
    expect(testRunRoot()).toMatch(/^target\/vitest-[A-Za-z0-9]{6}$/);
    expect(existsSync(testRunRoot())).toBe(true);
  });

  it('removes only the folder it was given, and never what a junction inside points at', () => {
    const parent = join(testRunRoot(), 'parent').replaceAll('\\', '/');
    const [mine, other] = [createRunRoot(parent), createRunRoot(parent)];
    const outside = join(parent, 'outside');
    mkdirSync(outside);
    writeFileSync(join(outside, 'kept.txt'), 'kept');
    writeFileSync(join(other, 'kept.txt'), 'kept');
    symlinkSync(resolve(outside), join(mine, 'junction'), 'junction');
    expect(finishRunRoot(mine, true)).toBe(true);
    expect(existsSync(mine)).toBe(false);
    expect(existsSync(join(outside, 'kept.txt'))).toBe(true);
    expect(existsSync(join(other, 'kept.txt'))).toBe(true);
  });

  it('keeps the evidence of a failed run, and refuses a folder that is not a run folder', () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const parent = join(testRunRoot(), 'failed').replaceAll('\\', '/');
    const failed = createRunRoot(parent);
    expect(finishRunRoot(failed, false)).toBe(false);
    expect(existsSync(failed)).toBe(true);
    expect(finishRunRoot(parent, true)).toBe(false);
    expect(existsSync(parent)).toBe(true);
    expect(warn).toHaveBeenCalledTimes(2);
    warn.mockRestore();
    rmSync(parent, { recursive: true, force: true });
  });
});
