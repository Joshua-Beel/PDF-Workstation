import { mkdirSync, readFileSync, rmSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { packageSource } from './dependency-notices.mjs';
import { base, differences, lopdfPackages, patchedCrate } from './vendored-lopdf.mjs';
import { testRunRoot } from './vitest-run-root';

it('reports every file that differs from the crate plus the patch', () => {
  const files = (entries: Record<string, string>) => new Map(Object.entries(entries).map(([name, text]) => [name, Buffer.from(text)]));
  expect(differences(files({ a: '1', b: '2' }), files({ a: '1', b: '2' }))).toEqual([]);
  expect(differences(files({ a: '1', b: '2' }), files({ a: '1\r', c: '3' }))).toEqual(['differs: a', 'missing: b', 'not in the crate or the patch: c']);
});

it('counts each lopdf in the application once', () => {
  expect(lopdfPackages('app v1\nlopdf v0.45.0 (E:\\app\\vendor\\lopdf)\nlopdf v0.45.0 (E:\\app\\vendor\\lopdf) (*)\nlopdf-extra v1\n')).toEqual(['lopdf v0.45.0 (E:\\app\\vendor\\lopdf)']);
  expect(lopdfPackages('lopdf v0.45.0\nlopdf v0.45.0 (E:\\app\\vendor\\lopdf)')).toHaveLength(2);
});

it('refuses an archive with another hash', () => {
  const work = join(testRunRoot(), `vendored-lopdf-${randomUUID()}`);
  mkdirSync(work, { recursive: true });
  try { expect(() => patchedCrate(Buffer.from('not the crate'), Buffer.from(''), work)).toThrow('recorded hash'); } finally { rmSync(work, { recursive: true, force: true }); }
});

it('builds the application from the changed copy and keeps the published one for tests only', () => {
  const manifest = `\n${readFileSync('src-tauri/Cargo.toml', 'utf8').replace(/\r\n/g, '\n')}`;
  const section = (name: string) => manifest.split(`\n[${name}]\n`)[1]?.split(/\n\[/)[0] ?? '';
  const [normal, development] = [section('dependencies'), section('dev-dependencies')];
  expect(normal).toContain(`lopdf = { path = "vendor/lopdf", version = "=${base.version}" }`);
  expect(normal).not.toContain('lopdf-upstream');
  expect(development).toContain(`lopdf-upstream = { package = "lopdf", version = "=${base.version}" }`);
  expect(readFileSync('.github/workflows/ci.yml', 'utf8')).toContain('run: node scripts/vendored-lopdf.mjs');
});

it('names the source of the changed copy in the notices, and refuses an unknown package without one', () => {
  const pkg = (name: string, folder: string) => ({ name, version: base.version, source: null, manifest_path: join(process.cwd(), folder, 'Cargo.toml') });
  expect(packageSource('.', pkg('lopdf', 'src-tauri/vendor/lopdf')).modified).toContain('Modified by PDF Workstation');
  expect(() => packageSource('.', pkg('lopdf', 'elsewhere'))).toThrow('without a recorded source');
  expect(() => packageSource('.', pkg('other', 'src-tauri/vendor/lopdf'))).toThrow('without a recorded source');
  const notices = readFileSync('src-tauri/resources/third-party-licenses/THIRD-PARTY-NOTICES.txt', 'utf8').replace(/\r\n/g, '\n');
  expect(notices).toContain('Source: https://static.crates.io/crates/lopdf/lopdf-0.45.0.crate\nModified by PDF Workstation.');
  expect(notices).not.toContain('Source: UNKNOWN');
});
