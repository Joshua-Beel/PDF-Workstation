import { describe, expect, it } from 'vitest';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { scratchFolder } from './test-scratch';
import { SPAWN_HANG_MS } from './test-limits';

const workflow = readFileSync('.github/workflows/release.yml', 'utf8').replace(/\r\n/g, '\n');
const versionValidator = readFileSync('scripts/assert-release-version.ps1', 'utf8');
const serviceSource = readFileSync('src-tauri/src/service.rs', 'utf8');
const restartSource = readFileSync('src-tauri/src/recovery_restart_tests.rs', 'utf8');
const currentVersion: string = JSON.parse(readFileSync('package.json', 'utf8')).version;
const wrongVersion = '0.0.0';

function versionFixture(lineEnding: '\n' | '\r\n') {
  const root = scratchFolder('pdf-workstation-release-version-');
  for (const path of ['package.json', 'package-lock.json', 'src-tauri/tauri.conf.json', 'src-tauri/Cargo.toml', 'src-tauri/Cargo.lock']) {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    const source = readFileSync(path, 'utf8').replace(/\r?\n/g, lineEnding);
    writeFileSync(target, source, 'utf8');
  }
  return root;
}

function validateFixture(root: string) {
  return spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', 'scripts/assert-release-version.ps1', '-ProjectRoot', root, '-Version', currentVersion], {
    cwd: process.cwd(), encoding: 'utf8', timeout: SPAWN_HANG_MS,
  });
}

describe('release workflow contract', () => {
  it('installs release dependencies without any restored Actions cache', () => {
    expect(workflow).not.toMatch(/^\s*cache:/m);
    expect(workflow).toContain("node-version: '22'\n          package-manager-cache: false\n");
    expect(workflow).not.toMatch(/actions\/cache|rust-cache/);
  });

  it('pins every action to an immutable full commit SHA', () => {
    const uses = [...workflow.matchAll(/^\s*-?\s*uses:\s*([^\s#]+)\s*(?:#.*)?$/gm)].map(match => match[1]);
    // The audit workflow comes from the same commit; its own actions are pinned (workflow-action-pins.test.ts).
    expect(uses.shift()).toBe('./.github/workflows/dependency-audit.yml');
    expect(uses).toEqual([
      'actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1',
      'actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1',
      'dtolnay/rust-toolchain@89b12181fb390509a0842a86cc55eeb8eb928c1d',
      'actions/setup-dotnet@a98b56852c35b8e3190ac28c8c2271da59106c68',
      'actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9',
      'actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9',
      'actions/download-artifact@37930b1c2abaa49bbe596cd826c3c89aef350131',
      'actions/download-artifact@37930b1c2abaa49bbe596cd826c3c89aef350131',
    ]);
    for (const use of uses) expect(use).toMatch(/^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/);
    expect(workflow).not.toMatch(/uses:\s*[^\s]+@(?:v\d+|stable|main|master)\b/);
  });

  it('binds an exact stable tag, every version source, checkout, and draft target to one commit', () => {
    expect(workflow).toContain('fetch-depth: 0');
    expect(workflow).toContain('ref: ${{ github.sha }}');
    expect(workflow).toContain("'^v(?<version>\\d+\\.\\d+\\.\\d+)$'");
    expect(workflow).toContain('./scripts/assert-release-version.ps1 -ProjectRoot (Get-Location).Path -Version $version');
    for (const source of ['package.json', 'package-lock.json', 'src-tauri/tauri.conf.json', 'src-tauri/Cargo.toml', 'src-tauri/Cargo.lock']) expect(versionValidator).toContain(source);
    expect(workflow).toContain('git rev-parse HEAD');
    expect(workflow).toContain('git rev-parse "$($env:GITHUB_REF_NAME)^{commit}"');
    expect(workflow).toContain('$head -cne $env:GITHUB_SHA -or $tagCommit -cne $env:GITHUB_SHA');
    expect(workflow).toContain('--verify-tag --draft --target $env:GITHUB_SHA');
    expect(workflow).toContain('-not $release.isDraft');
    expect(workflow).toContain('$release.targetCommitish -cne $env:GITHUB_SHA');
    expect(workflow).not.toMatch(/gh release (?:edit|upload).*--latest|gh release edit.*--draft=false/);
  });

  it('signs only reviewed master commits behind the release environment, with least-privilege tokens', () => {
    const publishStart = workflow.indexOf('\n  publish:\n');
    expect(publishStart).toBeGreaterThan(0);
    const installer = workflow.slice(0, publishStart);
    const publish = workflow.slice(publishStart);
    expect(workflow).toMatch(/^permissions: \{\}$/m);
    expect(workflow.match(/^\s+environment:/gm)).toHaveLength(1);
    expect(installer).toContain('  installer:\n    runs-on: windows-2022\n    environment: release\n    permissions:\n      contents: read\n');
    expect(installer).toContain('persist-credentials: false');
    expect(installer).not.toContain('contents: write');
    expect(installer).not.toContain('github.token');
    expect(installer).not.toContain('gh release');
    const ancestor = installer.indexOf('git merge-base --is-ancestor $env:GITHUB_SHA refs/remotes/origin/master');
    expect(ancestor).toBeGreaterThan(installer.indexOf('$head -cne $env:GITHUB_SHA -or $tagCommit -cne $env:GITHUB_SHA'));
    expect(ancestor).toBeLessThan(installer.indexOf('- run: npm ci'));
    expect(installer).toContain("if ($LASTEXITCODE -ne 0) { throw 'The release tag must point to a commit that is already on origin/master.' }");
    expect(installer).toContain('git rev-parse --verify --quiet refs/remotes/origin/master');
    expect(publish).toContain('    needs: [audit, installer]\n    runs-on: windows-latest\n    permissions:\n      contents: write\n');
    for (const forbidden of ['actions/checkout', 'npm ', 'cargo ', 'scripts/', 'secrets.', 'node ']) expect(publish).not.toContain(forbidden);
    expect(workflow.match(/GH_TOKEN: \$\{\{ github\.token \}\}/g)).toHaveLength(1);
    const createStep = publish.indexOf('- name: Create draft release');
    expect(publish.indexOf('GH_TOKEN: ${{ github.token }}')).toBeGreaterThan(createStep);
    expect(publish).toContain('--notes-file release-notes/release-notes.md');
    expect(publish).toContain("throw 'Downloaded updater manifest is not bound to the exact version, installer URL, detached signature, and release notes.'");
    expect(publish).toContain("$manifest.platforms.'windows-x86_64'.url -cne $expectedUrl");
    expect(publish).toContain('$expectedUrl = "https://github.com/Joshua-Beel/PDF-Workstation/releases/download/v$($env:RELEASE_VERSION)/$($installerName.Replace(\' \', \'.\'))"');
    expect(publish).toContain('$signedFiles[0] -cne $installerName');
    expect(publish.indexOf("throw 'Downloaded updater signature does not name the exact installer in its trusted comment.'")).toBeGreaterThan(0);
    expect(publish.indexOf("throw 'Downloaded updater signature does not name the exact installer in its trusted comment.'")).toBeLessThan(publish.indexOf('- name: Create draft release'));
  });

  it('gives the updater key only to the signing build step and checks the signed installer name', () => {
    expect(workflow.match(/secrets\.TAURI_SIGNING_PRIVATE_KEY\b/g)).toHaveLength(2);
    expect(workflow.match(/TAURI_SIGNING_PRIVATE_KEY: \$\{\{ secrets\.TAURI_SIGNING_PRIVATE_KEY \}\}/g)).toHaveLength(1);
    expect(workflow).toContain("UPDATER_KEY_PRESENT: ${{ secrets.TAURI_SIGNING_PRIVATE_KEY != '' }}");
    const build = workflow.indexOf('- name: Build publisher-signed installer and signed update manifest');
    const key = workflow.indexOf('TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}');
    expect(key).toBeGreaterThan(build);
    expect(key).toBeLessThan(workflow.indexOf('- name: Verify exact release asset inventory'));
    expect(workflow).not.toContain('secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD');
    expect(workflow).toContain("TAURI_SIGNING_PRIVATE_KEY_PASSWORD: ''");
    expect(workflow).toContain('$signedFiles[0] -cne $installerName');
    expect(workflow).toContain("throw 'Updater signature does not name the exact installer in its trusted comment; installed clients would refuse this update.'");
  });

  it('executes the exact six-source validator for LF, CRLF, mismatches, missing roots, and duplicate Cargo packages', () => {
    expect(currentVersion).toMatch(/^\d+\.\d+\.\d+$/);
    expect(currentVersion).not.toBe(wrongVersion);
    expect(versionValidator).toContain('ConvertFrom-Json -AsHashtable');
    expect(versionValidator).toContain("$lockRoot = $packageLock['packages']['']");
    const roots: string[] = [];
    try {
      for (const ending of ['\n', '\r\n'] as const) {
        const root = versionFixture(ending); roots.push(root);
        const result = validateFixture(root);
        expect(result.status, result.stderr || result.stdout).toBe(0);
      }
      for (const mutate of [
        (root: string) => { const value = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')); value.version = wrongVersion; writeFileSync(join(root, 'package.json'), JSON.stringify(value), 'utf8'); },
        (root: string) => { const value = JSON.parse(readFileSync(join(root, 'package-lock.json'), 'utf8')); value.version = wrongVersion; writeFileSync(join(root, 'package-lock.json'), JSON.stringify(value), 'utf8'); },
        (root: string) => { const value = JSON.parse(readFileSync(join(root, 'package-lock.json'), 'utf8')); value.packages[''].version = wrongVersion; writeFileSync(join(root, 'package-lock.json'), JSON.stringify(value), 'utf8'); },
        (root: string) => { const value = JSON.parse(readFileSync(join(root, 'src-tauri/tauri.conf.json'), 'utf8')); value.version = wrongVersion; writeFileSync(join(root, 'src-tauri/tauri.conf.json'), JSON.stringify(value), 'utf8'); },
        (root: string) => writeFileSync(join(root, 'src-tauri/Cargo.toml'), readFileSync(join(root, 'src-tauri/Cargo.toml'), 'utf8').replace(`version = "${currentVersion}"`, `version = "${wrongVersion}"`), 'utf8'),
        (root: string) => writeFileSync(join(root, 'src-tauri/Cargo.lock'), readFileSync(join(root, 'src-tauri/Cargo.lock'), 'utf8').replace(`name = "pdf-workstation"\nversion = "${currentVersion}"`, `name = "pdf-workstation"\nversion = "${wrongVersion}"`), 'utf8'),
        (root: string) => { const value = JSON.parse(readFileSync(join(root, 'package-lock.json'), 'utf8')); delete value.packages['']; writeFileSync(join(root, 'package-lock.json'), JSON.stringify(value), 'utf8'); },
        (root: string) => writeFileSync(join(root, 'src-tauri/Cargo.lock'), `${readFileSync(join(root, 'src-tauri/Cargo.lock'), 'utf8')}\n[[package]]\nname = "pdf-workstation"\nversion = "${currentVersion}"\n`, 'utf8'),
      ]) {
        const root = versionFixture('\n'); roots.push(root); mutate(root);
        expect(validateFixture(root).status).not.toBe(0);
      }
    } finally {
      for (const root of roots) rmSync(root, { recursive: true, force: true });
    }
  });

  it('fails closed on signing and publishes only the explicit three-asset draft inventory', () => {
    expect(workflow.indexOf('run: node scripts/dependency-notices.mjs --check')).toBeGreaterThan(workflow.indexOf('run: cargo fetch --locked --target x86_64-pc-windows-msvc --manifest-path src-tauri/Cargo.toml'));
    const frontendGate = '- run: npm test -- --pool=threads --maxWorkers=1 --no-file-parallelism';
    expect(workflow.indexOf('run: node scripts/dependency-notices.mjs --check')).toBeLessThan(workflow.indexOf(frontendGate));
    expect(workflow).toContain(frontendGate);
    expect(workflow).toContain('- run: ./scripts/run-native-recovery-gates.ps1\n        shell: pwsh');
    expect(workflow).not.toMatch(/run: cargo test/);
    expect(serviceSource).toContain('fn recovery_checkpoint_ack_is_durable_and_explicit_restore_replays_exact_state()');
    expect(serviceSource).toContain('fn explicit_discard_is_idempotent_and_resolves_post_publish_lock()');
    expect(serviceSource).toContain('fn keep_recovered_edits_never_serves_a_render_cached_during_the_offer()');
    expect(restartSource).toContain('fn restart_recovery_survives_fresh_workers()');
    for (const secret of [
      'TAURI_SIGNING_PRIVATE_KEY',
      'AZURE_TENANT_ID',
      'AZURE_CLIENT_ID',
      'AZURE_CLIENT_SECRET',
      'AZURE_SIGNING_ENDPOINT',
      'AZURE_SIGNING_ACCOUNT',
      'AZURE_SIGNING_PROFILE',
    ]) {
      expect(workflow).toContain(`secrets.${secret}`);
    }
    expect(workflow).toContain('./scripts/build-installer.ps1 -AzureSigning');
    expect(workflow).toContain("$expected = @($installerName, \"$installerName.sig\", 'latest.json')");
    expect(workflow).toContain('$actual.Count -ne 3');
    expect(workflow).toContain('Updater manifest is not bound to the exact version, installer, detached signature, and release notes.');
    expect(workflow).toContain('src-tauri/target/release/bundle/nsis/PDF Workstation_${{ env.RELEASE_VERSION }}_x64-setup.exe');
    expect(workflow).toContain('src-tauri/target/release/bundle/nsis/PDF Workstation_${{ env.RELEASE_VERSION }}_x64-setup.exe.sig');
    expect(workflow).toContain('src-tauri/target/release/bundle/nsis/latest.json');
    expect(workflow).not.toMatch(/bundle\/nsis\/\*|Get-ChildItem[^\n]+Where-Object[^\n]+\.(?:exe|sig|json)/);
  });

  it('keeps version metadata, updater trust, and release limitations exact', () => {
    const pkg = JSON.parse(readFileSync('package.json', 'utf8'));
    const npmLock = JSON.parse(readFileSync('package-lock.json', 'utf8'));
    const tauri = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
    const cargo = readFileSync('src-tauri/Cargo.toml', 'utf8').match(/^version = "([^"]+)"$/m)?.[1];
    const cargoLock = readFileSync('src-tauri/Cargo.lock', 'utf8').match(/\[\[package\]\]\r?\nname = "pdf-workstation"\r?\nversion = "([^"]+)"/)?.[1];
    expect([pkg.version, npmLock.version, npmLock.packages[''].version, tauri.version, cargo, cargoLock]).toEqual(Array(6).fill(currentVersion));
    expect(tauri.plugins.updater).toEqual({
      pubkey: 'dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDNFNkRENTQ5MTZBNEU1RTgKUldUbzVhUVdTZFZ0UG9SVS9rWk15TFRhMUc0R0pzWEdGQXFhMGlFcWJ6UlFyRmJiU0cvUExqclkK',
      endpoints: ['https://github.com/Joshua-Beel/PDF-Workstation/releases/latest/download/latest.json'],
      windows: { installMode: 'passive' },
    });
    const notes = readFileSync('docs/release-notes.md', 'utf8').replace(/\r\n?/g, '\n');
    expect(notes.startsWith(`## ${currentVersion}\n`)).toBe(true);
    expect(notes.match(/^#{1,2} /gm), 'latest.json carries the whole file, so it holds only the released version').toHaveLength(1);
    expect(notes).toContain('tested in source builds');
    expect(notes).toContain(`unverified in an installed ${currentVersion} build`);
    expect(notes).toContain('Accuracy on real scans is unmeasured.');
    expect(notes).toContain('PDF signing, certificate signatures or signature validation');
    expect(notes).toContain('every save writes a new copy');
    expect(notes.length).toBeLessThan(4096);
    expect(readFileSync('.gitattributes', 'utf8').replace(/\r\n?/g, '\n').split('\n')).toContain('docs/release-notes.md text eol=lf');
    expect(readFileSync('docs/release-notes.md', 'utf8'), 'latest.json notes must not carry CRLF from a Windows checkout').not.toContain('\r');
  });

  it('builds the release installer with a fresh pinned OCR engine signed by the same Azure profile, using no new secret', () => {
    const steps = workflow.split(/\n      - /);
    const step = (marker: string) => {
      const found = steps.filter(text => text.includes(marker));
      expect(found, marker).toHaveLength(1);
      return found[0];
    };
    expect(workflow).toContain('      OCR_SETUP_ROOT: target/ocr-release-setup-${{ github.run_id }}-${{ github.run_attempt }}\n');
    expect(workflow).toContain('      RELEASE_PROOF_ROOT: target/ocr-release-build-${{ github.run_id }}-${{ github.run_attempt }}\n');
    expect(workflow).toContain('      EXPECTED_PUBLISHER: Joshua Beel\n');
    const setup = step('Build the pinned unsigned OCR setup');
    expect(setup).toContain('run: ./scripts/setup-ocr.ps1 -OutputRoot $env:OCR_SETUP_ROOT -Jobs 4');
    expect(setup).not.toMatch(/secrets\.|^\s+env:/m);
    expect(workflow.indexOf('Build the pinned unsigned OCR setup')).toBeGreaterThan(workflow.indexOf('run: ./scripts/run-native-recovery-gates.ps1'));
    expect(workflow.indexOf('Build the pinned unsigned OCR setup')).toBeLessThan(workflow.indexOf('Install Azure Artifact Signing CLI'));
    const build = step('Build publisher-signed installer with OCR and signed update manifest');
    for (const line of ['./scripts/build-installer.ps1 -AzureSigning `', '-OcrSetupRoot $env:OCR_SETUP_ROOT `', '-OutputRoot $env:RELEASE_PROOF_ROOT `', '-ExpectedPublisher $env:EXPECTED_PUBLISHER `', '-SourceRevision $env:GITHUB_SHA']) expect(build).toContain(line);
    expect(build).not.toMatch(/-ArtifactOnly|-UnsignedLocal/);
    expect([...build.matchAll(/secrets\.([A-Z_]+)/g)].map(match => match[1]).sort()).toEqual(['AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET', 'AZURE_SIGNING_ACCOUNT', 'AZURE_SIGNING_ENDPOINT', 'AZURE_SIGNING_PROFILE', 'AZURE_TENANT_ID', 'TAURI_SIGNING_PRIVATE_KEY']);
    const proof = step('Verify the release OCR installer proof');
    expect(proof).not.toMatch(/secrets\.|^\s+env:/m);
    for (const check of ["$receipt.mode -cne 'azure-signed-release-ocr'", '$receipt.sourceRevision -cne $env:GITHUB_SHA', '@($receipt.ocr.packagedResources).Count -ne 5', '$receipt.signatures.expectedPublisher -cne $env:EXPECTED_PUBLISHER', "$receipt.signatures.engine -cne 'Valid'", "$receipt.signatures.originalEngine -cne 'NotSigned'"]) expect(proof).toContain(check);
    expect(workflow.indexOf('Verify the release OCR installer proof')).toBeLessThan(workflow.indexOf('Verify exact release asset inventory'));
    expect([...workflow.matchAll(/secrets\.([A-Z_]+)/g)].map(match => match[1]).filter((name, index, all) => all.indexOf(name) === index).sort()).toEqual(['AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET', 'AZURE_SIGNING_ACCOUNT', 'AZURE_SIGNING_ENDPOINT', 'AZURE_SIGNING_PROFILE', 'AZURE_TENANT_ID', 'TAURI_SIGNING_PRIVATE_KEY']);
  });

  it('rechecks the tracked tree after the test gates and before any build or signing', () => {
    const steps = workflow.split(/\n      - /).filter(text => text.startsWith('name: Recheck tracked source after the test gates'));
    expect(steps).toHaveLength(1);
    for (const command of ['git diff --quiet --\n', 'git diff --cached --quiet --\n']) expect(steps[0]).toContain(command);
    expect(steps[0].match(/if \(\$LASTEXITCODE -ne 0\) \{ throw /g)).toHaveLength(2);
    expect(steps[0]).not.toMatch(/continue-on-error|^\s+if:/m);
    const at = workflow.indexOf('name: Recheck tracked source after the test gates');
    expect(at).toBeGreaterThan(workflow.indexOf('run: ./scripts/run-native-recovery-gates.ps1'));
    expect(at).toBeGreaterThan(workflow.indexOf('run: npm test'));
    expect(at).toBeLessThan(workflow.indexOf('Build the pinned unsigned OCR setup'));
  });

  it('checks the packaged executable for debug-only setting names after the build and before any upload', () => {
    const steps = workflow.split(/\n      - /).filter(text => text.includes('assert-release-exe-clean.ps1'));
    expect(steps).toHaveLength(1);
    const [step] = steps;
    expect(step).toContain('./scripts/assert-release-exe-clean.ps1 -Path (Join-Path $env:RELEASE_PROOF_ROOT $receipt.application.path)');
    expect(step).not.toMatch(/continue-on-error|^\s+if:|secrets\./m);
    const at = workflow.indexOf('assert-release-exe-clean.ps1');
    expect(at).toBeGreaterThan(workflow.indexOf('./scripts/build-installer.ps1 -AzureSigning'));
    expect(at).toBeLessThan(workflow.indexOf('actions/upload-artifact@'));
    expect(readFileSync('scripts/build-installer.ps1', 'utf8')).toContain('application = @{ path = $packagedApplication.Substring($resolvedOutput.Length + 1)');
  });

  it('checks the executable in every installer build, and before the publisher signs it', () => {
    const builder = readFileSync('scripts/build-installer.ps1', 'utf8');
    expect(builder.match(/& "\$PSScriptRoot\/assert-release-exe-clean\.ps1" -Path \$packagedApplication/g)).toHaveLength(2);
    expect(readFileSync('.github/workflows/ocr-signed-artifact.yml', 'utf8')).toContain('./scripts/build-installer.ps1');
    const root = scratchFolder('pdf-workstation-presign-');
    try {
      const application = join(root, 'pdf-workstation.exe');
      writeFileSync(application, Buffer.concat([Buffer.from('MZ'), Buffer.from('PDF_WORKSTATION_PDF_ENGINE_HELPER')]));
      const env: Record<string, string | undefined> = { ...process.env };
      for (const key of Object.keys(env)) if (key.toLowerCase() === 'psmodulepath') delete env[key];
      for (const name of ['AZURE_SIGNING_ENDPOINT', 'AZURE_SIGNING_ACCOUNT', 'AZURE_SIGNING_PROFILE', 'PDF_WORKSTATION_SIGNED_OCR_ENGINE_PATH', 'PDF_WORKSTATION_SIGNED_OCR_ENGINE_SHA256', 'PDF_WORKSTATION_EXPECTED_PUBLISHER']) env[name] = 'unused';
      env.PDF_WORKSTATION_SIGNED_OCR_ENGINE_BYTES = '1';
      const result = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', 'scripts/ocr/windows-signing.ps1', '-TauriSign', '-Path', application], { encoding: 'utf8', timeout: SPAWN_HANG_MS, env });
      expect(result.status).not.toBe(0);
      expect(`${result.stdout}${result.stderr}`.replace(/\s+/g, '')).toContain('debug-onlysettingname');
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it('fails the executable check on either name, in either encoding, and on a missing or non-executable file', () => {
    const script = readFileSync('scripts/assert-release-exe-clean.ps1', 'utf8');
    const markers = ['src-tauri/src/data_dirs.rs', 'src-tauri/src/pdf_helper/mod.rs']
      .map(path => readFileSync(path, 'utf8').match(/const (?:TEST_DATA_DIR|HELPER_SETTING)_VARIABLE: &str = "([A-Z_]+)";/)![1]);
    expect(markers).toEqual(['PDF_WORKSTATION_TEST_DATA_DIR', 'PDF_WORKSTATION_PDF_ENGINE_HELPER']);
    for (const marker of markers) expect(script).toContain(`'${marker}'`);
    const root = scratchFolder('pdf-workstation-release-exe-');
    const run = (name: string, content?: Buffer) => {
      const path = join(root, name);
      if (content) writeFileSync(path, content);
      return spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', 'scripts/assert-release-exe-clean.ps1', '-Path', path], { encoding: 'utf8', timeout: SPAWN_HANG_MS });
    };
    const exe = (...parts: Buffer[]) => Buffer.concat([Buffer.from('MZ'), Buffer.from([0, 255, 128]), ...parts, Buffer.from([0, 200])]);
    try {
      const clean = run('clean.exe', exe(Buffer.from('PDF_WORKSTATION_OCR_SETUP_ROOT')));
      expect(clean.status, clean.stderr).toBe(0);
      expect(clean.stdout).toContain('RELEASE_EXE_CLEAN');
      for (const marker of markers) {
        for (const encoding of ['ascii', 'utf16le'] as const) {
          expect(run(`${marker}-${encoding}.exe`, exe(Buffer.from(marker, encoding))).status, `${marker} ${encoding}`).not.toBe(0);
        }
      }
      expect(run('text.exe', Buffer.from('not an executable')).status).not.toBe(0);
      expect(run('missing.exe').status).not.toBe(0);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
