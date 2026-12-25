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
    expect(release).toContain('\n  publish:\n    needs: installer\n');
    const others = readdirSync('.github/workflows').filter(name => !['dependency-audit.yml', 'release.yml'].includes(name));
    for (const name of others) expect(read(`.github/workflows/${name}`), name).not.toMatch(/dependency-audit|cargo audit/);
  });

  it('gives a reason and a review date for every notice it leaves out', () => {
    const list = read('.cargo/audit.toml').split('\nignore = [\n')[1].split(']')[0].split('\n').filter(line => line.trim());
    for (const line of list) expect(line).toMatch(/^\s*"RUSTSEC-\d{4}-\d{4}", # .{10,}; review by \d{4}-\d{2}-\d{2}$/);
  });
});
