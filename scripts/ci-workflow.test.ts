import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { tmpdir } from 'node:os';
import { join, posix } from 'node:path';
import { describe, expect, it } from 'vitest';
import { scratchParent } from './test-scratch';
import { SPAWN_HANG_MS } from './test-limits';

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
      'run: node scripts/vendored-lopdf.mjs',
      'run: npm test -- --pool=threads --maxWorkers=1 --no-file-parallelism',
      'run: npm run build',
      'run: cargo test --locked --manifest-path src-tauri/Cargo.toml --bins --tests\n',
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
    expect(installers.sort()).toEqual(['ci.yml', 'dependency-audit.yml', 'ocr-signed-artifact.yml', 'open-with-installer-check.yml', 'release.yml', 'windows-validation.yml']);
    for (const name of installers) {
      const text = readFileSync(join('.github/workflows', name), 'utf8').replace(/\r\n?/g, '\n');
      expect(text.match(/dtolnay\/rust-toolchain@/g), name).toHaveLength(1);
      expect(text, name).toMatch(/uses: dtolnay\/rust-toolchain@89b12181fb390509a0842a86cc55eeb8eb928c1d #[^\n]*\n        with:\n          toolchain: 1\.100\.1\n/);
      expect(text, name).not.toMatch(/rustup (?:default|update|toolchain install)|toolchain: stable|stable branch head/);
    }
  });
});

const notProbes: string[] = [
  ...under('service::recovery_restart_tests', 'restart_child_a_persists_without_close', 'restart_child_b_keeps_and_undoes', 'restart_child_c_observes_tombstone', 'restart_child_marks_are_placed', 'restart_child_marks_are_restored', 'restart_child_lists_are_edited', 'restart_child_lists_are_restored'),
  // 21 to 61 s, by how busy the disk is, against the app's own time limits: run it by hand after a change to Compare.
  ...under('compare::tests', 'long_saves_and_opens_during_the_last_check_do_not_lose_the_result'),
  ...under('fill_speed_tests', 'time_to_place_marks'),
  ...under('service::fill_service_tests', 'time_of_a_whole_edit_with_signatures'),
  ...under('service::structural_refs_tests', 'timing_move_and_delete_on_a_large_file'),
  ...under('service::tests', 'worker_backlog_probe_measures_close_release_and_live_reply_retention', 'export_controlled_cross_viewer_outputs', 'engine_render_timing_probe'),
  ...under('pdf_helper::tests', 't15_real_files_open_and_render_identically', 't16_helper_performance_budget', 'sm5_t12_idle_probe'),
  ...under('child_job::tests', 'sm5_reap_probe'),
  ...under('pdf_load::tests', 'sm5_load_probe'),
  ...under('xref_resolve::tests', 'xref_probe_real_files'),
  ...under('faithful_load::tests', 'faithful_load_census'),
  ...under('annotations::tests', 'write_interchange_fixtures', 'write_ink_fixture', 'write_shapes_fixture'),
  ...under('annotation_freetext_patch::fixture_tests', 'write_freetext_fixture'),
  ...under('object_numbers_tests', 'object_number_scan_time', 'pdfium_reads_an_object_at_the_ceiling'),
  ...under('structure_guard::tests', 'tag_check_limits_probe', 'tagged_census_real_files'),
  ...under('redaction_job::tests', 'redaction_private_bytes_stay_flat_over_98_and_1500_pages'),
  ...under('redaction_text::tests', 'release_gate_what_is_under_a_mark_changes_nothing_with_the_real_engine', 'a_partly_covered_word_leaves_no_piece_and_no_guess_and_is_listed', 'a_partly_covered_word_with_widely_spaced_letters_leaves_no_piece'),
  ...under('redaction_text::tests::covers', 'no_piece_is_kept_at_any_size', 'no_piece_is_kept_on_single_spaced_lines', 'no_piece_is_kept_with_any_space_between_the_letters', 'no_piece_is_kept_on_tilted_scans', 'no_piece_is_kept_in_tables', 'no_piece_is_kept_of_sideways_text', 'no_piece_is_kept_on_a_tilted_page_with_a_second_large_box', 'no_piece_is_kept_on_tilted_scans_with_dark_edges', 'no_piece_is_kept_of_short_tilted_lines_under_a_level_header', 'no_piece_is_kept_between_a_level_header_and_tilted_lines', 'no_piece_is_kept_where_the_tilt_is_hard_to_tell', 'no_piece_is_kept_where_no_line_near_the_box_can_be_measured', 'no_piece_is_kept_on_random_pages', 'the_same_box_on_every_page_leaves_no_piece_in_the_finished_copy'),
  ...under('annotations::qpdf_check::tests', 'qpdf_reads_the_interchange_fixtures_when_provided'),
  ...under('comments::tests', 'write_dialog_annotation_fixture'),
  ...under('comments::lockdown_tests', 'annotation_census_real_files', 'ink_points_per_file_census_real_files', 'ink_highlight_render_comparison_real_files'),
  ...under('form_shell::tests', 'form_shell_census_real_files'),
  ...under('unused_pictures::tests', 'kept_pages_of_real_files_render_the_same'),
  ...under('forms::hardening', 'forms_hardening_probe_measures_scale', 'forms_hardening_probe_writes_load_fixtures', 'forms_hardening_probe_parses_one_file'),
  ...under('recovery_owner::tests', 'owner_child_holds_a_claim'),
  ...under('recovery_store::process_tests', 'store_process_child'),
  ...under('searchable_ocr_job::tests', 'real_engine_creates_searchable_copies_that_pdfium_extracts', 'scan_pages_save_through_the_searchable_copy_path'),
  ...under('searchable_append::tests', 'real_files_keep_every_pixel'),
  ...under('searchable_keep_job::tests', 'memory_of_a_job_over_a_large_document'),
  ...under('large_ocr_job::tests', 'private_bytes_stay_flat_on_a_large_job'),
  ...under('large_ocr_commands::tests', 'real_engine_large_job_publishes_a_searchable_copy'),
  ...under('ocr_process::tests', 'verified_engine_recognizes_the_owned_known_text_fixture', 'verified_engine_accepts_a_deterministic_near_input_cap_page'),
  ...under('ocr_preprocess::tests', 'real_engine_reads_a_skewed_low_contrast_page_better_after_preprocessing', 'accuracy_corpus_through_the_app_path'),
  ...under('ocr::tests', 'retained_engine_recognizes_the_tagged_current_worker_snapshot', 'retained_engine_result_rechecks_stale_and_closed_documents', 'retained_engine_cancellation_and_aborted_coordinator_release_every_resource'),
  ...under('ocr_commands::tests', 'retained_command_recognizes_exact_owned_page_and_preserves_source', 'retained_command_stale_and_closed_results_are_terminal_and_release_registry', 'retained_command_drop_and_window_cancel_hold_busy_until_child_cleanup', 'retained_runtime_missing_tampered_and_reparse_resources_are_unavailable_without_path_disclosure'),
  ...under('tests/dialog_fixtures', 'write_dialog_fixtures'),
  ...under('tests/searchable_pdfium', 'engine_tsv_pages_get_an_extractable_text_layer'),
  ...under('viewer_perf', 'viewer_perf_service', 'viewer_perf_stages', 'viewer_perf_split', 'viewer_perf_open_memory', 'viewer_perf_fast_scroll'),
];

function under(module: string, ...names: string[]): string[] {
  return names.map((name) => `${module}::${name}`);
}

describe('ignored PDFium probes run one at a time (SM0 2026-12-06)', () => {
  const helper = readFileSync('scripts/run-ignored-probes.ps1', 'utf8').replace(/\r\n?/g, '\n');
  const listed = listedProbes();

  it('lists the recovery, shape, drawing and unwired probes, each a full test path, once', () => {
    expect(listed.length).toBe(47);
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

  it('lists exactly the source probes that must run alone, plus the four multi-process parents, at their real module paths', () => {
    const found = ignoredTests(readIfPresent);
    const alone = found.filter((test) => test.reason.includes(aloneReason));
    expect(alone.length).toBeGreaterThanOrEqual(15);
    const written = rustFiles('src-tauri/src').map((path) => readFileSync(path, 'utf8')).join('\n').replace(/\\\r?\n\s*/g, '');
    expect(alone.length, 'every written reason must belong to a test that the module walk reaches').toBe(written.split(aloneReason).length - 1);
    expect(compareWithList(found)).toEqual({ missing: [], extra: [] });

    const moved = 'recovery_store::tests::cross_process_lock_serializes_admission_and_generations';
    const real = 'recovery_store::process_tests::cross_process_lock_serializes_admission_and_generations';
    expect(listed).toContain(real);
    expect(compareWithList(found, listed.map((path) => (path === real ? moved : path)))).toEqual({ missing: [real], extra: [moved] });
    expect(compareWithList([...found, { path: 'service::tests::a_future_probe_nobody_listed', reason: aloneReason }])).toEqual({ missing: ['service::tests::a_future_probe_nobody_listed'], extra: [] });
  });

  it('classifies every ignored test in the source, so a bare or reworded one cannot slip past', () => {
    const found = [...ignoredTests(readIfPresent), ...integrationIgnoredTests()];
    const sources = [...rustFiles('src-tauri/src'), ...rustFiles('src-tauri/tests'), 'src-tauri/build.rs', 'src-tauri/ocr_build.rs'];
    const attributes = sources.reduce((total, path) => total + ignoreAttributes(readFileSync(path, 'utf8')), 0);
    expect(found.length, 'every ignore attribute must belong to a test that the module walk reaches').toBe(attributes);
    expect(classify(found), 'add a new ignored test to run-ignored-probes.ps1, or to notProbes if that script must not run it').toEqual({ unclassified: [], stale: [] });
    for (const reason of ['', '<not a string literal>', 'must run  alone because PDFium binding is process-global']) {
      expect(classify([...found, { path: 'service::tests::a_new_one', reason }])).toEqual({ unclassified: ['service::tests::a_new_one'], stale: [] });
    }
    expect(classify(found.slice(1)).stale).toEqual(listed.includes(found[0].path) ? [] : [found[0].path]);
  });

  it('reads edge forms of an ignored test and resolves its module path', () => {
    const ignore = `#[ignore = "x ${aloneReason}"]`;
    const files: Record<string, string> = {
      'src-tauri/src/main.rs': 'mod service;\n#[cfg(test)]\npub(crate) mod folder;\n',
      'src-tauri/src/service.rs': [
        '#[path = "elsewhere.rs"]',
        'mod renamed;',
        'mod tests {',
        `  // ${ignore} fn in_a_line_comment() {}`,
        `  /* /* nested */ ${ignore} fn in_a_block_comment() {} */`,
        `  const TEXT: &str = r#"${ignore} fn in_a_string() {}"#;`,
        "  fn braces<'a>(_: &'a str) { let _ = ('{', '}', '\\'', \"}\"); }",
        `  #[test] ${ignore}`,
        '  /// A doc comment between the attribute and the function.',
        '  fn documented() {}',
        `  ${ignore} async fn asynchronous() {}`,
        `  ${ignore} pub(crate) unsafe fn not_safe() {}`,
        `  ${ignore} #[should_panic(expected = "]")] #[allow(unused)] fn bracketed() {}`,
        '  #[ignore = "uses a worker and must run alone because PDFium \\',
        '              binding is process-global"]',
        '  fn continued() {}',
        '  #[ignore] fn bare() {}',
        '  #[ignore = concat!("must run alone ", "because")] fn assembled() {}',
        '  #[cfg_attr(windows, cfg_attr(debug_assertions, ignore))] fn conditional() {}',
        '}',
        `${ignore} fn after_the_module() {}`,
      ].join('\n'),
      'src-tauri/src/elsewhere.rs': `${ignore} fn through_a_path_attribute() {}`,
      'src-tauri/src/folder/mod.rs': 'mod child;',
      'src-tauri/src/folder/child.rs': `mod inner { ${ignore} fn nested() {} }`,
    };
    const found = ignoredTests((path) => files[path]);
    expect(found.filter((test) => test.reason.includes(aloneReason)).map((test) => test.path)).toEqual([
      'service::renamed::through_a_path_attribute',
      'service::tests::documented',
      'service::tests::asynchronous',
      'service::tests::not_safe',
      'service::tests::bracketed',
      'service::tests::continued',
      'service::after_the_module',
      'folder::child::inner::nested',
    ]);
    expect(found.filter((test) => test.reason === '').map((test) => test.path)).toEqual(['service::tests::bare', 'service::tests::conditional']);
    expect(found.filter((test) => test.reason === '<not a string literal>').map((test) => test.path)).toEqual(['service::tests::assembled']);
    expect(ignoreAttributes(files['src-tauri/src/service.rs'])).toBe(9);
  });

  it('keeps local scratch off drive C: when the checkout is on another drive', () => {
    const windows = 'C:\\WINDOWS\\temp';
    expect(scratchParent({}, windows, 'E:\\work\\repo')).toBe(join('E:\\work\\repo', 'node_modules', '.cache'));
    expect(scratchParent({}, 'c:\\users\\someone\\temp', 'E:\\work\\repo')).toBe(join('E:\\work\\repo', 'node_modules', '.cache'));
    expect(scratchParent({}, 'E:\\work\\tmp', 'E:\\work\\repo')).toBe('E:\\work\\tmp');
    expect(scratchParent({}, windows, 'C:\\src\\repo')).toBe(windows);
    expect(scratchParent({ CI: 'true' }, windows, 'D:\\a\\repo')).toBe(windows);
  });

  it('accepts only one exact passing receipt with exit 0 from a fake cargo', () => {
    const root = join(scratchParent(process.env, tmpdir(), process.cwd()), `pdf-workstation-ignored-probes-${randomUUID()}`);
    mkdirSync(root, { recursive: true });
    const probe = 'service::tests::unreadable_recovery_opens_view_only_and_refuses_every_edit';
    const fake = (name: string, footer: string, code: number) => {
      const path = join(root, `${name}.cmd`);
      writeFileSync(path, `@echo off\r\necho ${footer}\r\nexit /b ${code}\r\n`, 'utf8');
      return path;
    };
    const run = (cargo: string, only: string) => {
      const result = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-File', 'scripts/run-ignored-probes.ps1', '-CargoPath', cargo, '-Only', only], { encoding: 'utf8', timeout: SPAWN_HANG_MS });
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
  });
});

const aloneReason = 'must run alone because PDFium binding is process-global';
const multiProcessParents = ['restart_recovery_survives_fresh_workers', 'marks_survive_a_process_that_ends_without_closing', 'bookmarks_and_labels_survive_a_process_that_ends_without_closing', 'cross_process_lock_serializes_admission_and_generations'];

type Token = { kind: 'word' | 'string' | 'punct'; text: string };
type IgnoredTest = { path: string; reason: string };

function rustTokens(source: string): Token[] {
  const pattern = /(?<space>\s+|\/\/[^\n]*)|(?<block>\/\*)|[bc]?r(?<hashes>#*)"(?<raw>[\s\S]*?)"\k<hashes>|[bc]?"(?<string>(?:\\[\s\S]|[^"\\])*)"|(?<char>b?'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^'\\\n])')|(?<word>(?:r#)?[\p{L}\p{N}_]+)|(?<punct>[\s\S])/uy;
  const tokens: Token[] = [];
  for (let match = pattern.exec(source); match; match = pattern.exec(source)) {
    const { block, raw, string, word, punct } = match.groups!;
    if (block) {
      const delimiter = /\/\*|\*\//g;
      delimiter.lastIndex = pattern.lastIndex;
      for (let depth = 1; depth > 0;) {
        const next = delimiter.exec(source);
        if (!next) throw new Error('Unterminated block comment');
        depth += next[0] === '/*' ? 1 : -1;
      }
      pattern.lastIndex = delimiter.lastIndex;
    } else if (raw !== undefined) tokens.push({ kind: 'string', text: raw });
    else if (string !== undefined) tokens.push({ kind: 'string', text: string.replace(/\\\r?\n\s*/g, '') });
    else if (word) tokens.push({ kind: 'word', text: word });
    else if (punct) tokens.push({ kind: 'punct', text: punct });
  }
  return tokens;
}

function ignoreIndex(attribute: Token[]): number {
  const index = attribute.findIndex((token) => token.kind === 'word' && token.text === 'ignore');
  return index === 0 || (index > 0 && attribute[0].text === 'cfg_attr') ? index : -1;
}

function ignoreAttributes(source: string): number {
  const tokens = rustTokens(source);
  let count = 0;
  for (let index = 0; index < tokens.length; index += 1) {
    if (tokens[index].kind !== 'punct' || tokens[index].text !== '#') continue;
    let end = tokens[index + 1]?.text === '!' ? index + 2 : index + 1;
    if (tokens[end]?.text !== '[') continue;
    const start = end + 1;
    for (let open = 0; end < tokens.length; end += 1) {
      if (tokens[end].kind !== 'punct') continue;
      if (tokens[end].text === '[') open += 1;
      else if (tokens[end].text === ']' && --open === 0) break;
    }
    if (ignoreIndex(tokens.slice(start, end)) >= 0) count += 1;
  }
  return count;
}

function classify(found: IgnoredTest[], list = listedProbes()) {
  const known = [...list, ...notProbes];
  const paths = found.map((test) => test.path);
  return {
    unclassified: paths.filter((path) => !known.includes(path)).sort(),
    stale: notProbes.filter((path) => !paths.includes(path) || list.includes(path)).sort(),
  };
}

function ignoredTests(read: (path: string) => string | undefined, file = 'src-tauri/src/main.rs', modules: string[] = [], ownsFolder = true): IgnoredTest[] {
  const source = read(file);
  if (source === undefined) throw new Error(`Module file not found: ${file}`);
  const tokens = rustTokens(source);
  const found: IgnoredTest[] = [];
  const inline: { name: string; depth: number }[] = [];
  const is = (index: number, text: string) => tokens[index]?.kind === 'punct' && tokens[index].text === text;
  let depth = 0;
  let reason: string | undefined;
  let pathAttribute: string | undefined;
  for (let index = 0; index < tokens.length; index += 1) {
    const { kind, text } = tokens[index];
    const bracket = is(index + 1, '!') ? index + 2 : index + 1;
    if (kind === 'punct' && text === '#' && is(bracket, '[')) {
      let end = bracket;
      for (let open = 0; end < tokens.length; end += 1) {
        if (is(end, '[')) open += 1;
        else if (is(end, ']') && --open === 0) break;
      }
      const attribute = tokens.slice(bracket + 1, end);
      const ignore = ignoreIndex(attribute);
      if (ignore >= 0) {
        const value = attribute[ignore + 2];
        reason = attribute[ignore + 1]?.text !== '=' ? '' : value?.kind === 'string' ? value.text : '<not a string literal>';
      }
      if (attribute[0]?.text === 'path' && attribute[1]?.text === '=') pathAttribute = attribute[2].text;
      index = end;
      continue;
    }
    if (kind === 'word' && ['pub', 'async', 'unsafe', 'const', 'extern'].includes(text)) {
      if (text === 'pub' && is(index + 1, '(')) while (index < tokens.length && !is(index, ')')) index += 1;
      if (text === 'extern' && tokens[index + 1]?.kind === 'string') index += 1;
      continue;
    }
    const name = tokens[index + 1];
    const names = [...modules, ...inline.map((module) => module.name)];
    if (kind === 'word' && text === 'fn' && name?.kind === 'word' && reason !== undefined) {
      found.push({ path: [...names, name.text].join('::'), reason });
    } else if (kind === 'word' && text === 'mod' && name?.kind === 'word' && is(index + 2, '{')) {
      inline.push({ name: name.text, depth });
    } else if (kind === 'word' && text === 'mod' && name?.kind === 'word' && is(index + 2, ';')) {
      const folder = posix.dirname(file);
      const owned = posix.join(ownsFolder ? folder : posix.join(folder, posix.basename(file, '.rs')), ...inline.map((module) => module.name));
      const flat = posix.join(owned, `${name.text}.rs`);
      const [child, childOwnsFolder] = pathAttribute !== undefined ? [posix.join(inline.length ? owned : folder, pathAttribute), true]
        : read(flat) !== undefined ? [flat, false] : [posix.join(owned, name.text, 'mod.rs'), true];
      found.push(...ignoredTests(read, child, [...names, name.text], childOwnsFolder));
    } else if (kind === 'punct' && text === '{') {
      depth += 1;
    } else if (kind === 'punct' && text === '}') {
      depth -= 1;
      if (inline.at(-1)?.depth === depth) inline.pop();
    }
    reason = undefined;
    pathAttribute = undefined;
  }
  return found;
}

function integrationIgnoredTests(): IgnoredTest[] {
  return readdirSync('src-tauri/tests').filter((name) => name.endsWith('.rs')).flatMap((name) => {
    const root = `src-tauri/tests/${name}`;
    return ignoredTests((path) => (path === root ? readFileSync(path, 'utf8') : ''), root, [`tests/${name.slice(0, -3)}`]);
  });
}

function readIfPresent(path: string): string | undefined {
  return existsSync(path) ? readFileSync(path, 'utf8') : undefined;
}

function rustFiles(folder: string): string[] {
  return readdirSync(folder, { withFileTypes: true }).flatMap((entry) => {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    return entry.name.endsWith('.rs') ? [path] : [];
  });
}

function compareWithList(found: IgnoredTest[], list = listedProbes()) {
  const expected = found
    .filter((test) => test.reason.includes(aloneReason) || multiProcessParents.includes(test.path.split('::').pop()!))
    .map((test) => test.path);
  return {
    missing: expected.filter((path) => !list.includes(path)).sort(),
    extra: list.filter((path) => !expected.includes(path)).sort(),
  };
}

function listedProbes(): string[] {
  const helper = readFileSync('scripts/run-ignored-probes.ps1', 'utf8').replace(/\r\n?/g, '\n');
  return [...helper.matchAll(/^  '([A-Za-z_:0-9]+)',?$/gm)].map((match) => match[1]);
}
