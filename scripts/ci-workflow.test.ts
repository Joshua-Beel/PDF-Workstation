import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const workflow = readFileSync('.github/workflows/ci.yml', 'utf8').replace(/\r\n?/g, '\n');

describe('push and pull request CI workflow', () => {
  it('runs on master pushes and pull requests only, read-only and without secrets', () => {
    expect(workflow).toContain('on:\n  push:\n    branches: [master]\n  pull_request:\n    branches: [master]\n');
    expect(workflow).not.toMatch(/pull_request_target|workflow_run|schedule:|workflow_dispatch/);
    expect(workflow).toContain('\npermissions:\n  contents: read\n');
    expect(workflow.match(/permissions:/g)).toHaveLength(1);
    expect(workflow).not.toMatch(/secrets\.|environment:|id-token|:\s*write\b|GITHUB_TOKEN|github\.token/i);
    expect(workflow).toContain('persist-credentials: false');
    expect(workflow, 'signed-artifact workflow tests read pinned commits from git history').toContain('        with:\n          fetch-depth: 0\n          persist-credentials: false\n');
    expect(workflow).toContain('runs-on: windows-latest');
    expect(workflow).toContain('timeout-minutes: 45');
  });

  it('cancels superseded pull request runs but lets every master push finish', () => {
    expect(workflow).toContain("concurrency:\n  group: ci-${{ github.event.pull_request.number || github.ref }}\n  cancel-in-progress: ${{ github.event_name == 'pull_request' }}\n");
    expect(workflow).not.toContain('cancel-in-progress: true');
  });

  it('never builds installers, signs, uploads or touches releases', () => {
    expect(workflow).not.toMatch(/build-installer|setup-ocr|npm run (?:installer|tauri)|AZURE_|TAURI_SIGNING|artifact-signing|setup-dotnet/i);
    expect(workflow).not.toMatch(/upload-artifact|download-artifact|gh release|release create|tags:|latest\.json|cargo install/i);
  });

  it('runs the signing-free gate in order', () => {
    const ordered = [
      'actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1',
      'actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1',
      'dtolnay/rust-toolchain@89b12181fb390509a0842a86cc55eeb8eb928c1d',
      'actions/cache/restore@',
      'run: npm ci',
      'run: npm run fixtures',
      'run: ./scripts/setup-pdfium.ps1',
      'Fetch and verify the pinned qpdf for the annotation interchange check',
      'run: npx tsc -b',
      'run: cargo fetch --locked --target x86_64-pc-windows-msvc --manifest-path src-tauri/Cargo.toml',
      'run: node scripts/dependency-notices.mjs --check',
      'run: npm test -- --pool=threads --maxWorkers=1 --no-file-parallelism',
      'run: npm run build',
      'run: cargo test --locked --manifest-path src-tauri/Cargo.toml --bins\n',
      'Run each ignored PDFium probe alone',
      'run: ./scripts/run-ignored-probes.ps1',
      'run: cargo test --locked --manifest-path src-tauri/Cargo.toml --no-run',
      'Keep only compiled dependencies in the Cargo cache',
      'actions/cache/save@',
      'Annotation interchange check with the pinned qpdf (E2)',
      'Recheck tracked source',
    ];
    let position = -1;
    for (const marker of ordered) {
      const next = workflow.indexOf(marker, position + 1);
      expect(next, `missing or out-of-order marker: ${marker}`).toBeGreaterThan(position);
      position = next;
      expect(workflow.indexOf(marker, next + marker.length), `duplicate marker: ${marker}`).toBe(-1);
    }
  });

  it('writes a bounded dependency-only Cargo cache, keyed on toolchain and lockfile, only from master pushes', () => {
    const key = "key: ci-cargo-deps-${{ runner.os }}-${{ steps.toolchain.outputs.cachekey }}-${{ hashFiles('src-tauri/Cargo.lock') }}\n";
    expect(workflow.split(key)).toHaveLength(3);
    expect(workflow).toContain('- id: toolchain\n        uses: dtolnay/rust-toolchain@');
    expect(workflow).not.toContain('restore-keys');
    expect(workflow).not.toContain('github.sha');
    const guard = "if: ${{ success() && github.event_name == 'push' && github.ref == 'refs/heads/master' && steps.cargo-cache.outputs.cache-hit != 'true' }}";
    expect(workflow.split(guard)).toHaveLength(2);
    expect(workflow).toContain(`- name: Keep only compiled dependencies in the Cargo cache\n        id: prune\n        ${guard}\n        continue-on-error: true\n`);
    expect(workflow).toContain("- name: Save Cargo dependency cache\n        if: ${{ success() && github.event_name == 'push' && github.ref == 'refs/heads/master' && steps.cargo-cache.outputs.cache-hit != 'true' && steps.prune.outcome == 'success' }}\n        continue-on-error: true\n");
    const prune = workflow.slice(workflow.indexOf('Keep only compiled dependencies'), workflow.indexOf('Save Cargo dependency cache'));
    expect(prune).toContain("'incremental'");
    expect(prune).toContain("-Filter 'pdf?workstation*'");
    expect(prune).toContain("-Directory -Filter 'pdf-workstation*'");
    expect(prune).not.toContain("-Filter 'pdf-workstation-*'");
    expect(prune).toContain('if (Test-Path -LiteralPath $deps -PathType Container)');
    expect(prune).toContain('if (Test-Path -LiteralPath $parent -PathType Container)');
    expect(prune).toContain('::warning::');
    expect(prune).toContain('CARGO_CACHE_TARGET_BYTES=');
    expect(workflow).not.toMatch(/uses: actions\/cache@/);
    expect(workflow).not.toMatch(/CARGO_TARGET_DIR/);
  });
});

describe('pinned qpdf annotation interchange check (E2, SM7 C-2)', () => {
  const step = (name: string) => {
    const start = workflow.indexOf(`      - name: ${name}\n`);
    expect(start, name).toBeGreaterThan(-1);
    const end = workflow.indexOf('\n      - ', start + 1);
    return workflow.slice(start, end === -1 ? undefined : end);
  };

  it('fetches qpdf fresh into the runner temp folder and takes QPDF_EXE only from the printed line', () => {
    const fetch = step('Fetch and verify the pinned qpdf for the annotation interchange check');
    expect(fetch).toContain('id: qpdf\n');
    expect(fetch).toContain("$root = Join-Path $env:RUNNER_TEMP 'qpdf'");
    expect(fetch).toContain('-File ./scripts/setup-qpdf.ps1 -WorkRoot $root)');
    expect(fetch).not.toMatch(/ZipCache|ZipPath|RecordFileHashes|PinsPath/);
    expect(fetch).toContain('if ($LASTEXITCODE -ne 0) { throw');
    expect(fetch).toContain("StartsWith('QPDF_EXE=')");
    expect(fetch).toContain('if ($found.Count -ne 1) { throw');
    expect(fetch).toContain('"exe=$exe" | Out-File -LiteralPath $env:GITHUB_OUTPUT');
    expect(fetch).not.toContain('GITHUB_ENV');
    expect(workflow).not.toContain('GITHUB_ENV');
    expect(workflow.match(/QPDF_EXE: /g), 'only the E2 step receives QPDF_EXE').toHaveLength(1);
  });

  it('runs exactly the ignored E2 test and fails unless that one test passed', () => {
    const e2 = step('Annotation interchange check with the pinned qpdf (E2)');
    expect(e2).toContain('QPDF_EXE: ${{ steps.qpdf.outputs.exe }}');
    expect(e2).toContain("if (-not $env:QPDF_EXE) { throw");
    expect(e2).toContain('--bins annotations::qpdf_check::tests::qpdf_reads_the_interchange_fixtures_when_provided -- --ignored --exact');
    expect(e2).toContain('if ($code -ne 0) { throw');
    expect(e2).toContain("'^test result: ok\\. 1 passed; 0 failed; 0 ignored;'");
    expect(e2).toContain('.Count -ne 1) { throw');
    expect(e2).not.toMatch(/continue-on-error|if:/);
  });

  it('runs qpdf only after the master-only Cargo cache save, so nothing it touches can enter that cache (SM7 L-1)', () => {
    const save = workflow.indexOf('      - name: Save Cargo dependency cache\n');
    const e2 = workflow.indexOf('      - name: Annotation interchange check with the pinned qpdf (E2)\n');
    expect(save).toBeGreaterThan(-1);
    expect(e2).toBeGreaterThan(save);
    expect(workflow.indexOf('QPDF_EXE: ', 0)).toBeGreaterThan(save);
  });

  it('is wired into ci.yml only: no other workflow mentions qpdf', () => {
    const others = readdirSync('.github/workflows').filter((name) => /\.ya?ml$/.test(name) && name !== 'ci.yml');
    expect(others).toEqual(expect.arrayContaining(['release.yml', 'ocr-signed-artifact.yml']));
    for (const name of others) {
      expect(readFileSync(join('.github/workflows', name), 'utf8'), name).not.toMatch(/qpdf/i);
    }
  });

  it('ships nothing from qpdf: not in the bundle resources or the notices inventory', () => {
    expect(readFileSync('src-tauri/tauri.conf.json', 'utf8')).not.toMatch(/qpdf/i);
    expect(readFileSync('src-tauri/resources/third-party-licenses/inventory.json', 'utf8')).not.toMatch(/qpdf/i);
    expect(readFileSync('src-tauri/resources/third-party-licenses/THIRD-PARTY-NOTICES.txt', 'utf8')).not.toMatch(/qpdf/i);
  });

  it('cannot be skipped by cache housekeeping: the prune and save continue on error', () => {
    const e2 = workflow.indexOf('      - name: Annotation interchange check with the pinned qpdf (E2)\n');
    for (const name of ['Keep only compiled dependencies in the Cargo cache', 'Save Cargo dependency cache']) {
      const start = workflow.indexOf(`      - name: ${name}\n`);
      expect(start, name).toBeGreaterThan(-1);
      expect(start, name).toBeLessThan(e2);
      expect(workflow.slice(start, workflow.indexOf('\n      - ', start + 1)), name).toContain('\n        continue-on-error: true\n');
    }
  });
});

describe('pinned Rust toolchain', () => {
  it('installs one explicit toolchain version in every workflow that installs Rust', () => {
    const files = readdirSync('.github/workflows').filter((name) => /\.ya?ml$/.test(name));
    const installers = files.filter((name) => readFileSync(join('.github/workflows', name), 'utf8').includes('dtolnay/rust-toolchain@'));
    expect(installers.sort()).toEqual(['ci.yml', 'ocr-signed-artifact.yml', 'release.yml', 'windows-validation.yml']);
    for (const name of installers) {
      const text = readFileSync(join('.github/workflows', name), 'utf8').replace(/\r\n?/g, '\n');
      expect(text.match(/dtolnay\/rust-toolchain@/g), name).toHaveLength(1);
      expect(text, name).toMatch(/uses: dtolnay\/rust-toolchain@89b12181fb390509a0842a86cc55eeb8eb928c1d #[^\n]*\n        with:\n          toolchain: 1\.100\.1\n/);
      expect(text, name).not.toMatch(/rustup (?:default|update|toolchain install)|toolchain: stable|stable branch head/);
    }
  });
});

describe('ignored PDFium probes run one at a time (SM0 2026-12-06)', () => {
  const helper = readFileSync('scripts/run-ignored-probes.ps1', 'utf8').replace(/\r\n?/g, '\n');
  const listed = [...helper.matchAll(/^  '([a-z_:0-9]+)',?$/gm)].map((match) => match[1]);

  it('lists the recovery, shape, drawing and unwired probes, each a full test path, once', () => {
    expect(listed.length).toBe(18);
    expect(new Set(listed).size).toBe(listed.length);
    for (const name of [
      'service::tests::unreadable_recovery_opens_view_only_and_refuses_every_edit',
      'service::tests::unwired_version_4_content_refuses_restore_and_keeps_the_record',
      'service::tests::every_shape_command_refuses_on_each_document_level_refusal',
      'service::tests::a_saved_drawing_reopens_as_the_apps_own_and_can_be_deleted',
      'service::recovery_restart_tests::restart_recovery_survives_fresh_workers',
      'recovery_store::process_tests::cross_process_lock_serializes_admission_and_generations',
    ]) expect(listed).toContain(name);
    for (const name of listed) expect(name).toMatch(/^[a-z_]+::[a-z_]+::[a-z0-9_]+$|^service::tests::[a-z0-9_]+$/);
  });

  it('is one bounded ci.yml step that cannot be skipped or soft-fail', () => {
    expect(workflow).toContain('      - name: Run each ignored PDFium probe alone\n        timeout-minutes: 10\n        shell: pwsh\n        run: ./scripts/run-ignored-probes.ps1\n');
    expect(workflow.match(/run-ignored-probes\.ps1/g)).toHaveLength(1);
  });

  it('runs each probe alone with --ignored --exact and needs exactly one passed test', () => {
    expect(helper).toContain("@('test', '--locked', '--manifest-path', $manifest, '--bins', $name, '--', '--ignored', '--exact', '--test-threads=1')");
    expect(helper).toContain("'^test result: ok\\. 1 passed; 0 failed; 0 ignored;'");
    expect(helper).toContain('elseif ($footers.Count -ne 1)');
    expect(helper).toContain('if ($failed.Count -gt 0) { throw');
    expect(helper).not.toMatch(/continue-on-error|--include-ignored|--skip/);
  });

  it('lists exactly the source probes that must run alone, plus the two multi-process parents', () => {
    const fromSource = sourceProbeNames();
    expect(fromSource.length).toBeGreaterThanOrEqual(15);
    expect(compareWithList(fromSource)).toEqual({ missing: [], extra: [] });
    const fake = '    #[test]\n    #[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]\n    fn a_future_probe_nobody_listed(){}\n';
    expect(probeNamesIn(fake)).toEqual(['a_future_probe_nobody_listed']);
    expect(compareWithList([...fromSource, ...probeNamesIn(fake)])).toEqual({ missing: ['a_future_probe_nobody_listed'], extra: [] });
    expect(compareWithList(fromSource.filter((name) => name !== 'unreadable_recovery_opens_view_only_and_refuses_every_edit'))).toEqual({ missing: [], extra: ['unreadable_recovery_opens_view_only_and_refuses_every_edit'] });
  });

  it('accepts only one exact passing receipt with exit 0 from a fake cargo', () => {
    const root = join(tmpdir(), `pdf-workstation-ignored-probes-${randomUUID()}`);
    mkdirSync(root, { recursive: true });
    const probe = 'service::tests::unreadable_recovery_opens_view_only_and_refuses_every_edit';
    const fake = (name: string, footer: string, code: number) => {
      const path = join(root, `${name}.cmd`);
      writeFileSync(path, `@echo off\r\necho ${footer}\r\nexit /b ${code}\r\n`, 'utf8');
      return path;
    };
    const run = (cargo: string, only: string) => {
      const result = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', 'scripts/run-ignored-probes.ps1', '-CargoPath', cargo, '-Only', only], { encoding: 'utf8', timeout: 25_000 });
      expect(result.error).toBeUndefined();
      return { status: result.status, text: `${result.stdout}\n${result.stderr}`.replace(/\u001b\[[0-9;]*m/g, '').replace(/\s*\|\s*/g, ' ').replace(/\s+/g, ' ') };
    };
    try {
      const pass = 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 848 filtered out; finished in 0.01s';
      const ok = run(fake('ok', pass, 0), probe);
      expect(ok.status).toBe(0);
      expect(ok.text).toContain('All 1 ignored probes passed, each alone.');

      const zero = run(fake('zero', 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.00s', 0), probe);
      expect(zero.status).not.toBe(0);
      expect(zero.text).toContain('did not run exactly one test');
      expect(zero.text).toContain('1 of 1 ignored probe(s) failed');

      const crashed = run(fake('crashed', pass, 3), probe);
      expect(crashed.status).not.toBe(0);
      expect(crashed.text).toContain(`${probe} (exit 3)`);

      const unlisted = run(fake('unlisted', pass, 0), 'service::tests::not_a_listed_probe');
      expect(unlisted.status).not.toBe(0);
      expect(unlisted.text).toContain('Not a listed ignored probe');
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }, 120_000);
});

const aloneReason = 'must run alone because PDFium binding is process-global';
const multiProcessParents = ['restart_recovery_survives_fresh_workers', 'cross_process_lock_serializes_admission_and_generations'];

function probeNamesIn(source: string): string[] {
  const pattern = /#\[ignore\s*=\s*"([^"]*)"\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?fn\s+([A-Za-z0-9_]+)/g;
  return [...source.matchAll(pattern)].filter((match) => match[1].includes(aloneReason)).map((match) => match[2]);
}

function sourceProbeNames(): string[] {
  const names: string[] = [];
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.name.endsWith('.rs')) names.push(...probeNamesIn(readFileSync(path, 'utf8')));
    }
  };
  walk('src-tauri/src');
  return names;
}

function compareWithList(fromSource: string[]) {
  const helper = readFileSync('scripts/run-ignored-probes.ps1', 'utf8').replace(/\r\n?/g, '\n');
  const listed = [...helper.matchAll(/^  '([a-z_:0-9]+)',?$/gm)].map((match) => match[1].split('::').pop()!);
  const expected = new Set([...fromSource, ...multiProcessParents]);
  return {
    missing: [...expected].filter((name) => !listed.includes(name)).sort(),
    extra: listed.filter((name) => !expected.has(name)).sort(),
  };
}
