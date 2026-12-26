param([string]$CargoPath = 'cargo', [string[]]$Only = @())
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$manifest = 'src-tauri/Cargo.toml'

$probes = @(
  'service::tests::open_refuses_past_the_document_cap_and_non_files_without_loading_anything',
  'service::tests::acknowledged_edits_are_verified_and_undo_to_clean_publishes_tombstone',
  'service::tests::journal_failure_and_external_source_change_roll_back_exact_session',
  'service::tests::explicit_discard_is_idempotent_and_resolves_post_publish_lock',
  'service::tests::normal_open_offers_active_recovery_and_explicit_choices_are_monotonic',
  'service::tests::keep_recovered_edits_never_serves_a_render_cached_during_the_offer',
  'service::tests::unreadable_recovery_opens_view_only_and_refuses_every_edit',
  'service::tests::a_file_over_the_limits_still_gives_back_its_recovered_edits',
  'service::tests::unwired_version_4_content_refuses_restore_and_keeps_the_record',
  'service::tests::a_released_record_without_the_saved_notes_is_kept_and_can_be_set_aside',
  'service::tests::drawing_only_record_restores_and_renders_as_the_saved_drawing',
  'service::tests::drawings_are_created_and_deleted_durably_and_roll_back_when_the_journal_fails',
  'service::tests::shapes_are_edited_durably_and_roll_back_when_the_journal_fails',
  'service::tests::text_boxes_are_edited_durably_and_restore_to_the_same_render',
  'service::tests::every_shape_command_refuses_on_each_document_level_refusal',
  'service::tests::a_stale_shape_patch_record_refuses_keep_and_restore_and_stays_on_offer',
  'service::tests::drawings_move_and_restyle_durably_and_restore_to_the_same_render',
  'service::tests::a_saved_drawing_reopens_as_the_apps_own_and_can_be_deleted',
  'service::tests::recovery_checkpoint_ack_is_durable_and_explicit_restore_replays_exact_state',
  'service::recovery_restart_tests::restart_recovery_survives_fresh_workers',
  'service::recovery_restart_tests::marks_survive_a_process_that_ends_without_closing',
  'service::recovery_restart_tests::bookmarks_and_labels_survive_a_process_that_ends_without_closing',
  'service::recovery_lists_service_tests::bookmark_and_label_edits_have_the_life_of_a_page_edit',
  'service::recovery_lists_service_tests::a_change_too_large_to_record_changes_nothing_and_leaves_a_way_out',
  'service::recovery_lists_service_tests::a_failed_write_takes_the_edit_back_and_an_unconfirmed_one_locks_the_tab',
  'service::recovery_lists_service_tests::marks_bookmarks_and_labels_are_recovered_together',
  'service::recovery_lists_service_tests::a_restored_edit_undone_once_finishes_the_record',
  'service::recovery_lists_service_tests::a_discard_that_finds_no_record_leaves_the_tab_marked',
  'service::recovery_lists_service_tests::a_file_over_the_limits_still_gives_back_its_bookmark_and_label_edits',
  'service::recovery_tab_tests::a_second_tab_is_never_offered_the_live_record_of_the_first',
  'service::recovery_tab_tests::a_record_another_app_owns_is_not_offered_replaced_or_set_aside',
  'service::recovery_tab_tests::a_moved_or_changed_source_can_be_copied_undone_discarded_and_closed',
  'service::recovery_tab_tests::recovery_data_that_cannot_be_offered_is_explained_and_the_pdf_still_opens',
  'service::recovery_tab_tests::a_tab_left_open_after_its_discard_keeps_its_pdf_and_can_always_be_discarded',
  'service::recovery_tab_tests::refused_recovery_data_is_blocked_or_set_aside_only_when_nobody_else_owns_it',
  'service::recovery_tab_tests::too_little_memory_to_check_a_record_neither_offers_nor_condemns_it',
  'service::recovery_tab_tests::without_the_lifetime_lock_pdfs_open_and_edits_wait_until_it_is_held',
  'service::recovery_tab_tests::a_later_try_for_the_lifetime_lock_prunes_nothing_and_no_one_prunes_beside_it',
  'service::recovery_tab_tests::a_view_only_pdf_keeps_its_stored_edits_and_can_be_viewed_and_closed',
  'service::fill_service_tests::nothing_readable_of_a_signature_is_left_after_save_undo_discard_close_or_a_failure',
  'service::fill_service_tests::marks_and_text_boxes_are_recovered_together_after_every_edit',
  'service::fill_service_tests::marks_and_deletions_of_saved_items_are_recovered_together',
  'service::fill_service_tests::marks_that_cannot_be_decrypted_open_the_pdf_view_only_with_a_notice',
  'service::fill_service_tests::marks_are_placed_changed_and_checked_through_the_commands',
  'service::fill_service_tests::protected_and_signed_files_refuse_marks_through_the_command',
  'service::fill_service_tests::every_other_command_shows_the_marks_or_refuses',
  'recovery_store::process_tests::cross_process_lock_serializes_admission_and_generations'
)

if (@($probes | Select-Object -Unique).Count -ne $probes.Count) { throw 'The ignored-probe list has a duplicate entry.' }
if ($Only.Count -gt 0) {
  foreach ($name in $Only) { if ($probes -cnotcontains $name) { throw "Not a listed ignored probe: $name" } }
  $probes = @($Only)
}

$failed = @()
foreach ($name in $probes) {
  $started = [Diagnostics.Stopwatch]::StartNew()
  $arguments = @('test', '--locked', '--manifest-path', $manifest, '--bins', $name, '--', '--ignored', '--exact', '--test-threads=1')
  $output = @(& $CargoPath @arguments 2>&1 | ForEach-Object { "$_" })
  $status = $LASTEXITCODE
  $text = $output -join "`n"
  if ([Text.Encoding]::UTF8.GetByteCount($text) -gt 65536) { $output = @($output | Select-Object -Last 200) }
  $output | Write-Output
  $footers = @($output | Where-Object { $_ -match '^test result: ok\. 1 passed; 0 failed; 0 ignored;' })
  if ($status -ne 0) { $failed += "$name (exit $status)" }
  elseif ($footers.Count -ne 1) { $failed += "$name (did not run exactly one test)" }
  Write-Output ('IGNORED_PROBE {0} {1:N1}s {2}' -f $(if ($status -eq 0 -and $footers.Count -eq 1) { 'ok' } else { 'FAILED' }), $started.Elapsed.TotalSeconds, $name)
}
if ($failed.Count -gt 0) { throw ("{0} of {1} ignored probe(s) failed: {2}" -f $failed.Count, $probes.Count, ($failed -join '; ')) }
Write-Output ('All {0} ignored probes passed, each alone.' -f $probes.Count)
