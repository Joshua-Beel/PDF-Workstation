// Checks the changed copy of lopdf in src-tauri/vendor/lopdf: it must be the published crate plus lopdf.patch,
// byte for byte, and the only lopdf in the application. See src-tauri/vendor/README.md.
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { archiveFiles, offlineCargoMetadata } from './mpl-source-archives.mjs';

export const base = { name: 'lopdf', version: '0.45.0', sha256: 'bfffda0fe1ab0157e1a13c14bebd3f28671f2fccb7922f0722ec53926e6922d3' };
const vendorFolder = 'src-tauri/vendor/lopdf';
const patchFile = 'src-tauri/vendor/lopdf.patch';

function folderFiles(folder) {
  const files = new Map();
  const visit = current => {
    for (const entry of readdirSync(current, { withFileTypes: true })) {
      const path = join(current, entry.name);
      if (entry.isDirectory()) visit(path);
      else if (entry.isFile()) files.set(relative(folder, path).replaceAll('\\', '/'), readFileSync(path));
      else throw new Error(`Not a regular file: ${path}`);
    }
  };
  visit(folder);
  return files;
}

/** The published crate, checked against `base.sha256`, with `patch` applied. */
export function patchedCrate(crate, patch, work) {
  if (createHash('sha256').update(crate).digest('hex') !== base.sha256) throw new Error(`The cached ${base.name} ${base.version} archive does not match its recorded hash.`);
  const folder = join(work, 'lopdf');
  for (const [name, content] of archiveFiles(crate)) {
    const path = join(folder, name.slice(`${base.name}-${base.version}/`.length));
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, content);
  }
  const patchPath = join(work, 'lopdf.patch');
  writeFileSync(patchPath, patch);
  const result = spawnSync('git', ['-c', 'core.autocrlf=false', '-c', 'core.safecrlf=false', 'apply', '--whitespace=nowarn', '-p1', patchPath], { cwd: folder, encoding: 'utf8', windowsHide: true, env: { ...process.env, GIT_CEILING_DIRECTORIES: work, GIT_DIR: join(work, 'no-repository') } });
  if (result.error || result.status !== 0) throw new Error(`The patch does not apply to ${base.name} ${base.version}: ${result.error?.message ?? result.stderr}`);
  return folderFiles(folder);
}

export function differences(expected, actual) {
  const names = [...new Set([...expected.keys(), ...actual.keys()])].sort();
  return names.flatMap(name => !actual.has(name) ? [`missing: ${name}`] : !expected.has(name) ? [`not in the crate or the patch: ${name}`] : expected.get(name).equals(actual.get(name)) ? [] : [`differs: ${name}`]);
}

/** Every lopdf line of `cargo tree --prefix none --format "{p}"`, once each. */
export function lopdfPackages(tree) {
  return [...new Set(tree.split(/\r?\n/).map(line => line.replace(/ \(\*\)$/, '').trim()).filter(line => /^lopdf v/.test(line)))];
}

export function check(root) {
  const published = offlineCargoMetadata(root).packages.find(pkg => pkg.name === base.name && pkg.version === base.version && pkg.source?.startsWith('registry+'));
  if (!published) throw new Error(`Cargo has no registry copy of ${base.name} ${base.version} to compare with.`);
  const source = dirname(published.manifest_path), registry = dirname(source);
  const crate = join(dirname(dirname(registry)), 'cache', basename(registry), `${base.name}-${base.version}.crate`);
  if (!existsSync(crate)) throw new Error(`The published archive is not in Cargo's cache: ${crate}. Run cargo fetch --locked first.`);
  const work = mkdtempSync(join(tmpdir(), 'vendored-lopdf-'));
  try {
    const found = differences(patchedCrate(readFileSync(crate), readFileSync(join(root, patchFile)), work), folderFiles(join(root, vendorFolder)));
    if (found.length) throw new Error(`${vendorFolder} is not the published crate plus ${patchFile}:\n${found.join('\n')}`);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
  const cargo = process.env.CARGO ?? join(homedir(), '.cargo', 'bin', process.platform === 'win32' ? 'cargo.exe' : 'cargo');
  const tree = spawnSync(cargo, ['tree', '--offline', '--locked', '-e', 'normal', '--target', 'x86_64-pc-windows-msvc', '--prefix', 'none', '--format', '{p}', '--manifest-path', 'src-tauri/Cargo.toml'], { cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024, windowsHide: true });
  if (tree.error || tree.status !== 0) throw new Error(`cargo tree failed: ${tree.error?.message ?? tree.stderr}`);
  const packages = lopdfPackages(tree.stdout);
  const wanted = resolve(root, vendorFolder).replaceAll('\\', '/').toLowerCase();
  if (packages.length !== 1 || !packages[0].replaceAll('\\', '/').toLowerCase().endsWith(`(${wanted})`)) throw new Error(`The application must contain one lopdf, from ${vendorFolder}. Found: ${packages.join(', ') || 'none'}`);
  console.log(`Verified: ${vendorFolder} is ${base.name} ${base.version} plus ${patchFile}, and is the only lopdf in the application.`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) check(resolve(dirname(fileURLToPath(import.meta.url)), '..'));
