import { describe, expect, it } from 'vitest';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
// @ts-expect-error Node release tooling is intentionally plain JavaScript.
import { bundleFolder, createManifest } from './release-manifest.mjs';
import { SPAWN_HANG_MS } from './test-limits';
describe('release manifest', () => {
  it('uses the canonical repository for updater checks', () => {
    const config = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
    expect(config.plugins.updater.endpoints).toEqual(['https://github.com/Joshua-Beel/PDF-Workstation/releases/latest/download/latest.json']);
  });
  it('points the Windows updater at the exact versioned installer asset', () => {
    const value = createManifest('0.2.0', 'PDF Workstation_0.2.0_x64-setup.exe', ' signed\n', 'Release notes', '2026-09-17T00:00:00Z');
    expect(value.platforms['windows-x86_64']).toEqual({ signature: 'signed', url: 'https://github.com/Joshua-Beel/PDF-Workstation/releases/download/v0.2.0/PDF.Workstation_0.2.0_x64-setup.exe' });
    expect(value.version).toBe('0.2.0');
  });
  it('finds the installer in the given folder, else CARGO_TARGET_DIR, else the default target', () => {
    expect(bundleFolder(undefined, undefined)).toBe('src-tauri/target/release/bundle/nsis');
    expect(bundleFolder(undefined, '')).toBe('src-tauri/target/release/bundle/nsis');
    expect(bundleFolder(undefined, 'E:\\cargo target')).toBe('E:\\cargo target/release/bundle/nsis');
    expect(bundleFolder('staged/nsis', 'E:\\cargo-target')).toBe('staged/nsis');
    for (const bad of ['target', '\\rooted', '//server/share', 'E:relative']) expect(() => bundleFolder(undefined, bad), bad).toThrow('absolute');
  });
  it('has the installer script resolve the same default target and refuse a relative one', () => {
    const check = `$ast=[Management.Automation.Language.Parser]::ParseFile((Resolve-Path ./scripts/build-installer.ps1),[ref]$null,[ref]$null);$node=$ast.Find({param($n)$n-is[Management.Automation.Language.FunctionDefinitionAst]-and$n.Name-ceq'Get-DefaultTargetRoot'},$true);Invoke-Expression $node.Extent.Text
      (Get-DefaultTargetRoot -ProjectRoot (Get-Location).Path -CargoTargetDir $null).Replace((Get-Location).Path,'ROOT').Replace('\\','/')
      Get-DefaultTargetRoot -ProjectRoot 'D:\\repo' -CargoTargetDir 'E:\\cargo target'
      foreach($bad in 'target','\\rooted','E:relative'){try{$null=Get-DefaultTargetRoot -ProjectRoot 'D:\\repo' -CargoTargetDir $bad;"accepted $bad"}catch{'refused'}}`;
    const result = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(check, 'utf16le').toString('base64')], { encoding: 'utf8', timeout: SPAWN_HANG_MS });
    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout.trim().split(/\r?\n/)).toEqual(['ROOT/src-tauri/target', 'E:\\cargo target', 'refused', 'refused', 'refused']);
  });
  it('refuses an unsigned package, wrong architecture, or prerelease', () => {
    expect(() => createManifest('0.2.0', 'app_x64-setup.exe', '', '')).toThrow();
    expect(() => createManifest('0.2.0', 'app_arm64-setup.exe', 'sig', '')).toThrow();
    expect(() => createManifest('0.2.0-beta', 'app_x64-setup.exe', 'sig', '')).toThrow();
  });
});
