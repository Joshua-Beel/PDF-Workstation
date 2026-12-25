// One folder per vitest run, under target/, for everything the tests write there. It is removed when every
// test passed and kept, with its path printed, when anything failed. Only the folder this run created is
// ever removed; target/ itself and other runs' folders are left alone.
import { lstatSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { basename } from 'node:path';
import type { TestProject } from 'vitest/node';

const VARIABLE = 'PDF_WORKSTATION_TEST_ROOT';

/** Where a test makes its own folders: relative to the repository, always under target/. */
export const testRunRoot = () => process.env[VARIABLE] ?? 'target';

export function createRunRoot(parent = 'target') {
  mkdirSync(parent, { recursive: true });
  return mkdtempSync(`${parent}/vitest-`);
}

/** Removes `root` if the run passed. Returns whether it is gone. */
export function finishRunRoot(root: string, passed: boolean) {
  const keep = (why: string) => { console.warn(`Test files kept in ${root}: ${why}`); return false; };
  if (!passed) return keep('not every test passed');
  if (!basename(root).startsWith('vitest-') || !lstatSync(root).isDirectory()) return keep('it is not a run folder');
  try {
    // A junction or link inside is removed itself; what it points at is not followed.
    rmSync(root, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  } catch (error) {
    return keep(String(error));
  }
  return true;
}

export default function setup(project: TestProject) {
  const root = createRunRoot();
  process.env[VARIABLE] = root;
  return () => {
    const modules = project.vitest.state.getTestModules();
    const passed = modules.length > 0 && project.vitest.state.getUnhandledErrors().length === 0
      && modules.every(module => module.state() === 'passed' || module.state() === 'skipped');
    finishRunRoot(root, passed);
  };
}
