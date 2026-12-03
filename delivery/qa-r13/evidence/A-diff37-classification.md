# 37 条差额逐条归类

## 属性级 cfg 门控：#[cfg(unix)] — 12 条

- `src\modules\codebuddy_cli\tests\fixtures.rs:168` `unreadable_sessions_dir_is_reported_as_no_session`
- `src\modules\error_log.rs:252` `error_log_silently_degrades_when_the_target_is_read_only`
- `src\modules\rate_limit_hook\tests\install.rs:151` `generated_script_appends_the_payload_and_returns_empty_object`
- `src\modules\rate_limit_hook\tests\install.rs:196` `install_is_idempotent_for_awkward_paths_and_the_script_writes_events`
- `src\modules\session\tests\copy.rs:120` `cleanup_protects_business_success_when_transaction_path_is_symlinked`
- `src\modules\session\tests\copy.rs:607` `link_commit_failure_keeps_pending_then_recovers_with_same_uuid`
- `src\modules\session\tests\copy.rs:667` `body_write_failure_reports_error_without_db_row`
- `src\modules\session\tests\exec.rs:603` `sync_body_write_failure_keeps_pending_then_recovers`
- `src\modules\session_backup\tests\backup.rs:247` `symlinked_transaction_dir_is_preserved`
- `src\modules\session_backup\tests\backup.rs:268` `permission_failure_keeps_record_for_retry`
- `src\modules\session_backup\tests\cleanup.rs:185` `ancestor_symlink_under_store_root_is_rejected`
- `src\modules\session_link\tests\link_store.rs:64` `store_permission_denied_is_unavailable`

## 属性级 cfg 门控：#[cfg(not(any(target_os = "macos", target_os = "windows")))] — 3 条

- `src\modules\codebuddy_cn_ide\tests\switch.rs:151` `linux_exec_program_drops_field_codes_and_env_prefix`
- `src\modules\codebuddy_cn_ide\tests\switch.rs:168` `linux_desktop_entry_resolves_cn_and_skips_lookalikes`
- `src\modules\codebuddy_cn_ide\tests\switch.rs:220` `linux_finds_installed_cn_executable_from_desktop_entry`

## 属性级 cfg 门控：#[cfg(target_os = "macos")] — 14 条

- `src\modules\codebuddy_cn_ide\tests\switch.rs:244` `macos_cn_pattern_fallback_does_not_match_international_codebuddy`
- `src\modules\codebuddy_cn_ide\tests\switch.rs:274` `macos_cn_ps_filter_excludes_self_and_international`
- `src\modules\codebuddy_ide\tests\switch.rs:127` `macos_ide_pattern_fallback_does_not_match_international_codebuddy`
- `src\modules\codebuddy_ide\tests\switch.rs:158` `macos_ide_ps_filter_excludes_self_and_cn`
- `src\modules\process\macos.rs:501` `macos_parse_ps_row_extracts_pid_and_args`
- `src\modules\process\macos.rs:521` `macos_pattern_fallback_selection`
- `src\modules\process\macos.rs:563` `macos_patterns_never_cross_match`
- `src\modules\process\macos.rs:606` `macos_ps_filter_matches_case_sensitively_and_excludes_self`
- `src\modules\process\macos.rs:627` `macos_bundle_filter_keeps_bundle_daemons_and_drops_self`
- `src\modules\process\macos.rs:646` `macos_extract_app_bundle_from_args`
- `src\modules\process\macos.rs:663` `macos_app_bundle_candidates_order`
- `src\modules\process\macos.rs:693` `macos_is_app_bundle_requires_dir_with_info_plist`
- `src\modules\vscode_ext\tests\switch.rs:212` `macos_code_bundle_is_recovered_from_main_args`
- `src\modules\vscode_ext\tests\switch.rs:238` `macos_code_main_patterns_match_code_not_variants`

## 父模块声明处 cfg 门控（属性本身无 cfg） — 1 条

- `src\modules\linux_keyring.rs:115` `missing_application_returns_none`

## 属性级 cfg 门控：#[cfg(not(target_os = "windows"))] — 1 条

- `src\modules\vscode_cn_inject\tests\inject.rs:82` `cbc_roundtrip_with_known_password`

## 属性级 cfg 门控：#[cfg(target_os = "linux")] — 2 条

- `src\modules\vscode_cn_inject\tests\inject.rs:232` `linux_v11_secret_is_readable_when_keyring_has_password`
- `src\modules\vscode_cn_inject\tests\inject.rs:252` `linux_inject_then_read_roundtrip`

## 在别的 target（集成测试 src/wb-shift-core/tests/，--lib 不收、--all-targets 收） — 7 条

- `tests\cli_auth_sync_e2e.rs:118` `freshly_refreshed_store_reports_sync_in_progress_not_pending`
- `tests\cli_auth_sync_e2e.rs:145` `long_stale_store_still_reports_sync_pending`
- `tests\cli_auth_sync_e2e.rs:172` `consistent_token_reports_no_sync_state`
- `tests\cli_auth_sync_e2e.rs:208` `orphaned_settings_token_is_healed_by_sync`
- `tests\cli_auth_sync_e2e.rs:249` `sync_must_not_clobber_another_accounts_token`
- `tests\encrypted_export_sandbox.rs:104` `wrong_password_import_leaves_accounts_file_byte_identical`
- `tests\token_stats_sandbox.rs:76` `statistics_only_scan_the_sandbox_home`

## 被同名用例掩盖、只能靠人工核对的 4 条

- `src\modules\vscode_session_sync\tests\exec.rs:3 | index_written_before_baseline_commit_settles_identical`
- `src\modules\vscode_session_sync\tests\exec.rs:69 | already_applied_does_not_rewrite_expected_message_files`
- `src\modules\vscode_session_sync\tests\exec.rs:120 | restore_dir_reports_failure_with_backup_path`
- `src\modules\vscode_session_sync\tests\exec.rs:202 | rollback_index_reports_failure_with_backup_path`

## 合计

- missing（按裸函数名比对）= 40
- 其中集成测试 target = 7
- src/ 内未收集 = 33
- 死副本 exec.rs 内未被掩盖的 = 0（另有 4 条被同名用例掩盖）
