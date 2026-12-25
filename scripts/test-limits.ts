import { vi } from 'vitest';

// Hang guards only: nothing is proved by these two. A busy PC can hold one PowerShell start for a minute.
// A limit that a test does prove (a kill deadline, an output cap) stays beside that test.
export const SPAWN_HANG_MS = 180_000;
export const TEST_HANG_MS = 600_000;

vi.setConfig({ testTimeout: TEST_HANG_MS, hookTimeout: TEST_HANG_MS });
