import { spawnSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const read = (path: string) => readFileSync(path, 'utf8').replace(/\r\n/g, '\n');

describe('dependency audit', () => {
  const audit = read('.github/workflows/dependency-audit.yml');

  it('checks the locked Rust packages with a pinned tool, every week too, and fails visibly', () => {
    expect(audit).toMatch(/run: cargo install cargo-audit --version \d+\.\d+\.\d+ --locked\n/);
    expect(audit).toContain('run: cargo audit --file src-tauri/Cargo.lock\n');
    expect(audit).toContain('permissions:\n  contents: read\n');
    expect(audit).toMatch(/\n {2}schedule:\n {4}- cron: '\d+ \d+ \* \* \d'\n/);
    expect(audit).not.toMatch(/continue-on-error|\n\s+if:|secrets\.|\|\|/);
  });

  it('blocks releases before anything is built, and nothing else', () => {
    const release = read('.github/workflows/release.yml');
    expect(release).toContain('\n  audit:\n    permissions:\n      contents: read\n    uses: ./.github/workflows/dependency-audit.yml\n');
    expect(release.slice(release.indexOf('\n  installer:\n'), release.indexOf('    steps:\n'))).toContain('\n    needs: audit\n');
    expect(release).toContain('\n  publish:\n    needs: [audit, installer]\n');
    const others = readdirSync('.github/workflows').filter(name => !['dependency-audit.yml', 'release.yml'].includes(name));
    for (const name of others) expect(read(`.github/workflows/${name}`), name).not.toMatch(/dependency-audit|cargo audit/);
  });

  it('never releases on a check from an earlier attempt or from more than a day ago', () => {
    expect(audit).toContain('ATTEMPT: ${{ github.run_attempt }}\n');
    expect(audit.indexOf('id: passed\n')).toBeGreaterThan(audit.indexOf('run: cargo audit '));
    const release = read('.github/workflows/release.yml');
    const steps = [...release.matchAll(/\n {4}steps:\n {6}- name: Require a current security notice check\n([\s\S]*?)\n {6}- /g)].map(match => match[1]);
    expect(steps).toHaveLength(2);
    expect(steps[1]).toBe(steps[0]);
    expect(steps[0]).toContain('AUDIT_ATTEMPT: ${{ needs.audit.outputs.attempt }}\n');
    expect(steps[0]).toContain('AUDIT_FINISHED: ${{ needs.audit.outputs.finished }}\n');
    expect(steps[0]).toContain('THIS_ATTEMPT: ${{ github.run_attempt }}\n');
    const script = steps[0].split('run: |\n')[1];
    const now = Math.floor(Date.now() / 1000);
    const passes = (attempt: string, finished: string, current: string) => spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-Command', script], {
      encoding: 'utf8', env: { ...process.env, AUDIT_ATTEMPT: attempt, AUDIT_FINISHED: finished, THIS_ATTEMPT: current },
    }).status === 0;
    expect(passes('1', `${now - 60}`, '1')).toBe(true);
    expect(passes('2', `${now - 80_000}`, '2')).toBe(true);
    for (const [attempt, finished, current] of [['1', `${now - 60}`, '2'], ['1', `${now - 90_000}`, '1'], ['', '', '1'], ['', `${now - 60}`, ''], ['1', 'soon', '1']]) {
      expect(passes(attempt, finished, current), `${attempt} ${finished} ${current}`).toBe(false);
    }
  }, 60_000);

  it('gives a reason and a review date that has not passed for every notice it leaves out', () => {
    const today = new Date().toISOString().slice(0, 10);
    const overdue = (lines: string[]) => lines.filter(line => (line.match(/; review by (\d{4}-\d{2}-\d{2})$/)?.[1] ?? '') < today);
    const sample = (date: string) => `  "RUSTSEC-2026-0000", # not reachable in the app; review by ${date}`;
    expect(overdue([sample('2999-01-01'), sample(today), sample('2020-01-01')])).toEqual([sample('2020-01-01')]);
    const settings = read('.cargo/audit.toml').split('\n').filter(line => line.trim() && !line.startsWith('#'));
    expect(settings.slice(0, 2)).toEqual(['[advisories]', 'ignore = [']);
    expect(settings.at(-1)).toBe(']');
    for (const line of settings.slice(2, -1)) expect(line).toMatch(/^\s*"RUSTSEC-\d{4}-\d{4}", # .{10,}; review by \d{4}-\d{2}-\d{2}$/);
    expect(overdue(settings.slice(2, -1)), 'Exceptions past their review date').toEqual([]);
  });
});
