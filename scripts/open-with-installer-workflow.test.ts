import { describe, expect, it } from 'vitest';
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { SPAWN_HANG_MS, TEST_HANG_MS } from './test-limits';

const read = (path: string) => readFileSync(path, 'utf8').replace(/\r\n?/g, '\n');
const workflow = read('.github/workflows/open-with-installer-check.yml');
const script = read('scripts/verify-open-with-installer.ps1');

describe('the installer check on a GitHub machine (SM7 O-30)', () => {
  it('has a read-only token, no secret, pinned actions and no way to skip a step', () => {
    expect(workflow).toContain('\npermissions:\n  contents: read\n\n');
    expect(workflow.match(/permissions:/g)).toHaveLength(1);
    expect(workflow).not.toMatch(/secrets|GITHUB_TOKEN|github\.token|id-token|environment:|upload-artifact|continue-on-error|\n\s+if:|pull_request_target|self-hosted/);
    expect(workflow).toContain('persist-credentials: false');
    for (const [, reference] of workflow.matchAll(/uses: (\S+)/g)) expect(reference).toMatch(/^[\w-]+\/[\w-]+@[a-f0-9]{40}$/);
    expect(workflow).toContain('    runs-on: windows-2022\n');
    expect(workflow).toContain('build-installer.ps1 -UnsignedLocal ');
  });

  it('runs by hand and when a file it depends on changes', () => {
    expect(workflow).toContain('\non:\n  workflow_dispatch:\n  push:\n    branches: [master]\n    paths:\n');
    const lists = [...workflow.matchAll(/    paths:\n((?:      - .*\n)+)/g)].map(match => match[1].trim().split('\n').map(line => line.trim().slice(2)));
    expect(lists).toHaveLength(2);
    expect(lists[0]).toEqual(lists[1]);
    for (const path of lists[0]) expect(existsSync(path.replace('/**', '')), path).toBe(true);
    expect(lists[0]).toContain('src-tauri/installer/**');
  });

  it('takes the default app of the machine as it is, and fails when any case failed', () => {
    expect(script.match(/\$default = \S+/g)?.filter(line => !/\[OpenWithCheck\.Native\]::DefaultCommand\(\)|\$now$/.test(line))).toEqual([]);
    expect(script.match(/^Invoke-Case /gm)).toHaveLength(5);
    expect(script.trimEnd()).toMatch(/if \(\$script:failed\.Count\) \{ throw [^\n]*\}\nWrite-Output 'OPEN_WITH all checks passed'$/);
    // UserChoice is read, never written.
    for (const line of script.split('\n').filter(line => line.includes('UserChoice') && !line.startsWith('#'))) expect(line).toMatch(/Get-KeyLines|::warning::|Get-Snapshot/);
  });

  it('refuses to run on any other machine, before anything else', { timeout: TEST_HANG_MS }, () => {
    const code = script.split('\n').filter(line => line.trim() && !line.startsWith('#'));
    expect(code.slice(4, 8).join('\n')).toMatch(/^\$ErrorActionPreference = 'Stop'\nSet-StrictMode -Version Latest\nif \(\$env:GITHUB_ACTIONS -cne 'true' -or \$env:RUNNER_ENVIRONMENT -cne 'github-hosted'.*\{\n    throw /);
    const env = { ...process.env, GITHUB_ACTIONS: '', RUNNER_ENVIRONMENT: '' };
    const result = spawnSync('pwsh.exe', ['-NoProfile', '-NonInteractive', '-File', resolve('scripts/verify-open-with-installer.ps1'), '-ProofRoot', 'missing', '-SourceRevision', 'none'], { encoding: 'utf8', timeout: SPAWN_HANG_MS, env });
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain('GitHub-hosted');
    expect(result.stdout).not.toContain('OPEN_WITH');
  });
});
