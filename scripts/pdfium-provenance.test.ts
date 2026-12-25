import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { scratchFolder } from './test-scratch';

const pinnedArchiveSha256 = '73CC0DE638AC2095E7445BF56A38200A5B7C7CA0E9F4BA144598F2457377AC08';

function runPwsh(args: string[], timeoutMs: number, host = 'pwsh.exe'): Promise<{ code: number | null; output: string }> {
  return new Promise((resolve, reject) => {
    const env = { ...process.env };
    if (host === 'powershell.exe') for (const key of Object.keys(env)) if (key.toLowerCase() === 'psmodulepath') delete env[key];
    const child = spawn(host, args, { windowsHide: true, env });
    let output = '';
    child.stdout.on('data', chunk => { output += chunk; });
    child.stderr.on('data', chunk => { output += chunk; });
    const timer = setTimeout(() => { child.kill(); reject(new Error(`pwsh timed out: ${output}`)); }, timeoutMs);
    child.on('error', error => { clearTimeout(timer); reject(error); });
    child.on('close', code => { clearTimeout(timer); resolve({ code, output }); });
  });
}

it('pins the same PDFium archive SHA-256 for setup and draft reconstruction', () => {
  const setup = readFileSync('scripts/setup-pdfium.ps1', 'utf8');
  const preparation = readFileSync('scripts/prepare-default-draft-pdfium.ps1', 'utf8');
  expect(setup).toContain(`$archiveSha256 = '${pinnedArchiveSha256}'`);
  expect(preparation).toContain(`$assetSha256='${pinnedArchiveSha256}'`);
});

it('refuses and deletes a downloaded PDFium archive whose SHA-256 differs from the pin, without extracting it', async () => {
  const root = scratchFolder('pdf-workstation-pdfium-pin-');
  const server = createServer();
  try {
    mkdirSync(join(root, 'scripts'));
    copyFileSync('scripts/setup-pdfium.ps1', join(root, 'scripts', 'setup-pdfium.ps1'));
    const payload = join(root, 'payload');
    mkdirSync(join(payload, 'bin'), { recursive: true });
    writeFileSync(join(payload, 'bin', 'pdfium.dll'), 'not the pinned binary');
    const tgz = join(root, 'substitute.tgz');
    const packed = spawnSync('tar', ['-czf', 'substitute.tgz', '-C', 'payload', 'bin'], { cwd: root, encoding: 'utf8' });
    expect(packed.status, packed.stderr).toBe(0);
    const bytes = readFileSync(tgz);
    const substituteSha256 = createHash('sha256').update(bytes).digest('hex').toUpperCase();
    expect(substituteSha256).not.toBe(pinnedArchiveSha256);

    let requests = 0;
    server.on('request', (_request, response) => { requests += 1; response.writeHead(200, { 'Content-Type': 'application/gzip' }); response.end(bytes); });
    await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
    const { port } = server.address() as AddressInfo;

    const result = await runPwsh(['-NoProfile', '-NonInteractive', '-File', join(root, 'scripts', 'setup-pdfium.ps1'), '-ArchiveUri', `http://127.0.0.1:${port}/pdfium-win-x64.tgz`], 60_000);
    expect(requests).toBe(1);
    expect(result.code, result.output).not.toBe(0);
    expect(result.output).toContain('PDFium archive SHA-256 mismatch');
    expect(result.output).toContain(substituteSha256);
    const resources = join(root, 'src-tauri', 'resources');
    expect(existsSync(join(resources, 'pdfium-win-x64.tgz'))).toBe(false);
    expect(existsSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'))).toBe(false);
    expect(readdirSync(resources)).toEqual([]);
  } finally {
    server.closeAllConnections();
    await new Promise<void>(resolve => server.close(() => resolve()));
    rmSync(root, { recursive: true, force: true });
  }
}, 90_000);

async function withPinnedArchiveFixture(archive: Buffer, body: (fixture: { resources: string; requests: () => number; runSetup: (extra?: string[], host?: string) => Promise<{ code: number | null; output: string }> }) => Promise<void>) {
  const root = scratchFolder('pdf-workstation-pdfium-swap-');
  const server = createServer();
  try {
    mkdirSync(join(root, 'scripts'));
    const archiveSha256 = createHash('sha256').update(archive).digest('hex').toUpperCase();
    const original = readFileSync('scripts/setup-pdfium.ps1', 'utf8');
    const pinLine = `$archiveSha256 = '${pinnedArchiveSha256}'`;
    expect(original.split(pinLine).length).toBe(2);
    writeFileSync(join(root, 'scripts', 'setup-pdfium.ps1'), original.replace(pinLine, `$archiveSha256 = '${archiveSha256}'`));
    let requests = 0;
    server.on('request', (_request, response) => { requests += 1; response.writeHead(200, { 'Content-Type': 'application/gzip' }); response.end(archive); });
    await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
    const { port } = server.address() as AddressInfo;
    await body({
      resources: join(root, 'src-tauri', 'resources'),
      requests: () => requests,
      runSetup: (extra = [], host = 'pwsh.exe') => runPwsh(['-NoProfile', '-NonInteractive', '-File', join(root, 'scripts', 'setup-pdfium.ps1'), '-ArchiveUri', `http://127.0.0.1:${port}/pdfium-win-x64.tgz`, ...extra], 60_000, host),
    });
  } finally {
    server.closeAllConnections();
    await new Promise<void>(resolve => server.close(() => resolve()));
    rmSync(root, { recursive: true, force: true });
  }
}

function packArchive(files: Record<string, string | Buffer>): Buffer {
  const root = scratchFolder('pdf-workstation-pdfium-pack-');
  try {
    for (const [relative, content] of Object.entries(files)) {
      mkdirSync(join(root, 'payload', relative, '..'), { recursive: true });
      writeFileSync(join(root, 'payload', relative), content);
    }
    const packed = spawnSync('tar', ['-czf', 'archive.tgz', '-C', 'payload', ...Object.keys(files)], { cwd: root, encoding: 'utf8' });
    expect(packed.status, packed.stderr).toBe(0);
    return readFileSync(join(root, 'archive.tgz'));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function seedStaleFolder(resources: string) {
  mkdirSync(join(resources, 'pdfium', 'bin'), { recursive: true });
  writeFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'stale unverified binary');
  writeFileSync(join(resources, 'pdfium', 'leftover.txt'), 'from an older archive');
}

it('replaces a stale, unmarked pdfium folder with the verified archive and re-extracts when the recorded DLL hash no longer matches', async () => {
  const archive = packArchive({ 'bin/pdfium.dll': 'verified binary', LICENSE: 'license text' });
  await withPinnedArchiveFixture(archive, async ({ resources, requests, runSetup }) => {
    seedStaleFolder(resources);
    const stale = await runSetup(['-SkipIfCurrent']);
    expect(stale.code, stale.output).toBe(0);
    expect(requests()).toBe(1);
    expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('verified binary');
    expect(readdirSync(join(resources, 'pdfium')).sort()).toEqual(['.verified-archive', 'LICENSE', 'bin']);
    expect(readdirSync(resources).sort()).toEqual(['pdfium', 'pdfium-win-x64.tgz']);
    const archiveSha256 = createHash('sha256').update(archive).digest('hex').toUpperCase();
    const dllSha256 = createHash('sha256').update('verified binary').digest('hex').toUpperCase();
    expect(readFileSync(join(resources, 'pdfium', '.verified-archive'), 'utf8')).toBe(`archive-sha256=${archiveSha256}\npdfium.dll-sha256=${dllSha256}\n`);

    const current = await runSetup(['-SkipIfCurrent']);
    expect(current.code, current.output).toBe(0);
    expect(current.output).toContain('already extracted');
    expect(requests()).toBe(1);

    writeFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'swapped after extraction');
    const tampered = await runSetup(['-SkipIfCurrent']);
    expect(tampered.code, tampered.output).toBe(0);
    expect(requests()).toBe(2);
    expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('verified binary');
  });
}, 120_000);

it('leaves no half-populated pdfium folder when a hash-matching archive fails to extract', async () => {
  const filler = Buffer.concat(Array.from({ length: 4096 }, (_, index) => createHash('sha512').update(String(index)).digest()));
  const full = packArchive({ 'bin/pdfium.dll': 'first entry', 'licenses/large.bin': filler });
  await withPinnedArchiveFixture(full.subarray(0, Math.floor(full.length * 0.7)), async ({ resources, requests, runSetup }) => {
    const fresh = await runSetup();
    expect(requests()).toBe(1);
    expect(fresh.code, fresh.output).not.toBe(0);
    expect(fresh.output).toContain('PDFium extraction failed');
    expect(readdirSync(resources)).toEqual(['pdfium-win-x64.tgz']);

    seedStaleFolder(resources);
    const overStale = await runSetup();
    expect(overStale.code, overStale.output).not.toBe(0);
    expect(readdirSync(resources).sort()).toEqual(['pdfium', 'pdfium-win-x64.tgz']);
    expect(readdirSync(join(resources, 'pdfium')).sort()).toEqual(['bin', 'leftover.txt']);
    expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('stale unverified binary');
  });
  await withPinnedArchiveFixture(packArchive({ LICENSE: 'license only' }), async ({ resources, runSetup }) => {
    const result = await runSetup();
    expect(result.code, result.output).not.toBe(0);
    expect(result.output).toContain('no bin/pdfium.dll');
    expect(readdirSync(resources)).toEqual(['pdfium-win-x64.tgz']);
  });
}, 120_000);

it('restores the previous pdfium folder intact when moving the staged folder into place fails', async () => {
  const archive = packArchive({ 'bin/pdfium.dll': 'verified binary', LICENSE: 'license text' });
  await withPinnedArchiveFixture(archive, async ({ resources, requests, runSetup }) => {
    seedStaleFolder(resources);
    const result = await runSetup(['-TestOnlyFailStagingMove']);
    expect(requests()).toBe(1);
    expect(result.code, result.output).not.toBe(0);
    expect(result.output).toContain('previous pdfium folder was restored unchanged');
    expect(readdirSync(resources).sort()).toEqual(['pdfium', 'pdfium-win-x64.tgz']);
    expect(readdirSync(join(resources, 'pdfium')).sort()).toEqual(['bin', 'leftover.txt']);
    expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('stale unverified binary');
    expect(readFileSync(join(resources, 'pdfium', 'leftover.txt'), 'utf8')).toBe('from an older archive');
  });
}, 120_000);

it('extracts with the Windows tar even when another tar comes first on PATH', async () => {
  const archive = packArchive({ 'bin/pdfium.dll': 'verified binary', LICENSE: 'license text' });
  const shadow = scratchFolder('pdf-workstation-pdfium-shadow-tar-');
  const pathKey = Object.keys(process.env).find(key => key.toLowerCase() === 'path')!;
  const originalPath = process.env[pathKey];
  try {
    writeFileSync(join(shadow, 'tar.cmd'), '@echo off\r\necho shadow tar was run\r\nexit /b 9\r\n', 'utf8');
    process.env[pathKey] = `${shadow};${originalPath}`;
    await withPinnedArchiveFixture(archive, async ({ resources, runSetup }) => {
      const result = await runSetup();
      expect(result.output).not.toContain('shadow tar was run');
      expect(result.code, result.output).toBe(0);
      expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('verified binary');
    });
  } finally {
    process.env[pathKey] = originalPath;
    rmSync(shadow, { recursive: true, force: true });
  }
}, 90_000);

it('fails clearly when the Windows tar is missing', async () => {
  const empty = scratchFolder('pdf-workstation-pdfium-no-tar-');
  try {
    const load = (script: string, name: string) => `$ast=[Management.Automation.Language.Parser]::ParseFile((Resolve-Path ./scripts/${script}),[ref]$null,[ref]$null);$node=$ast.Find({param($n)$n-is[Management.Automation.Language.FunctionDefinitionAst]-and$n.Name-ceq'${name}'},$true);if(-not$node){throw 'missing'};Invoke-Expression $node.Extent.Text;`;
    const missing = await runPwsh(['-NoProfile', '-NonInteractive', '-Command', `${load('setup-pdfium.ps1', 'Get-WindowsTar')}try{Get-WindowsTar '${empty.replace(/'/g, "''")}';'found'}catch{$_.Exception.Message}`], 30_000);
    expect(missing.output).toContain('Windows tar.exe was not found at');
    expect(missing.output).toContain('another tar on PATH is not used');

    const bounded = await runPwsh(['-NoProfile', '-NonInteractive', '-Command', `$ErrorActionPreference='Stop';${load('prepare-default-draft-pdfium.ps1', 'Invoke-BoundedTar')}Invoke-BoundedTar @('--version')`], 60_000);
    expect(bounded.code, bounded.output).toBe(0);
    expect(bounded.output).toContain('bsdtar');
  } finally {
    rmSync(empty, { recursive: true, force: true });
  }
}, 120_000);

const bareTarFinder = String.raw`param([string]$Root)
$ErrorActionPreference = 'Stop'
$files = @(Get-ChildItem -LiteralPath $Root -Recurse -File | Where-Object { $_.Extension -in '.ps1', '.psm1' })
foreach ($file in $files) {
  $errors = $null
  $ast = [Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$null, [ref]$errors)
  if ($errors) { throw "Parse errors in $($file.Name)" }
  $strings = $ast.FindAll({ param($n) $n -is [Management.Automation.Language.StringConstantExpressionAst] -or $n -is [Management.Automation.Language.ExpandableStringExpressionAst] }, $true)
  foreach ($node in $strings) {
    $parent = $node.Parent
    $bare = $node.Value -match '^\s*tar(\.exe)?\s*$' -or $node.Value -match '^\s*tar(\.exe)?\$'
    $commandLine = $node.Value -match '(^|[;&|])\s*tar(\.exe)?\s+(--?[a-z]|[cxt][vzjf]*(\s|$))'
    if (-not ($bare -or $commandLine)) { continue }
    if ($parent -is [Management.Automation.Language.CommandAst] -and $parent.GetCommandName() -eq 'Join-Path') { continue }
    if ($parent -is [Management.Automation.Language.ArrayLiteralAst]) {
      $index = $parent.Elements.IndexOf($node)
      if ($index -gt 0 -and $parent.Elements[$index - 1].Extent.Text -ceq "'-E'") { continue }
    }
    'BARE_TAR {0}:{1}' -f $file.Name, $node.Extent.StartLineNumber
  }
}
'SCANNED {0}' -f $files.Count
`;

it('no PowerShell script under scripts runs tar by bare name, in the listed call forms', async () => {
  const root = scratchFolder('pdf-workstation-bare-tar-');
  try {
    const finder = join(root, 'find.ps1');
    writeFileSync(finder, bareTarFinder, 'utf8');
    const scan = async (folder: string) => {
      const result = await runPwsh(['-NoProfile', '-NonInteractive', '-File', finder, '-Root', folder], 60_000);
      expect(result.code, result.output).toBe(0);
      return result.output.split(/\r?\n/).filter(Boolean);
    };
    const bad = ['tar xzf a.tgz', 'tar -xzf a.tgz', "& 'tar' -xf a", '& tar.exe -xf a', 'Start-Process tar -ArgumentList x', 'Start-Process -FilePath "tar.exe"', "$x = 'tar'", '$p.FileName = "tar"', "cmd /c 'tar -xf a'", 'Get-Content a | TAR -t', 'Get-Command tar', 'cmd /c "tar -xf $archive"', 'Invoke-Expression "tar.exe xzf $archive"', '$p.FileName = "tar$ext"', "cmd /c 'cd x && tar -xf a'", "cmd /c 'tar --extract -f a'"];
    const good = ["$t = Join-Path $dir 'tar.exe'", "& $tar -xzf a", "Invoke-X @('-E', 'tar', 'xzf', $a)", "& 'C:\\Windows\\System32\\tar.exe' -t", "# tar -xf a", "throw 'Tar entry is not accepted'", '"Tar expanded file data exceeds $cap"', "throw 'Bounded tar failed, timed out.'"];
    const samples = join(root, 'samples', 'sub');
    mkdirSync(samples, { recursive: true });
    writeFileSync(join(samples, 'bad.ps1'), bad.join('\n'), 'utf8');
    writeFileSync(join(samples, 'good.ps1'), good.join('\n'), 'utf8');
    expect(await scan(join(root, 'samples'))).toEqual([...bad.map((_, line) => `BARE_TAR bad.ps1:${line + 1}`), 'SCANNED 2']);
    const real = await scan('scripts');
    expect(real).toHaveLength(1);
    expect(Number(real[0].split(' ')[1])).toBeGreaterThan(readdirSync('scripts').filter((file) => file.endsWith('.ps1')).length);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}, 180_000);

function seedOrphanBackup(resources: string, name: string) {
  mkdirSync(join(resources, name, 'bin'), { recursive: true });
  writeFileSync(join(resources, name, 'bin', 'pdfium.dll'), 'orphaned by an interrupted swap');
}

it('does not claim a restore on a first run whose staged move fails, and keeps an orphaned backup when the run fails', async () => {
  const archive = packArchive({ 'bin/pdfium.dll': 'verified binary', LICENSE: 'license text' });
  await withPinnedArchiveFixture(archive, async ({ resources, requests, runSetup }) => {
    seedOrphanBackup(resources, '.pdfium-backup-0123456789abcdef0123456789abcdef');
    const result = await runSetup(['-SkipIfCurrent', '-TestOnlyFailStagingMove']);
    expect(requests()).toBe(1);
    expect(result.code, result.output).not.toBe(0);
    expect(result.output).toContain('No pdfium folder existed before this run');
    expect(result.output).not.toContain('restored unchanged');
    expect(readdirSync(resources).sort()).toEqual(['.pdfium-backup-0123456789abcdef0123456789abcdef', 'pdfium-win-x64.tgz']);
    expect(readFileSync(join(resources, '.pdfium-backup-0123456789abcdef0123456789abcdef', 'bin', 'pdfium.dll'), 'utf8')).toBe('orphaned by an interrupted swap');
  });
}, 120_000);

it('never reuses an orphaned backup, and removes stale backup and staging folders only after a verified folder is in place', async () => {
  const archive = packArchive({ 'bin/pdfium.dll': 'verified binary', LICENSE: 'license text' });
  await withPinnedArchiveFixture(archive, async ({ resources, requests, runSetup }) => {
    seedOrphanBackup(resources, '.pdfium-backup-11111111111111111111111111111111');
    seedOrphanBackup(resources, '.pdfium-staging-22222222222222222222222222222222');
    const fresh = await runSetup(['-SkipIfCurrent']);
    expect(fresh.code, fresh.output).toBe(0);
    expect(requests()).toBe(1);
    expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('verified binary');
    expect(readdirSync(resources).sort()).toEqual(['pdfium', 'pdfium-win-x64.tgz']);

    seedOrphanBackup(resources, '.pdfium-backup-33333333333333333333333333333333');
    const current = await runSetup(['-SkipIfCurrent']);
    expect(current.code, current.output).toBe(0);
    expect(current.output).toContain('already extracted');
    expect(requests()).toBe(1);
    expect(readdirSync(resources).sort()).toEqual(['pdfium', 'pdfium-win-x64.tgz']);
  });
}, 120_000);

it.each(['pwsh.exe', 'powershell.exe'])('removes a junction named like a stale backup or staging folder without deleting its target (%s)', async host => {
  const archive = packArchive({ 'bin/pdfium.dll': 'verified binary', LICENSE: 'license text' });
  await withPinnedArchiveFixture(archive, async ({ resources, runSetup }) => {
    const targets = scratchFolder('pdf-workstation-pdfium-junction-target-');
    try {
      const sentinels = ['backup', 'staging', 'nested'].map(name => { mkdirSync(join(targets, name)); const file = join(targets, name, 'sentinel.txt'); writeFileSync(file, 'must survive'); return file; });
      mkdirSync(resources, { recursive: true });
      const backupLink = join(resources, '.pdfium-backup-44444444444444444444444444444444');
      const stagingLink = join(resources, '.pdfium-staging-55555555555555555555555555555555');
      const realBackup = join(resources, '.pdfium-backup-66666666666666666666666666666666');
      mkdirSync(realBackup);
      const linked = spawnSync('pwsh.exe', ['-NoProfile', '-NonInteractive', '-Command', `New-Item -ItemType Junction -Path '${backupLink}' -Target '${join(targets, 'backup')}' | Out-Null; New-Item -ItemType Junction -Path '${stagingLink}' -Target '${join(targets, 'staging')}' | Out-Null; New-Item -ItemType Junction -Path '${join(realBackup, 'inner')}' -Target '${join(targets, 'nested')}' | Out-Null`], { encoding: 'utf8' });
      expect(linked.status, linked.stderr + linked.stdout).toBe(0);
      expect(readdirSync(resources).sort()).toEqual(['.pdfium-backup-44444444444444444444444444444444', '.pdfium-backup-66666666666666666666666666666666', '.pdfium-staging-55555555555555555555555555555555']);
      const result = await runSetup([], host);
      expect(result.code, result.output).toBe(0);
      expect(readdirSync(resources).sort()).toEqual(['pdfium', 'pdfium-win-x64.tgz']);
      expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('verified binary');
      for (const sentinel of sentinels) expect(readFileSync(sentinel, 'utf8')).toBe('must survive');
    } finally {
      rmSync(targets, { recursive: true, force: true });
    }
  });
}, 120_000);

it('leaves every file of the previous pdfium folder in place when a file inside it is locked', async () => {
  const archive = packArchive({ 'bin/pdfium.dll': 'verified binary', LICENSE: 'license text' });
  await withPinnedArchiveFixture(archive, async ({ resources, runSetup }) => {
    seedStaleFolder(resources);
    const locked = join(resources, 'pdfium', 'leftover.txt');
    const locker = spawn('pwsh.exe', ['-NoProfile', '-NonInteractive', '-Command', `$h=[IO.File]::Open('${locked.replace(/'/g, "''")}','Open','Read','None'); [Console]::Out.WriteLine('locked'); [Console]::Out.Flush(); [void][Console]::In.ReadLine(); $h.Dispose()`], { windowsHide: true });
    try {
      await new Promise<void>((resolve, reject) => {
        let seen = '';
        locker.stdout.on('data', chunk => { seen += chunk; if (seen.includes('locked')) resolve(); });
        locker.on('error', reject);
        locker.on('close', code => reject(new Error(`locker exited ${code}: ${seen}`)));
      });
      const result = await runSetup();
      expect(result.code, result.output).not.toBe(0);
      // PowerShell wraps a long error over several lines behind "|" gutters, at a point that depends on the folder's path.
      const message = result.output.replace(/\u001b\[[0-9;]*m/g, '').replace(/\s*\|\s*/g, ' ').replace(/\s+/g, ' ');
      expect(message, result.output).toContain('existing pdfium folder was left unchanged');
    } finally {
      locker.stdin.end('\n');
      await new Promise<void>(resolve => { if (locker.exitCode !== null) resolve(); else locker.on('close', () => resolve()); });
    }
    expect(readdirSync(resources).sort()).toEqual(['pdfium', 'pdfium-win-x64.tgz']);
    expect(readdirSync(join(resources, 'pdfium')).sort()).toEqual(['bin', 'leftover.txt']);
    expect(readFileSync(join(resources, 'pdfium', 'bin', 'pdfium.dll'), 'utf8')).toBe('stale unverified binary');
    expect(readFileSync(locked, 'utf8')).toBe('from an older archive');
  });
}, 120_000);

it('keeps PDFium staging and backup folders out of git', () => {
  const ignore = readFileSync('.gitignore', 'utf8').split(/\r?\n/);
  expect(ignore).toContain('src-tauri/resources/.pdfium-staging-*/');
  expect(ignore).toContain('src-tauri/resources/.pdfium-backup-*/');
});

const versionPath = 'resources/pdfium/VERSION';
const argsPath = 'resources/pdfium/args.gn';

it('bundles the exact PDFium version and build configuration beside the binary', () => {
  const config = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
  const resources = config.bundle.resources as string[];
  expect(resources.filter(resource => resource === versionPath)).toEqual([versionPath]);
  expect(resources.filter(resource => resource === argsPath)).toEqual([argsPath]);
  expect(resources).toContain('resources/pdfium/bin/pdfium.dll');

  const version = Object.fromEntries(readFileSync(`src-tauri/${versionPath}`, 'utf8').trim().split(/\r?\n/).map(line => line.split('=')));
  expect(version).toEqual({ MAJOR: '151', MINOR: '0', BUILD: '7881', PATCH: '0' });
  expect(createHash('sha256').update(readFileSync(`src-tauri/${versionPath}`)).digest('hex')).toBe('9ea21b933a52e57cd585f5a543c16155513f8195a158b0526f3a3c50fc3431cd');

  const args = readFileSync(`src-tauri/${argsPath}`, 'utf8').trim().split(/\r?\n/).sort();
  expect(args).toEqual([
    'is_component_build = false',
    'is_debug = false',
    'pdf_enable_v8 = false',
    'pdf_enable_xfa = false',
    'pdf_is_standalone = true',
    'pdf_use_partition_alloc = false',
    'target_cpu = "x64"',
    'target_os = "win"',
    'treat_warnings_as_errors = false',
  ].sort());
  expect(createHash('sha256').update(readFileSync(`src-tauri/${argsPath}`)).digest('hex')).toBe('161bf08999e403b7da9d924c45b7ee7bc8beb3038b08f9e174ba6761dd06a976');
});

it('retains both provenance files when reconstructing pinned PDFium resources', () => {
  const preparation = readFileSync('scripts/prepare-default-draft-pdfium.ps1', 'utf8');
  expect(preparation).toContain("$required=@('LICENSE','VERSION','args.gn','bin/pdfium.dll')");
  expect(preparation).toContain("[IO.File]::Copy((Join-Path $extract 'VERSION'),(Join-Path $destination 'VERSION'))");
  expect(preparation).toContain("[IO.File]::Copy((Join-Path $extract 'args.gn'),(Join-Path $destination 'args.gn'))");
});
