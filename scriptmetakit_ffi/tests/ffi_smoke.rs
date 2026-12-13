use std::{ffi::c_void, ptr, slice};
#[cfg(feature = "native-watch")]
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

use scriptmetakit_ffi::{
    SmkDistributionMetadataDraft, SmkDistributionResolutionEntrySlice, SmkEditResult, SmkEngine,
    SmkFileEntryChangeSlice, SmkFileEntrySlice, SmkFileIssueSlice,
    SmkFileListDirectoryStateRangeSlice, SmkFileListSnapshotDetailsSlice, SmkFileListSnapshotSlice,
    SmkOperationInfo, SmkRootRegistration, SmkRootSnapshotRevisionSlice, SmkRootSnapshotSlice,
    SmkScanChangeInfo, SmkScanResult, SmkScriptItemSlice, SmkScriptMetaBackupGenerationSlice,
    SmkScriptMetaBackupRecord, SmkScriptMetadataDraft, SmkScriptMetadataEditPreviewResult,
    SmkScriptMetadataFileWriteResult, SmkScriptMetadataWriteRequest, SmkStatus, SmkUpdateCheckInfo,
    SmkUpdateProgress, SmkUpdateStatusEntrySlice, SmkUtf8Slice, smk_compare_versions,
    smk_edit_result_backup_generations, smk_edit_result_backup_record,
    smk_edit_result_file_write_result, smk_edit_result_free,
    smk_edit_result_metadata_edit_preview_result, smk_edit_result_text,
    smk_engine_cancel_current_operation, smk_engine_cancel_current_or_reserved_operation,
    smk_engine_check_update_item, smk_engine_check_updates_for_items, smk_engine_create_default,
    smk_engine_finish_operation_reservation, smk_engine_free,
    smk_engine_generate_edit_password_sha256, smk_engine_last_error, smk_engine_load_cache_file,
    smk_engine_preflight_root, smk_engine_read_script_metadata_edit_preview_file,
    smk_engine_render_distribution_metadata, smk_engine_reserve_next_operation,
    smk_engine_restore_scriptmeta_backup, smk_engine_save_cache_file,
    smk_engine_save_cache_file_with_limit, smk_engine_scan_folder, smk_engine_scan_folders,
    smk_engine_scan_folders_with_progress, smk_engine_scan_registered_roots, smk_engine_scan_roots,
    smk_engine_scriptmeta_backup_generations, smk_engine_set_resolve_macos_alias,
    smk_engine_set_roots, smk_engine_set_visible_root, smk_engine_verify_edit_password_sha256,
    smk_engine_write_script_metadata_file, smk_engine_write_script_metadata_file_if_unchanged,
    smk_normalize_version_string, smk_scan_result_change_info, smk_scan_result_file_entries,
    smk_scan_result_file_entry_changes, smk_scan_result_file_issues, smk_scan_result_file_items,
    smk_scan_result_file_list_details, smk_scan_result_file_list_directory_state_ranges,
    smk_scan_result_file_lists, smk_scan_result_free, smk_scan_result_items,
    smk_scan_result_operation_info, smk_scan_result_root_revisions, smk_scan_result_roots,
    smk_scan_result_update_info, smk_scan_result_update_resolutions,
    smk_scan_result_update_statuses, smk_validate_edit_password_sha256_format,
    smk_validate_version_string,
};
#[cfg(unix)]
use scriptmetakit_ffi::{SmkPathResolution, smk_resolve_registered_path};
#[cfg(feature = "native-watch")]
use scriptmetakit_ffi::{
    SmkWatchDeliveryInfo, smk_engine_poll_watcher_scan, smk_engine_poll_watcher_scan_dirty_only,
    smk_engine_start_watching, smk_engine_start_watching_with_callback,
    smk_engine_start_watching_with_callback_v2, smk_engine_stop_watching,
    smk_engine_watcher_requires_restart, smk_scan_result_watch_delivery_info,
};

#[test]
fn exposes_version_and_edit_password_utility_functions() {
    let raw = "v1. 2 .3";
    let mut has_version = 0;
    let mut result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: input slices and out pointers are valid for the duration of this call.
    assert_eq!(
        unsafe { smk_normalize_version_string(utf8_slice(raw), &mut has_version, &mut result) },
        SmkStatus::Ok
    );
    assert_eq!(has_version, 1);
    assert!(!result.is_null());

    let mut text = SmkUtf8Slice::default();
    // SAFETY: `result` is live and `text` is a valid out pointer.
    assert_eq!(
        unsafe { smk_edit_result_text(result, &mut text) },
        SmkStatus::Ok
    );
    assert_eq!(utf8(text), "1.2.3");
    // SAFETY: `result` was returned by the FFI and has not been freed.
    unsafe { smk_edit_result_free(result) };

    let mut is_valid = 0;
    // SAFETY: input slices and out pointers are valid for the duration of each call.
    assert_eq!(
        unsafe { smk_validate_version_string(utf8_slice("version x"), &mut is_valid) },
        SmkStatus::Ok
    );
    assert_eq!(is_valid, 0);
    assert_eq!(
        unsafe { smk_validate_version_string(utf8_slice("build 12 beta"), &mut is_valid) },
        SmkStatus::Ok
    );
    assert_eq!(is_valid, 1);

    let mut ordering = 0;
    // SAFETY: input slices and out pointers are valid for the duration of each call.
    assert_eq!(
        unsafe { smk_compare_versions(utf8_slice("1.0b"), utf8_slice("1.0A"), &mut ordering) },
        SmkStatus::Ok
    );
    assert_eq!(ordering, 1);
    assert_eq!(
        unsafe { smk_compare_versions(utf8_slice("2.0"), utf8_slice("2.0.1"), &mut ordering) },
        SmkStatus::Ok
    );
    assert_eq!(ordering, -1);

    let stored = "salt:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    // SAFETY: input slices and out pointers are valid for the duration of each call.
    assert_eq!(
        unsafe { smk_validate_edit_password_sha256_format(utf8_slice(stored), &mut is_valid) },
        SmkStatus::Ok
    );
    assert_eq!(is_valid, 1);
    assert_eq!(
        unsafe { smk_validate_edit_password_sha256_format(utf8_slice("invalid"), &mut is_valid) },
        SmkStatus::Ok
    );
    assert_eq!(is_valid, 0);
}

#[cfg(unix)]
#[test]
fn resolves_registered_symlink_paths_through_the_public_ffi() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("tempdir");
    let target = directory.path().join("target.jsx");
    let link = directory.path().join("alias.jsx");
    std::fs::write(&target, "alert('target');\n").expect("target");
    symlink(&target, &link).expect("symlink");
    let mut resolution = SmkPathResolution::default();

    // SAFETY: the path slice and out pointer remain valid for this call.
    assert_eq!(
        unsafe {
            smk_resolve_registered_path(utf8_slice(&link.to_string_lossy()), 1, 1, &mut resolution)
        },
        SmkStatus::Ok
    );
    assert_eq!(utf8(resolution.path_kind), "symlink");
    assert_eq!(utf8(resolution.resolution_status), "resolved");
    assert_eq!(
        utf8(resolution.resolved_path),
        std::fs::canonicalize(&target)
            .expect("canonical target")
            .to_string_lossy()
    );

    // SAFETY: the path slice and out pointer remain valid for this call.
    assert_eq!(
        unsafe {
            smk_resolve_registered_path(utf8_slice(&link.to_string_lossy()), 0, 1, &mut resolution)
        },
        SmkStatus::Ok
    );
    assert_eq!(utf8(resolution.path_kind), "symlink");
    assert_eq!(utf8(resolution.resolution_status), "not_requested");
    assert_eq!(utf8(resolution.resolved_path), link.to_string_lossy());
}

#[test]
fn scans_items_through_opaque_handle_and_slice() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script_path = temp.path().join("Example.jsx");
    std::fs::write(
        &script_path,
        r#"
// SCRIPTMETA-BEGIN
// Script-ID: com.example.ffi
// Version: 1.2.3
// Name: FFI Example
// SCRIPTMETA-END
"#,
    )
    .expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert!(!engine.is_null());

    let path = temp.path().to_string_lossy().into_owned();
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path bytes are valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folder(engine, path.as_ptr(), path.len(), &mut scan_result) },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());

    let mut items = SmkScriptItemSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `items` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_items(scan_result, &mut items) },
        SmkStatus::Ok
    );
    assert_eq!(items.len, 1);

    // SAFETY: `items` is borrowed from `scan_result` and the result is still alive.
    let items = unsafe { slice::from_raw_parts(items.ptr, items.len) };
    assert_eq!(utf8(items[0].script_id), "com.example.ffi");
    assert_eq!(utf8(items[0].version), "1.2.3");
    assert_eq!(utf8(items[0].name), "FFI Example");
    assert_eq!(utf8(items[0].runtime_kind), "adobe_java_script");
    assert_eq!(items[0].has_scriptmeta, 1);
    assert_eq!(items[0].can_edit_scriptmeta, 1);
    assert_eq!(items[0].can_append_scriptmeta, 0);
    assert_eq!(utf8(items[0].scriptmeta_edit_state), "editable");

    let mut roots = SmkRootSnapshotSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `roots` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_roots(scan_result, &mut roots) },
        SmkStatus::Ok
    );
    assert_eq!(roots.len, 1);
    let mut root_revisions = SmkRootSnapshotRevisionSlice {
        ptr: ptr::null(),
        len: 0,
    };
    assert_eq!(
        unsafe { smk_scan_result_root_revisions(scan_result, &mut root_revisions) },
        SmkStatus::Ok
    );
    assert_eq!(root_revisions.len, roots.len);
    let root_revisions = unsafe { slice::from_raw_parts(root_revisions.ptr, root_revisions.len) };
    assert_eq!(root_revisions[0].root_index, 0);
    assert!(!utf8(root_revisions[0].workspace_epoch).is_empty());
    assert!(root_revisions[0].sequence > 0);

    let mut file_lists = SmkFileListSnapshotSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `file_lists` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_file_lists(scan_result, &mut file_lists) },
        SmkStatus::Ok
    );
    assert_eq!(file_lists.len, 1);
    let mut file_list_details = SmkFileListSnapshotDetailsSlice {
        ptr: ptr::null(),
        len: 0,
    };
    assert_eq!(
        unsafe { smk_scan_result_file_list_details(scan_result, &mut file_list_details) },
        SmkStatus::Ok
    );
    assert_eq!(file_list_details.len, file_lists.len);
    let file_list_details =
        unsafe { slice::from_raw_parts(file_list_details.ptr, file_list_details.len) };
    assert_eq!(file_list_details[0].file_list_index, 0);
    assert_eq!(file_list_details[0].has_children, 1);
    assert!(!utf8(file_list_details[0].workspace_epoch).is_empty());
    assert!(file_list_details[0].content_sequence > 0);

    let mut file_entries = SmkFileEntrySlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `file_entries` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_file_entries(scan_result, &mut file_entries) },
        SmkStatus::Ok
    );
    assert_eq!(file_entries.len, 1);
    // SAFETY: `file_entries` is borrowed from `scan_result` and the result is still alive.
    let file_entries = unsafe { slice::from_raw_parts(file_entries.ptr, file_entries.len) };
    assert_eq!(file_entries[0].has_scriptmeta, 1);
    assert_eq!(file_entries[0].can_edit_scriptmeta, 1);
    assert_eq!(file_entries[0].can_append_scriptmeta, 0);
    assert_eq!(utf8(file_entries[0].scriptmeta_edit_state), "editable");

    let mut operation = SmkOperationInfo::default();
    // SAFETY: `scan_result` is live and `operation` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_operation_info(scan_result, &mut operation) },
        SmkStatus::Ok
    );
    assert_eq!(utf8(operation.status), "finished");
    assert_eq!(operation.total_units, 1);
    assert_eq!(operation.cancelled, 0);

    let mut file_issues = SmkFileIssueSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `file_issues` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_file_issues(scan_result, &mut file_issues) },
        SmkStatus::Ok
    );
    assert_eq!(file_issues.len, 0);

    let mut update_info = SmkUpdateCheckInfo {
        has_update_check: 1,
        checked_at: 1,
    };
    // SAFETY: `scan_result` is live and `update_info` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_update_info(scan_result, &mut update_info) },
        SmkStatus::Ok
    );
    assert_eq!(update_info.has_update_check, 0);

    let mut statuses = SmkUpdateStatusEntrySlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `statuses` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_update_statuses(scan_result, &mut statuses) },
        SmkStatus::Ok
    );
    assert_eq!(statuses.len, 0);

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn configures_alias_resolution_through_ffi() {
    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert!(!engine.is_null());

    // SAFETY: `engine` is live and owned by this test.
    assert_eq!(
        unsafe { smk_engine_set_resolve_macos_alias(engine, 0) },
        SmkStatus::Ok
    );
    // SAFETY: `engine` is live and owned by this test.
    assert_eq!(
        unsafe { smk_engine_set_resolve_macos_alias(engine, 1) },
        SmkStatus::Ok
    );
    // SAFETY: `engine` is live and owned by this test.
    assert_eq!(
        unsafe { smk_engine_cancel_current_operation(engine) },
        SmkStatus::Ok
    );

    // SAFETY: `engine` was returned by `smk_engine_create_default` and has not been freed.
    unsafe {
        smk_engine_free(engine);
    }
}

#[test]
fn ffi_cancellation_is_limited_to_the_current_or_reserved_operation() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Example.jsx"), "alert('ok');\n").expect("script");
    let path = temp.path().to_string_lossy().into_owned();
    let mut engine: *mut SmkEngine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let scan = |engine: *mut SmkEngine| {
        let mut result: *mut SmkScanResult = ptr::null_mut();
        assert_eq!(
            unsafe { smk_engine_scan_folder(engine, path.as_ptr(), path.len(), &mut result) },
            SmkStatus::Ok
        );
        assert!(!result.is_null());
        let mut operation = SmkOperationInfo::default();
        assert_eq!(
            unsafe { smk_scan_result_operation_info(result, &mut operation) },
            SmkStatus::Ok
        );
        unsafe { smk_scan_result_free(result) };
        operation.cancelled
    };

    assert_eq!(scan(engine), 0);
    assert_eq!(
        unsafe { smk_engine_cancel_current_operation(engine) },
        SmkStatus::Ok
    );
    assert_eq!(scan(engine), 0, "idle cancel must not affect the next scan");

    assert_eq!(
        unsafe { smk_engine_reserve_next_operation(engine) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_cancel_current_or_reserved_operation(engine) },
        SmkStatus::Ok
    );
    assert_eq!(scan(engine), 1, "the reserved scan must be cancelled");
    assert_eq!(
        unsafe { smk_engine_finish_operation_reservation(engine) },
        SmkStatus::Ok
    );
    assert_eq!(scan(engine), 0, "reservation cancel must not leak");

    unsafe { smk_engine_free(engine) };
}

#[test]
fn reads_script_metadata_edit_preview_through_ffi() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script_path = temp.path().join("Preview.jsx");
    let source = format!(
        "{}\n/*\nSCRIPTMETA-BEGIN\nScript-ID=com.example.ffi.preview\nSCRIPTMETA-END\n*/\n",
        "alert('x');\n".repeat(512)
    );
    std::fs::write(&script_path, source.as_bytes()).expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = script_path.to_string_lossy().into_owned();
    let mut edit_result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: `engine` is live, path bytes remain valid for the call, and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_read_script_metadata_edit_preview_file(
                engine,
                utf8_slice(&path),
                128,
                &mut edit_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!edit_result.is_null());

    let mut preview = SmkScriptMetadataEditPreviewResult::default();
    // SAFETY: `edit_result` is live and `preview` is a valid out pointer.
    assert_eq!(
        unsafe { smk_edit_result_metadata_edit_preview_result(edit_result, &mut preview) },
        SmkStatus::Ok
    );
    assert_eq!(preview.preview_byte_count, 128);
    assert_eq!(preview.file_size, source.len() as u64);
    assert_eq!(preview.has_file_size, 1);
    assert_eq!(utf8(preview.comment_style), "javascript_block");
    assert_eq!(preview.is_truncated, 1);
    assert_eq!(preview.requires_full_read, 1);
    assert_eq!(preview.has_scriptmeta_marker_in_preview, 0);
    assert!(!utf8(preview.preview_text).is_empty());
    assert!(!utf8(preview.file_state_fingerprint).is_empty());

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_edit_result_free(edit_result);
        smk_engine_free(engine);
    }
}

#[test]
fn rejects_oversized_script_metadata_preview_limit_through_ffi() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script_path = temp.path().join("PreviewLimit.jsx");
    std::fs::write(&script_path, "alert('x');\n").expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    let path = script_path.to_string_lossy().into_owned();
    let mut edit_result: *mut SmkEditResult = ptr::null_mut();
    assert_eq!(
        unsafe {
            smk_engine_read_script_metadata_edit_preview_file(
                engine,
                utf8_slice(&path),
                usize::MAX,
                &mut edit_result,
            )
        },
        SmkStatus::InvalidArgument
    );
    assert!(edit_result.is_null());
    unsafe { smk_engine_free(engine) };
}

#[test]
fn scans_registered_roots_with_app_supplied_root_ids() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first_root = temp.path().join("first");
    let second_root = temp.path().join("second");
    std::fs::create_dir_all(&first_root).expect("first root");
    std::fs::create_dir_all(&second_root).expect("second root");
    std::fs::write(
        first_root.join("One.jsx"),
        "// SCRIPTMETA-BEGIN\n// Script-ID: com.example.one\n// Version: 1.0.0\n// SCRIPTMETA-END\n",
    )
    .expect("one script");
    std::fs::write(
        second_root.join("Two.jsx"),
        "// SCRIPTMETA-BEGIN\n// Script-ID: com.example.two\n// Version: 2.0.0\n// SCRIPTMETA-END\n",
    )
    .expect("two script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert!(!engine.is_null());

    let first_id = "scripta.photoshop";
    let second_id = "acemenu.background";
    let first_path = first_root.to_string_lossy().into_owned();
    let second_path = second_root.to_string_lossy().into_owned();
    let roots = [
        SmkRootRegistration {
            root_id: utf8_slice(first_id),
            path: utf8_slice(&first_path),
            display_name: utf8_slice("Photoshop Scripts"),
            purpose: 3,
            watch_policy: 2,
            cache_policy: 3,
            refresh_policy: 2,
            priority: 1,
        },
        SmkRootRegistration {
            root_id: utf8_slice(second_id),
            path: utf8_slice(&second_path),
            display_name: utf8_slice("ACEMenu Scripts"),
            purpose: 1,
            watch_policy: 0,
            cache_policy: 2,
            refresh_policy: 0,
            priority: 2,
        },
    ];

    // SAFETY: `engine` is live and root slices remain valid for the call.
    assert_eq!(
        unsafe { smk_engine_set_roots(engine, roots.as_ptr(), roots.len()) },
        SmkStatus::Ok
    );

    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, roots are configured, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_registered_roots(engine, 2, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());

    let mut items = SmkScriptItemSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `items` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_items(scan_result, &mut items) },
        SmkStatus::Ok
    );
    assert_eq!(items.len, 2);
    // SAFETY: `items` is borrowed from `scan_result` and the result is still alive.
    let items = unsafe { slice::from_raw_parts(items.ptr, items.len) };
    let root_ids = items
        .iter()
        .map(|item| utf8(item.root_id))
        .collect::<Vec<_>>();
    assert!(root_ids.iter().any(|value| value == first_id));
    assert!(root_ids.iter().any(|value| value == second_id));

    let selected_root_ids = [utf8_slice(second_id)];
    let mut selected_scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, root id slices remain valid for the call, and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_scan_roots(
                engine,
                selected_root_ids.as_ptr(),
                selected_root_ids.len(),
                2,
                0,
                &mut selected_scan_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!selected_scan_result.is_null());

    let mut selected_items = SmkScriptItemSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `selected_scan_result` is live and `selected_items` is writable.
    assert_eq!(
        unsafe { smk_scan_result_items(selected_scan_result, &mut selected_items) },
        SmkStatus::Ok
    );
    assert_eq!(selected_items.len, 1);
    // SAFETY: `selected_items` is borrowed from `selected_scan_result`.
    let selected_items = unsafe { slice::from_raw_parts(selected_items.ptr, selected_items.len) };
    assert_eq!(utf8(selected_items[0].root_id), second_id);
    assert_eq!(utf8(selected_items[0].script_id), "com.example.two");

    // SAFETY: `engine` is live and the root id slice is valid for the call.
    assert_eq!(
        unsafe { smk_engine_set_visible_root(engine, utf8_slice(second_id), 1) },
        SmkStatus::Ok
    );
    // Both progress entry points must honor the same selection and clear a
    // stale output slot before returning a validation error.
    for all in [true, false] {
        let mut result = ptr::null_mut();
        // SAFETY: The engine and ID slice stay live for both synchronous calls.
        let scan = |mode, output: &mut *mut SmkScanResult| unsafe {
            if all {
                scriptmetakit_ffi::smk_engine_scan_registered_roots_with_progress(
                    engine,
                    mode,
                    0,
                    None,
                    ptr::null_mut(),
                    output,
                )
            } else {
                scriptmetakit_ffi::smk_engine_scan_roots_with_progress(
                    engine,
                    selected_root_ids.as_ptr(),
                    selected_root_ids.len(),
                    mode,
                    0,
                    None,
                    ptr::null_mut(),
                    output,
                )
            }
        };
        assert_eq!(scan(2, &mut result), SmkStatus::Ok);
        assert!(!result.is_null());
        let mut rows = SmkScriptItemSlice {
            ptr: ptr::null(),
            len: 0,
        };
        // SAFETY: result owns the rows until explicitly freed below.
        assert_eq!(
            unsafe { smk_scan_result_items(result, &mut rows) },
            SmkStatus::Ok
        );
        assert_eq!(rows.len, if all { 2 } else { 1 });
        let owned = result;
        assert_eq!(scan(u32::MAX, &mut result), SmkStatus::InvalidArgument);
        assert!(result.is_null());
        // SAFETY: The successful scan's handle is still owned by this test.
        unsafe { smk_scan_result_free(owned) };
    }

    // SAFETY: `engine` is live; has_root_id=0 clears the visible root and ignores the empty slice.
    assert_eq!(
        unsafe { smk_engine_set_visible_root(engine, utf8_slice(""), 0) },
        SmkStatus::Ok
    );

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(selected_scan_result);
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn preflight_root_does_not_register_the_candidate_through_ffi() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Candidate.jsx"), "alert('candidate');")
        .expect("candidate script");
    let path = temp.path().to_string_lossy().into_owned();
    let root = SmkRootRegistration {
        root_id: utf8_slice("candidate"),
        path: utf8_slice(&path),
        display_name: utf8_slice("Candidate"),
        purpose: 3,
        watch_policy: 2,
        cache_policy: 3,
        refresh_policy: 2,
        priority: 0,
    };
    let mut engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let mut preflight_result = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_preflight_root(engine, &root, &mut preflight_result) },
        SmkStatus::Ok
    );
    assert!(!preflight_result.is_null());
    let mut roots = SmkRootSnapshotSlice::default();
    assert_eq!(
        unsafe { smk_scan_result_roots(preflight_result, &mut roots) },
        SmkStatus::Ok
    );
    assert_eq!(roots.len, 1);

    let mut registered_result = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_scan_registered_roots(engine, 2, 0, &mut registered_result) },
        SmkStatus::Ok
    );
    assert!(!registered_result.is_null());
    let mut registered_roots = SmkRootSnapshotSlice::default();
    assert_eq!(
        unsafe { smk_scan_result_roots(registered_result, &mut registered_roots) },
        SmkStatus::Ok
    );
    assert_eq!(registered_roots.len, 0);

    unsafe {
        smk_scan_result_free(registered_result);
        smk_scan_result_free(preflight_result);
        smk_engine_free(engine);
    }
}

#[test]
fn file_list_details_distinguish_empty_from_unavailable_children() {
    let temp = tempfile::tempdir().expect("tempdir");
    let empty_root = temp.path().join("empty");
    let missing_root = temp.path().join("missing");
    std::fs::create_dir_all(&empty_root).expect("empty root");
    let empty_path = empty_root.to_string_lossy().into_owned();
    let missing_path = missing_root.to_string_lossy().into_owned();
    let roots = [
        SmkRootRegistration {
            root_id: utf8_slice("empty"),
            path: utf8_slice(&empty_path),
            display_name: SmkUtf8Slice::default(),
            purpose: 0,
            watch_policy: 2,
            cache_policy: 3,
            refresh_policy: 2,
            priority: 1,
        },
        SmkRootRegistration {
            root_id: utf8_slice("missing"),
            path: utf8_slice(&missing_path),
            display_name: SmkUtf8Slice::default(),
            purpose: 0,
            watch_policy: 2,
            cache_policy: 3,
            refresh_policy: 2,
            priority: 1,
        },
    ];
    let mut engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_set_roots(engine, roots.as_ptr(), roots.len()) },
        SmkStatus::Ok
    );
    let mut result = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_scan_registered_roots(engine, 0, 0, &mut result) },
        SmkStatus::Ok
    );
    let mut details = SmkFileListSnapshotDetailsSlice {
        ptr: ptr::null(),
        len: 0,
    };
    assert_eq!(
        unsafe { smk_scan_result_file_list_details(result, &mut details) },
        SmkStatus::Ok
    );
    assert_eq!(details.len, 2);
    let details = unsafe { slice::from_raw_parts(details.ptr, details.len) };
    assert_eq!(details[0].file_list_index, 0);
    assert_eq!(details[0].has_children, 1);
    assert!(details[0].content_sequence > 0);
    assert_eq!(details[1].file_list_index, 1);
    assert_eq!(details[1].has_children, 0);
    assert_eq!(details[1].content_sequence, 0);
    assert!(utf8(details[1].workspace_epoch).is_empty());
    unsafe {
        smk_scan_result_free(result);
        smk_engine_free(engine);
    }
}

#[test]
fn keeps_file_list_direct_children_contiguous() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(temp.path().join("Alpha").join("Nested")).expect("alpha dir");
    std::fs::create_dir_all(temp.path().join("Beta")).expect("beta dir");
    std::fs::create_dir_all(temp.path().join("Gamma")).expect("gamma dir");
    std::fs::write(
        temp.path().join("Alpha").join("Nested").join("Alpha.jsx"),
        "alert('alpha');",
    )
    .expect("alpha script");
    std::fs::write(temp.path().join("Beta").join("Beta.jsx"), "alert('beta');")
        .expect("beta script");
    std::fs::write(
        temp.path().join("Gamma").join("Gamma.jsx"),
        "alert('gamma');",
    )
    .expect("gamma script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = SmkUtf8Slice {
        ptr: path.as_ptr(),
        len: path.len(),
    };
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());

    let mut file_lists = SmkFileListSnapshotSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `file_lists` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_file_lists(scan_result, &mut file_lists) },
        SmkStatus::Ok
    );
    assert_eq!(file_lists.len, 1);
    // SAFETY: `file_lists` is borrowed from `scan_result` and the result is still alive.
    let file_lists = unsafe { slice::from_raw_parts(file_lists.ptr, file_lists.len) };

    let mut directory_state_ranges = SmkFileListDirectoryStateRangeSlice::default();
    // SAFETY: `scan_result` is live and `directory_state_ranges` is writable.
    assert_eq!(
        unsafe {
            smk_scan_result_file_list_directory_state_ranges(
                scan_result,
                &mut directory_state_ranges,
            )
        },
        SmkStatus::Ok
    );
    assert_eq!(directory_state_ranges.len, file_lists.len());
    // SAFETY: `directory_state_ranges` is borrowed from the live scan result.
    let directory_state_ranges =
        unsafe { slice::from_raw_parts(directory_state_ranges.ptr, directory_state_ranges.len) };
    assert!(directory_state_ranges[0].directory_state_count > 0);

    let mut file_entries = SmkFileEntrySlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `file_entries` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_file_entries(scan_result, &mut file_entries) },
        SmkStatus::Ok
    );
    assert!(file_entries.len >= 3);
    // SAFETY: `file_entries` is borrowed from `scan_result` and the result is still alive.
    let file_entries = unsafe { slice::from_raw_parts(file_entries.ptr, file_entries.len) };
    let root = file_lists[0];
    let root_children =
        &file_entries[root.first_child_index..root.first_child_index + root.child_count];
    let root_child_names: Vec<_> = root_children
        .iter()
        .map(|entry| {
            std::path::Path::new(&utf8(entry.display_path))
                .file_name()
                .expect("file name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(root_child_names, ["Alpha", "Beta", "Gamma"]);

    let alpha = &root_children[0];
    let alpha_children =
        &file_entries[alpha.first_child_index..alpha.first_child_index + alpha.child_count];
    assert_eq!(alpha_children.len(), 1);
    assert!(
        std::path::Path::new(&utf8(alpha_children[0].display_path))
            .ends_with(std::path::Path::new("Alpha").join("Nested"))
    );

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn returns_file_items_for_overlapping_registered_roots() {
    let temp = tempfile::tempdir().expect("tempdir");
    let parent = temp.path().join("Parent");
    let child = parent.join("JSX");
    std::fs::create_dir_all(&child).expect("child dir");
    std::fs::write(
        child.join("Shared.jsx"),
        r#"
// SCRIPTMETA-BEGIN
// Script-ID: com.example.ffi-overlap
// Version: 1.0.0
// SCRIPTMETA-END
"#,
    )
    .expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let parent_path = parent.to_string_lossy().into_owned();
    let child_path = child.to_string_lossy().into_owned();
    let path_slices = [
        SmkUtf8Slice {
            ptr: parent_path.as_ptr(),
            len: parent_path.len(),
        },
        SmkUtf8Slice {
            ptr: child_path.as_ptr(),
            len: child_path.len(),
        },
    ];
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slices are valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe {
            smk_engine_scan_folders(
                engine,
                path_slices.as_ptr(),
                path_slices.len(),
                0,
                &mut scan_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());

    let mut all_items = SmkScriptItemSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `all_items` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_items(scan_result, &mut all_items) },
        SmkStatus::Ok
    );
    assert_eq!(all_items.len, 1);

    let mut file_items = SmkScriptItemSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `file_items` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_file_items(scan_result, &mut file_items) },
        SmkStatus::Ok
    );
    assert_eq!(file_items.len, 2);
    // SAFETY: `file_items` is borrowed from `scan_result` and the result is still alive.
    let file_items = unsafe { slice::from_raw_parts(file_items.ptr, file_items.len) };
    let root_ids: std::collections::BTreeSet<_> =
        file_items.iter().map(|item| utf8(item.root_id)).collect();
    assert_eq!(root_ids.len(), 2);

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn scans_updates_through_multi_folder_ffi() {
    let temp = tempfile::tempdir().expect("tempdir");
    let first = temp.path().join("First");
    let second = temp.path().join("Second");
    std::fs::create_dir_all(&first).expect("first dir");
    std::fs::create_dir_all(&second).expect("second dir");
    let first_script_path = first.join("Example.jsx");
    let second_script_path = second.join("Example.jsx");
    let dist_path = temp.path().join("dist").join("SCRIPTMETA.txt");
    std::fs::create_dir_all(dist_path.parent().expect("dist parent")).expect("dist dir");
    let dist_url = url::Url::from_file_path(&dist_path).expect("file url");
    for script_path in [&first_script_path, &second_script_path] {
        std::fs::write(
            script_path,
            format!(
                r#"
// SCRIPTMETA-BEGIN
// Script-ID: com.example.ffi.update
// Version: 2.0.0
// Meta-URL: {dist_url}
// Name: FFI Update Example
// SCRIPTMETA-END
"#
            ),
        )
        .expect("script");
    }
    std::fs::write(
        &dist_path,
        r#"
SCRIPTMETA-DIST-BEGIN
Script-ID: com.example.ffi.update
Latest-Version: 2.0.0
SCRIPTMETA-DIST-END
"#,
    )
    .expect("dist");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let first_path = first.to_string_lossy().into_owned();
    let second_path = second.to_string_lossy().into_owned();
    let path_slices = [utf8_slice(&first_path), utf8_slice(&second_path)];
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe {
            smk_engine_scan_folders(
                engine,
                path_slices.as_ptr(),
                path_slices.len(),
                1,
                &mut scan_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());

    let mut update_info = SmkUpdateCheckInfo {
        has_update_check: 0,
        checked_at: 0,
    };
    // SAFETY: `scan_result` is live and `update_info` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_update_info(scan_result, &mut update_info) },
        SmkStatus::Ok
    );
    assert_eq!(update_info.has_update_check, 1);

    let mut statuses = SmkUpdateStatusEntrySlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `statuses` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_update_statuses(scan_result, &mut statuses) },
        SmkStatus::Ok
    );
    assert_eq!(statuses.len, 2);
    // SAFETY: `statuses` is borrowed from `scan_result` and the result is still alive.
    let statuses = unsafe { slice::from_raw_parts(statuses.ptr, statuses.len) };
    let statuses_by_item_id = statuses
        .iter()
        .map(|status| (utf8(status.item_id), utf8(status.status)))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        statuses_by_item_id
            .get(&first_script_path.to_string_lossy().into_owned())
            .map(String::as_str),
        Some("up_to_date")
    );
    assert_eq!(
        statuses_by_item_id
            .get(&second_script_path.to_string_lossy().into_owned())
            .map(String::as_str),
        Some("up_to_date")
    );

    let mut resolutions = SmkDistributionResolutionEntrySlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `resolutions` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_update_resolutions(scan_result, &mut resolutions) },
        SmkStatus::Ok
    );
    assert_eq!(resolutions.len, 2);
    // SAFETY: `resolutions` is borrowed from `scan_result` and the result is still alive.
    let resolutions = unsafe { slice::from_raw_parts(resolutions.ptr, resolutions.len) };
    assert!(
        resolutions
            .iter()
            .all(|resolution| utf8(resolution.latest_version) == "2.0.0")
    );

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn checks_single_update_item_through_ffi() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script_path = temp.path().join("Example.jsx");
    let dist_path = temp.path().join("SCRIPTMETA.txt");
    let dist_url = url::Url::from_file_path(&dist_path).expect("file url");
    std::fs::write(
        &script_path,
        format!(
            r#"
// SCRIPTMETA-BEGIN
// Script-ID: com.example.ffi.single
// Version: 1.0.0
// Meta-URL: {dist_url}
// SCRIPTMETA-END
"#
        ),
    )
    .expect("script");
    std::fs::write(
        &dist_path,
        r#"
SCRIPTMETA-DIST-BEGIN
Script-ID: com.example.ffi.single
Latest-Version: 2.0.0
SCRIPTMETA-DIST-END
"#,
    )
    .expect("dist");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = utf8_slice(&path);
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );

    let mut items = SmkScriptItemSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `scan_result` is live and `items` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_items(scan_result, &mut items) },
        SmkStatus::Ok
    );
    assert_eq!(items.len, 1);

    let mut update_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `items.ptr` points to one item borrowed from a live scan result and output is writable.
    assert_eq!(
        unsafe { smk_engine_check_update_item(engine, items.ptr, &mut update_result) },
        SmkStatus::Ok
    );
    assert!(!update_result.is_null());

    let mut statuses = SmkUpdateStatusEntrySlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `update_result` is live and `statuses` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_update_statuses(update_result, &mut statuses) },
        SmkStatus::Ok
    );
    assert_eq!(statuses.len, 1);
    // SAFETY: `statuses` is borrowed from `update_result` and the result is still alive.
    let statuses = unsafe { slice::from_raw_parts(statuses.ptr, statuses.len) };
    assert_eq!(utf8(statuses[0].status), "update_available");

    // SAFETY: all handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(update_result);
    }

    let mut batch_update_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `items.ptr` points to one item borrowed from a live scan result and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_check_updates_for_items(
                engine,
                items.ptr,
                items.len,
                &mut batch_update_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!batch_update_result.is_null());

    let mut batch_statuses = SmkUpdateStatusEntrySlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `batch_update_result` is live and `batch_statuses` is a valid out pointer.
    assert_eq!(
        unsafe { smk_scan_result_update_statuses(batch_update_result, &mut batch_statuses) },
        SmkStatus::Ok
    );
    assert_eq!(batch_statuses.len, 1);
    // SAFETY: `batch_statuses` is borrowed from `batch_update_result` and the result is still alive.
    let batch_statuses = unsafe { slice::from_raw_parts(batch_statuses.ptr, batch_statuses.len) };
    assert_eq!(utf8(batch_statuses[0].status), "update_available");

    // SAFETY: all handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(batch_update_result);
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn reports_update_progress_through_ffi_callback() {
    let temp = tempfile::tempdir().expect("tempdir");
    let script_path = temp.path().join("Example.jsx");
    let dist_path = temp.path().join("SCRIPTMETA.txt");
    let dist_url = url::Url::from_file_path(&dist_path).expect("file url");
    std::fs::write(
        &script_path,
        format!(
            r#"
// SCRIPTMETA-BEGIN
// Script-ID: com.example.ffi.progress
// Version: 1.0.0
// Meta-URL: {dist_url}
// SCRIPTMETA-END
"#
        ),
    )
    .expect("script");
    std::fs::write(
        &dist_path,
        r#"
SCRIPTMETA-DIST-BEGIN
Script-ID: com.example.ffi.progress
Latest-Version: 2.0.0
SCRIPTMETA-DIST-END
"#,
    )
    .expect("dist");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = SmkUtf8Slice {
        ptr: path.as_ptr(),
        len: path.len(),
    };
    let mut phases = Vec::new();
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice and callback context are valid for this call.
    assert_eq!(
        unsafe {
            smk_engine_scan_folders_with_progress(
                engine,
                &path_slice,
                1,
                1,
                Some(collect_progress_phase),
                (&mut phases as *mut Vec<String>).cast::<c_void>(),
                &mut scan_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());
    assert!(phases.iter().any(|phase| phase == "started"));
    assert!(phases.iter().any(|phase| phase == "checking"));
    assert!(phases.iter().any(|phase| phase == "finished_item"));
    assert!(phases.iter().any(|phase| phase == "finished"));

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn progress_callback_can_cancel_the_active_ffi_operation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dist_path = temp.path().join("SCRIPTMETA.txt");
    let dist_url = url::Url::from_file_path(&dist_path).expect("file url");
    std::fs::write(
        temp.path().join("Example.jsx"),
        format!(
            "// SCRIPTMETA-BEGIN\n// Script-ID: com.example.ffi.cancel\n// Version: 1.0.0\n// Meta-URL: {dist_url}\n// SCRIPTMETA-END\n"
        ),
    )
    .expect("script");
    std::fs::write(
        &dist_path,
        "SCRIPTMETA-DIST-BEGIN\nScript-ID: com.example.ffi.cancel\nLatest-Version: 2.0.0\nSCRIPTMETA-DIST-END\n",
    )
    .expect("dist");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = utf8_slice(&path);
    let mut context = CancelProgressContext {
        engine,
        phases: Vec::new(),
    };
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();

    assert_eq!(
        unsafe {
            smk_engine_scan_folders_with_progress(
                engine,
                &path_slice,
                1,
                1,
                Some(cancel_from_progress),
                (&mut context as *mut CancelProgressContext).cast::<c_void>(),
                &mut scan_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());
    assert!(context.phases.iter().any(|phase| phase == "started"));

    unsafe {
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[test]
fn reports_file_changes_through_reused_engine() {
    let temp = tempfile::tempdir().expect("tempdir");
    let removed_path = temp.path().join("Removed.jsx");
    let modified_path = temp.path().join("Modified.jsx");
    let added_path = temp.path().join("Added.jsx");
    std::fs::write(&removed_path, "alert('removed');").expect("removed");
    std::fs::write(&modified_path, "alert('before');").expect("modified before");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = SmkUtf8Slice {
        ptr: path.as_ptr(),
        len: path.len(),
    };

    let mut first_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `first_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 0, &mut first_result) },
        SmkStatus::Ok
    );
    assert!(!first_result.is_null());
    let mut first_change_info = SmkScanChangeInfo::default();
    // SAFETY: `first_result` is live and `first_change_info` is writable.
    assert_eq!(
        unsafe { smk_scan_result_change_info(first_result, &mut first_change_info) },
        SmkStatus::Ok
    );
    assert_eq!(first_change_info.has_change_summary, 0);
    // SAFETY: result handle was returned by this FFI crate and has not been freed.
    unsafe {
        smk_scan_result_free(first_result);
    }

    std::fs::remove_file(&removed_path).expect("remove");
    std::fs::write(&modified_path, "alert('after after');").expect("modified after");
    std::fs::write(&added_path, "alert('added');").expect("added");

    let mut second_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `second_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 0, &mut second_result) },
        SmkStatus::Ok
    );
    assert!(!second_result.is_null());

    let mut change_info = SmkScanChangeInfo::default();
    // SAFETY: `second_result` is live and `change_info` is writable.
    assert_eq!(
        unsafe { smk_scan_result_change_info(second_result, &mut change_info) },
        SmkStatus::Ok
    );
    assert_eq!(change_info.has_change_summary, 1);
    assert_eq!(change_info.added_count, 1);
    assert_eq!(change_info.removed_count, 1);
    assert_eq!(change_info.modified_count, 1);

    let mut changes = SmkFileEntryChangeSlice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `second_result` is live and `changes` is writable.
    assert_eq!(
        unsafe { smk_scan_result_file_entry_changes(second_result, &mut changes) },
        SmkStatus::Ok
    );
    assert_eq!(changes.len, 3);
    // SAFETY: `changes` is borrowed from `second_result` and the result is still alive.
    let changes = unsafe { slice::from_raw_parts(changes.ptr, changes.len) };
    let kinds: std::collections::BTreeSet<_> =
        changes.iter().map(|change| utf8(change.kind)).collect();
    assert!(kinds.contains("added"));
    assert!(kinds.contains("removed"));
    assert!(kinds.contains("modified"));

    // SAFETY: both handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(second_result);
        smk_engine_free(engine);
    }
}

#[test]
fn identical_cache_save_skips_rewriting_the_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Example.jsx"), "alert('ok');").expect("script");
    let cache_path = temp.path().join("cache.json");
    let mut engine: *mut SmkEngine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    let root = temp.path().to_string_lossy().into_owned();
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &utf8_slice(&root), 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    unsafe { smk_scan_result_free(scan_result) };
    let cache = cache_path.to_string_lossy().into_owned();
    assert_eq!(
        unsafe { smk_engine_save_cache_file(engine, 0, utf8_slice(&cache)) },
        SmkStatus::Ok
    );
    let first_modified = std::fs::metadata(&cache_path)
        .expect("first cache")
        .modified()
        .expect("first modified");
    std::thread::sleep(std::time::Duration::from_millis(20));
    assert_eq!(
        unsafe { smk_engine_save_cache_file(engine, 0, utf8_slice(&cache)) },
        SmkStatus::Ok
    );
    let second_modified = std::fs::metadata(&cache_path)
        .expect("second cache")
        .modified()
        .expect("second modified");
    assert_eq!(first_modified, second_modified);
    unsafe { smk_engine_free(engine) };
}

#[test]
fn size_limited_ffi_cache_save_preserves_the_previous_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Example.jsx"), "alert('ok');").expect("script");
    let cache_path = temp.path().join("cache.json");
    let cache = cache_path.to_string_lossy().into_owned();
    let root = temp.path().to_string_lossy().into_owned();
    let mut engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    let mut scan_result = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &utf8_slice(&root), 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    unsafe { smk_scan_result_free(scan_result) };
    assert_eq!(
        unsafe { smk_engine_save_cache_file(engine, 0, utf8_slice(&cache)) },
        SmkStatus::Ok
    );
    let previous = std::fs::read(&cache_path).expect("previous cache");

    assert_eq!(
        unsafe { smk_engine_save_cache_file_with_limit(engine, 0, utf8_slice(&cache), 1) },
        SmkStatus::EngineError
    );
    assert_eq!(
        std::fs::read(&cache_path).expect("preserved cache"),
        previous
    );
    assert_eq!(
        unsafe { smk_engine_save_cache_file_with_limit(engine, 0, utf8_slice(&cache), 0) },
        SmkStatus::InvalidArgument
    );
    assert_eq!(
        std::fs::read(&cache_path).expect("cache preserved after invalid limit"),
        previous
    );
    unsafe { smk_engine_free(engine) };
}

#[test]
fn complete_resident_cache_replaces_a_corrupt_existing_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Example.jsx"), "alert('ok');").expect("script");
    let cache_path = temp.path().join("cache.json");
    let cache = cache_path.to_string_lossy().into_owned();
    let mut engine: *mut SmkEngine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    let root = temp.path().to_string_lossy().into_owned();
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &utf8_slice(&root), 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    unsafe { smk_scan_result_free(scan_result) };
    assert_eq!(
        unsafe { smk_engine_save_cache_file(engine, 0, utf8_slice(&cache)) },
        SmkStatus::Ok
    );

    std::fs::write(&cache_path, b"not a cache payload").expect("replace cache externally");
    assert_eq!(
        unsafe { smk_engine_save_cache_file(engine, 0, utf8_slice(&cache)) },
        SmkStatus::Ok
    );

    let mut restored: *mut SmkEngine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut restored) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_load_cache_file(restored, utf8_slice(&cache)) },
        SmkStatus::Ok
    );
    unsafe {
        smk_engine_free(restored);
        smk_engine_free(engine);
    }
}

#[test]
fn preserves_update_result_through_non_update_ffi_scan() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dist_path = temp.path().join("SCRIPTMETA.txt");
    let dist_url = url::Url::from_file_path(&dist_path).expect("dist url");
    std::fs::write(
        &dist_path,
        r#"
SCRIPTMETA-DIST-BEGIN
Script-ID: com.example.ffi.update.cache
Latest-Version: 2.0.0
SCRIPTMETA-DIST-END
"#,
    )
    .expect("dist");
    std::fs::write(
        temp.path().join("Example.jsx"),
        format!(
            r#"
// SCRIPTMETA-BEGIN
// Script-ID: com.example.ffi.update.cache
// Version: 1.0.0
// Meta-URL: {dist_url}
// SCRIPTMETA-END
"#
        ),
    )
    .expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = SmkUtf8Slice {
        ptr: path.as_ptr(),
        len: path.len(),
    };

    let mut update_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `update_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 1, &mut update_result) },
        SmkStatus::Ok
    );
    assert!(!update_result.is_null());
    let mut update_info = SmkUpdateCheckInfo::default();
    // SAFETY: `update_result` is live and `update_info` is writable.
    assert_eq!(
        unsafe { smk_scan_result_update_info(update_result, &mut update_info) },
        SmkStatus::Ok
    );
    assert_eq!(update_info.has_update_check, 1);
    // SAFETY: result handle was returned by this FFI crate and has not been freed.
    unsafe {
        smk_scan_result_free(update_result);
    }

    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());
    let mut preserved_info = SmkUpdateCheckInfo::default();
    // SAFETY: `scan_result` is live and `preserved_info` is writable.
    assert_eq!(
        unsafe { smk_scan_result_update_info(scan_result, &mut preserved_info) },
        SmkStatus::Ok
    );
    assert_eq!(preserved_info.has_update_check, 1);

    // SAFETY: handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
        smk_engine_free(engine);
    }
}

#[cfg(feature = "native-watch")]
#[test]
fn starts_and_polls_native_watcher_through_ffi() {
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Example.jsx"), "alert('ok');").expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = SmkUtf8Slice {
        ptr: path.as_ptr(),
        len: path.len(),
    };
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());
    // SAFETY: result handle was returned by this FFI crate and has not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
    }

    // SAFETY: `engine` is live and already has roots from the scan above.
    assert_eq!(unsafe { smk_engine_start_watching(engine) }, SmkStatus::Ok);

    let mut requires_restart = 1_u8;
    assert_eq!(
        unsafe { smk_engine_watcher_requires_restart(engine, &mut requires_restart) },
        SmkStatus::Ok
    );
    assert_eq!(requires_restart, 0);
    assert_eq!(
        unsafe { smk_engine_set_visible_root(engine, SmkUtf8Slice::default(), 0) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_watcher_requires_restart(engine, &mut requires_restart) },
        SmkStatus::Ok
    );
    assert_eq!(
        requires_restart, 0,
        "clearing visible root under AllRegistered must not restart the watcher"
    );

    let mut changed = 0_u8;
    let mut changed_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live and output pointers are writable.
    assert_eq!(
        unsafe { smk_engine_poll_watcher_scan(engine, &mut changed, &mut changed_result) },
        SmkStatus::Ok
    );
    assert_eq!(changed, 1);
    assert!(!changed_result.is_null());
    // SAFETY: result handle was returned by this FFI crate and is still live.
    unsafe { smk_scan_result_free(changed_result) };

    // SAFETY: `engine` is live.
    assert_eq!(unsafe { smk_engine_stop_watching(engine) }, SmkStatus::Ok);

    // SAFETY: handle was returned by this FFI crate and has not been freed.
    unsafe {
        smk_engine_free(engine);
    }
}

#[cfg(feature = "native-watch")]
#[test]
fn empty_watch_plan_is_rejected_and_live_reconfiguration_is_atomic() {
    let mut empty_engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut empty_engine) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_start_watching(empty_engine) },
        SmkStatus::EngineError
    );
    unsafe { smk_engine_free(empty_engine) };

    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Watched.jsx"), "alert('watched');").expect("script");
    let path = temp.path().to_string_lossy().into_owned();
    let root = SmkRootRegistration {
        root_id: utf8_slice("watched"),
        path: utf8_slice(&path),
        display_name: SmkUtf8Slice::default(),
        purpose: 3,
        watch_policy: 2,
        cache_policy: 3,
        refresh_policy: 2,
        priority: 1,
    };
    let mut engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_set_roots(engine, &root, 1) },
        SmkStatus::Ok
    );
    assert_eq!(unsafe { smk_engine_start_watching(engine) }, SmkStatus::Ok);

    assert_eq!(
        unsafe { smk_engine_set_roots(engine, ptr::null(), 0) },
        SmkStatus::EngineError
    );
    let mut result = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_scan_registered_roots(engine, 2, 0, &mut result) },
        SmkStatus::Ok
    );
    let mut roots = SmkRootSnapshotSlice::default();
    assert_eq!(
        unsafe { smk_scan_result_roots(result, &mut roots) },
        SmkStatus::Ok
    );
    assert_eq!(
        roots.len, 1,
        "failed watcher replacement must preserve roots"
    );
    assert_eq!(
        unsafe { smk_engine_stop_watching(engine) },
        SmkStatus::Ok,
        "failed watcher replacement must preserve the active watcher"
    );
    unsafe {
        smk_scan_result_free(result);
        smk_engine_free(engine);
    }
}

#[cfg(feature = "native-watch")]
#[test]
fn notifies_when_native_watcher_receives_change() {
    extern "C" fn watch_callback(context: *mut c_void) {
        if context.is_null() {
            return;
        }
        // SAFETY: the test passes a live `AtomicUsize` pointer and keeps it
        // alive until after the watcher is stopped.
        let counter = unsafe { &*(context as *const AtomicUsize) };
        counter.fetch_add(1, Ordering::SeqCst);
    }

    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("Example.jsx"), "alert('ok');").expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let path = temp.path().to_string_lossy().into_owned();
    let path_slice = SmkUtf8Slice {
        ptr: path.as_ptr(),
        len: path.len(),
    };
    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slice is valid for the call, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folders(engine, &path_slice, 1, 0, &mut scan_result) },
        SmkStatus::Ok
    );
    assert!(!scan_result.is_null());
    // SAFETY: result handle was returned by this FFI crate and has not been freed.
    unsafe {
        smk_scan_result_free(scan_result);
    }

    let notification_count = AtomicUsize::new(0);
    // SAFETY: `engine` is live and already has roots from the scan above. The
    // context points to `notification_count`, which outlives the watcher.
    assert_eq!(
        unsafe {
            smk_engine_start_watching_with_callback(
                engine,
                Some(watch_callback),
                &notification_count as *const AtomicUsize as *mut c_void,
            )
        },
        SmkStatus::Ok
    );

    let mut initial_changed = 0_u8;
    let mut initial_result: *mut SmkScanResult = ptr::null_mut();
    assert_eq!(
        unsafe {
            smk_engine_poll_watcher_scan_dirty_only(
                engine,
                &mut initial_changed,
                &mut initial_result,
            )
        },
        SmkStatus::Ok
    );
    assert_eq!(initial_changed, 1);
    assert!(!initial_result.is_null());
    unsafe { smk_scan_result_free(initial_result) };
    notification_count.store(0, Ordering::SeqCst);

    thread::sleep(Duration::from_millis(250));
    std::fs::write(temp.path().join("Added.jsx"), "alert('added');").expect("added");

    let deadline = Instant::now() + Duration::from_secs(5);
    while notification_count.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(notification_count.load(Ordering::SeqCst) > 0);

    let mut changed = 0_u8;
    let mut changed_result: *mut SmkScanResult = ptr::null_mut();
    while changed == 0 && Instant::now() < deadline {
        // SAFETY: `engine` is live and output pointers are writable.
        assert_eq!(
            unsafe {
                smk_engine_poll_watcher_scan_dirty_only(engine, &mut changed, &mut changed_result)
            },
            SmkStatus::Ok
        );
        if changed == 0 {
            thread::sleep(Duration::from_millis(50));
        }
    }
    assert_eq!(changed, 1);
    assert!(!changed_result.is_null());

    let mut change_info = SmkScanChangeInfo::default();
    // SAFETY: `changed_result` is live and `change_info` is writable.
    assert_eq!(
        unsafe { smk_scan_result_change_info(changed_result, &mut change_info) },
        SmkStatus::Ok
    );
    assert_eq!(change_info.has_change_summary, 1);
    assert!(change_info.added_count >= 1);

    // SAFETY: handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_scan_result_free(changed_result);
        smk_engine_stop_watching(engine);
        smk_engine_free(engine);
    }
}

#[cfg(feature = "native-watch")]
#[test]
fn progressive_reconciliation_delivers_user_initiated_roots_before_complete_state() {
    let user_root = tempfile::tempdir().expect("user root tempdir");
    let background_root = tempfile::tempdir().expect("background root tempdir");
    std::fs::write(user_root.path().join("User.jsx"), "alert('user');").expect("user script");
    std::fs::write(
        background_root.path().join("Background.jsx"),
        "alert('background');",
    )
    .expect("background script");

    let user_path = user_root.path().to_string_lossy().into_owned();
    let background_path = background_root.path().to_string_lossy().into_owned();
    let roots = [
        SmkRootRegistration {
            root_id: utf8_slice("background"),
            path: utf8_slice(&background_path),
            display_name: SmkUtf8Slice::default(),
            purpose: 0,
            watch_policy: 2,
            cache_policy: 1,
            refresh_policy: 2,
            priority: 2,
        },
        SmkRootRegistration {
            root_id: utf8_slice("user"),
            path: utf8_slice(&user_path),
            display_name: SmkUtf8Slice::default(),
            purpose: 0,
            watch_policy: 2,
            cache_policy: 1,
            refresh_policy: 2,
            priority: 1,
        },
    ];
    let mut engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_set_roots(engine, roots.as_ptr(), roots.len()) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_start_watching_with_callback_v2(engine, None, ptr::null_mut(), 1) },
        SmkStatus::Ok
    );

    let mut first_changed = 0_u8;
    let mut first_result = ptr::null_mut();
    assert_eq!(
        unsafe {
            smk_engine_poll_watcher_scan_dirty_only(engine, &mut first_changed, &mut first_result)
        },
        SmkStatus::Ok
    );
    assert_eq!(first_changed, 1);
    let mut first_roots = SmkRootSnapshotSlice::default();
    assert_eq!(
        unsafe { smk_scan_result_roots(first_result, &mut first_roots) },
        SmkStatus::Ok
    );
    let first_roots = unsafe { slice::from_raw_parts(first_roots.ptr, first_roots.len) };
    assert_eq!(first_roots.len(), 1);
    assert_eq!(utf8(first_roots[0].root_id), "user");
    let mut first_delivery = SmkWatchDeliveryInfo::default();
    assert_eq!(
        unsafe { smk_scan_result_watch_delivery_info(first_result, &mut first_delivery) },
        SmkStatus::Ok
    );
    assert_eq!(first_delivery.is_reconciliation, 1);
    assert_eq!(first_delivery.covers_all_watched_roots, 0);
    unsafe { smk_scan_result_free(first_result) };

    let mut final_changed = 0_u8;
    let mut final_result = ptr::null_mut();
    assert_eq!(
        unsafe {
            smk_engine_poll_watcher_scan_dirty_only(engine, &mut final_changed, &mut final_result)
        },
        SmkStatus::Ok
    );
    assert_eq!(final_changed, 1);
    let mut final_roots = SmkRootSnapshotSlice::default();
    assert_eq!(
        unsafe { smk_scan_result_roots(final_result, &mut final_roots) },
        SmkStatus::Ok
    );
    assert_eq!(final_roots.len, 2);
    let mut final_delivery = SmkWatchDeliveryInfo::default();
    assert_eq!(
        unsafe { smk_scan_result_watch_delivery_info(final_result, &mut final_delivery) },
        SmkStatus::Ok
    );
    assert_eq!(final_delivery.is_reconciliation, 1);
    assert_eq!(final_delivery.is_watch_update, 1);
    assert_eq!(final_delivery.covers_all_watched_roots, 1);

    unsafe {
        smk_scan_result_free(final_result);
        smk_engine_stop_watching(engine);
        smk_engine_free(engine);
    }
}

#[cfg(feature = "native-watch")]
#[test]
fn progressive_watcher_rejects_unknown_reconciliation_delivery_policy() {
    let mut engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe {
            smk_engine_start_watching_with_callback_v2(engine, None, ptr::null_mut(), u32::MAX)
        },
        SmkStatus::InvalidArgument
    );
    unsafe { smk_engine_free(engine) };
}

#[cfg(all(feature = "native-watch", target_os = "macos"))]
#[test]
fn dynamically_watches_unregistered_macos_alias_target_through_ffi() {
    extern "C" fn watch_callback(context: *mut c_void) {
        if context.is_null() {
            return;
        }
        let counter = unsafe { &*(context as *const AtomicUsize) };
        counter.fetch_add(1, Ordering::SeqCst);
    }

    let alias_root = tempfile::tempdir().expect("alias root tempdir");
    let target_root = tempfile::tempdir().expect("target root tempdir");
    std::fs::write(target_root.path().join("Initial.jsx"), "alert('initial');")
        .expect("initial script");
    let alias_path = alias_root.path().join("LinkedScripts");
    create_macos_alias(target_root.path(), &alias_path, true);

    let alias_root_path = alias_root.path().to_string_lossy().into_owned();
    let root = SmkRootRegistration {
        root_id: utf8_slice("alias-owner"),
        path: utf8_slice(&alias_root_path),
        display_name: utf8_slice("Alias owner"),
        purpose: 0,
        watch_policy: 2,
        cache_policy: 3,
        refresh_policy: 2,
        priority: 1,
    };
    let mut engine = ptr::null_mut();
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );
    assert_eq!(
        unsafe { smk_engine_set_roots(engine, &root, 1) },
        SmkStatus::Ok
    );
    let notification_count = AtomicUsize::new(0);
    assert_eq!(
        unsafe {
            smk_engine_start_watching_with_callback(
                engine,
                Some(watch_callback),
                &notification_count as *const AtomicUsize as *mut c_void,
            )
        },
        SmkStatus::Ok
    );
    assert_eq!(notification_count.load(Ordering::SeqCst), 1);

    for reconciliation_index in 0..2 {
        let mut changed = 0_u8;
        let mut result = ptr::null_mut();
        assert_eq!(
            unsafe { smk_engine_poll_watcher_scan_dirty_only(engine, &mut changed, &mut result) },
            SmkStatus::Ok
        );
        assert_eq!(
            changed, 1,
            "watch-plan reconciliation must be immediately pollable"
        );
        assert!(!result.is_null());
        unsafe { smk_scan_result_free(result) };
        if reconciliation_index == 0 {
            assert!(
                notification_count.load(Ordering::SeqCst) >= 2,
                "installing the discovered target must notify callback-driven clients"
            );
        }
    }

    let mut requires_restart = 1_u8;
    assert_eq!(
        unsafe { smk_engine_watcher_requires_restart(engine, &mut requires_restart) },
        SmkStatus::Ok
    );
    assert_eq!(
        requires_restart, 0,
        "the discovered alias target must already be installed in the live watcher"
    );

    notification_count.store(0, Ordering::SeqCst);
    thread::sleep(Duration::from_millis(250));
    let added_path = target_root.path().join("Added.jsx");
    std::fs::write(&added_path, "alert('added');").expect("added script");
    let expected_path = added_path.canonicalize().expect("added path");
    let deadline = Instant::now() + Duration::from_secs(5);
    while notification_count.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        notification_count.load(Ordering::SeqCst) > 0,
        "the dynamically installed watcher did not notify the client"
    );
    let mut observed = false;
    while Instant::now() < deadline {
        let mut changed = 0_u8;
        let mut result = ptr::null_mut();
        assert_eq!(
            unsafe { smk_engine_poll_watcher_scan_dirty_only(engine, &mut changed, &mut result) },
            SmkStatus::Ok
        );
        if changed == 0 {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        assert!(!result.is_null());
        let mut entries = SmkFileEntrySlice::default();
        assert_eq!(
            unsafe { smk_scan_result_file_entries(result, &mut entries) },
            SmkStatus::Ok
        );
        let entries = unsafe { slice::from_raw_parts(entries.ptr, entries.len) };
        observed = entries
            .iter()
            .any(|entry| utf8(entry.resolved_path) == expected_path.to_string_lossy());
        if observed {
            let mut roots = SmkRootSnapshotSlice::default();
            assert_eq!(
                unsafe { smk_scan_result_roots(result, &mut roots) },
                SmkStatus::Ok
            );
            let roots = unsafe { slice::from_raw_parts(roots.ptr, roots.len) };
            assert_eq!(
                roots
                    .iter()
                    .map(|root| utf8(root.root_id))
                    .collect::<Vec<_>>(),
                vec!["alias-owner"]
            );
        }
        unsafe { smk_scan_result_free(result) };
        if observed {
            break;
        }
    }
    assert!(
        observed,
        "a change inside an unregistered alias target was not delivered to its owner root"
    );

    unsafe {
        smk_engine_stop_watching(engine);
        smk_engine_free(engine);
    }
}

#[test]
fn stores_last_error_on_invalid_argument() {
    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let mut scan_result: *mut SmkScanResult = ptr::null_mut();
    // SAFETY: empty input is allowed as a checked invalid argument, and `scan_result` is writable.
    assert_eq!(
        unsafe { smk_engine_scan_folder(engine, ptr::null(), 0, &mut scan_result) },
        SmkStatus::InvalidArgument
    );
    assert!(scan_result.is_null());

    let mut error = SmkUtf8Slice {
        ptr: ptr::null(),
        len: 0,
    };
    // SAFETY: `engine` is live and `error` is a valid out pointer.
    assert_eq!(
        unsafe { smk_engine_last_error(engine, &mut error) },
        SmkStatus::Ok
    );
    assert_eq!(utf8(error), "folder path is empty");

    // SAFETY: `engine` was returned by this FFI crate and has not been freed.
    unsafe {
        smk_engine_free(engine);
    }
}

#[test]
fn writes_script_metadata_and_restores_backup_through_ffi() {
    let temp = tempfile::tempdir().expect("tempdir");
    let backup_root = temp.path().join("Backups");
    let script_path = temp.path().join("Example.jsx");
    std::fs::write(&script_path, "alert('before');\n").expect("script");

    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let file_path = script_path.to_string_lossy().into_owned();
    let backup_root_path = backup_root.to_string_lossy().into_owned();
    let script_id = "com.example.editkit";
    let version = "1.0.0";
    let name = "EditKit Example";
    let draft = SmkScriptMetadataDraft {
        script_id: utf8_slice(script_id),
        version: utf8_slice(version),
        name: utf8_slice(name),
        ..SmkScriptMetadataDraft::default()
    };
    let stale_fingerprint = "not-the-current-source-fingerprint";
    let stale_request = SmkScriptMetadataWriteRequest {
        file_path: utf8_slice(&file_path),
        backup_root_path: SmkUtf8Slice::default(),
        write_mode: 0,
        draft,
    };
    let mut stale_result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: `engine` is live, request slices are valid for this call, and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_write_script_metadata_file_if_unchanged(
                engine,
                &stale_request,
                utf8_slice(stale_fingerprint),
                &mut stale_result,
            )
        },
        SmkStatus::Conflict
    );
    assert!(stale_result.is_null());

    let request = SmkScriptMetadataWriteRequest {
        file_path: utf8_slice(&file_path),
        backup_root_path: utf8_slice(&backup_root_path),
        write_mode: 0,
        draft,
    };
    let mut edit_result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: `engine` is live, request slices are valid for this call, and output is writable.
    assert_eq!(
        unsafe { smk_engine_write_script_metadata_file(engine, &request, &mut edit_result) },
        SmkStatus::Ok
    );
    assert!(!edit_result.is_null());

    let mut write_result = SmkScriptMetadataFileWriteResult::default();
    // SAFETY: `edit_result` is live and output is writable.
    assert_eq!(
        unsafe { smk_edit_result_file_write_result(edit_result, &mut write_result) },
        SmkStatus::Ok
    );
    assert_eq!(utf8(write_result.operation), "inserted");
    assert_eq!(write_result.has_backup, 1);
    assert!(!utf8(write_result.backup.id).is_empty());
    let updated = std::fs::read_to_string(&script_path).expect("updated");
    assert!(updated.contains("SCRIPTMETA-BEGIN"));
    assert!(updated.contains("Script-ID=com.example.editkit"));
    // SAFETY: handle was returned by this FFI crate and has not been freed.
    unsafe {
        smk_edit_result_free(edit_result);
    }

    let mut generations_result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slices are valid for this call, and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_scriptmeta_backup_generations(
                engine,
                utf8_slice(&file_path),
                utf8_slice(&backup_root_path),
                &mut generations_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!generations_result.is_null());
    let mut generation_slice = SmkScriptMetaBackupGenerationSlice::default();
    // SAFETY: `generations_result` is live and output is writable.
    assert_eq!(
        unsafe { smk_edit_result_backup_generations(generations_result, &mut generation_slice) },
        SmkStatus::Ok
    );
    // SAFETY: the slice is borrowed from a live edit result.
    let generations = unsafe { slice::from_raw_parts(generation_slice.ptr, generation_slice.len) };
    assert!(generations.len() >= 2);
    let original_generation_id = generations
        .iter()
        .find(|generation| generation.is_current_file == 0)
        .map(|generation| utf8(generation.id))
        .expect("original generation");
    // SAFETY: handle was returned by this FFI crate and has not been freed.
    unsafe {
        smk_edit_result_free(generations_result);
    }

    let mut restore_result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: `engine` is live, path slices are valid for this call, and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_restore_scriptmeta_backup(
                engine,
                utf8_slice(&file_path),
                utf8_slice(&backup_root_path),
                utf8_slice(&original_generation_id),
                &mut restore_result,
            )
        },
        SmkStatus::Ok
    );
    assert!(!restore_result.is_null());
    let mut has_record = 0_u8;
    let mut record = SmkScriptMetaBackupRecord::default();
    // SAFETY: `restore_result` is live and output pointers are writable.
    assert_eq!(
        unsafe { smk_edit_result_backup_record(restore_result, &mut has_record, &mut record) },
        SmkStatus::Ok
    );
    assert_eq!(has_record, 1);
    assert_eq!(utf8(record.reason), "before_restore");
    let restored = std::fs::read_to_string(&script_path).expect("restored");
    assert!(!restored.contains("SCRIPTMETA-BEGIN"));
    assert!(restored.contains("alert('before');"));

    // SAFETY: handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_edit_result_free(restore_result);
        smk_engine_free(engine);
    }
}

#[test]
fn renders_distribution_metadata_through_ffi() {
    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let script_id = "com.example.dist";
    let version = "2.0.0";
    let latest_url = "https://example.com/SCRIPTMETA.txt";
    let records = [SmkDistributionMetadataDraft {
        script_id: utf8_slice(script_id),
        version: utf8_slice(version),
        latest_url: utf8_slice(latest_url),
        ..SmkDistributionMetadataDraft::default()
    }];
    let mut result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: `engine` is live, records are valid for this call, and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_render_distribution_metadata(engine, records.as_ptr(), 1, &mut result)
        },
        SmkStatus::Ok
    );
    assert!(!result.is_null());
    let mut text = SmkUtf8Slice::default();
    // SAFETY: `result` is live and output is writable.
    assert_eq!(
        unsafe { smk_edit_result_text(result, &mut text) },
        SmkStatus::Ok
    );
    let text = utf8(text);
    assert!(text.contains("SCRIPTMETA-DIST-BEGIN"));
    assert!(text.contains("Script-ID=com.example.dist"));
    assert!(text.contains("Latest-URL=https://example.com/SCRIPTMETA.txt"));

    // SAFETY: handles were returned by this FFI crate and have not been freed.
    unsafe {
        smk_edit_result_free(result);
        smk_engine_free(engine);
    }
}

#[test]
fn ffi_generates_and_verifies_edit_password_sha256() {
    let mut engine: *mut SmkEngine = ptr::null_mut();
    // SAFETY: `engine` is a valid out pointer for the duration of this call.
    assert_eq!(
        unsafe { smk_engine_create_default(&mut engine) },
        SmkStatus::Ok
    );

    let mut result: *mut SmkEditResult = ptr::null_mut();
    // SAFETY: `engine` is live and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_generate_edit_password_sha256(engine, utf8_slice("secret"), &mut result)
        },
        SmkStatus::Ok
    );
    assert!(!result.is_null());

    let mut stored = SmkUtf8Slice::default();
    // SAFETY: `result` is live and output is writable.
    assert_eq!(
        unsafe { smk_edit_result_text(result, &mut stored) },
        SmkStatus::Ok
    );

    let stored_text = unsafe {
        std::str::from_utf8_unchecked(std::slice::from_raw_parts(stored.ptr, stored.len))
    };
    let mut is_match = 0;
    // SAFETY: `engine` is live and output is writable.
    assert_eq!(
        unsafe {
            smk_engine_verify_edit_password_sha256(
                engine,
                utf8_slice("secret"),
                utf8_slice(stored_text),
                &mut is_match,
            )
        },
        SmkStatus::Ok
    );
    assert_eq!(is_match, 1);

    assert_eq!(
        unsafe {
            smk_engine_verify_edit_password_sha256(
                engine,
                utf8_slice("secret"),
                utf8_slice("invalid"),
                &mut is_match,
            )
        },
        SmkStatus::InvalidArgument
    );

    // SAFETY: result and engine were returned by this crate and are live.
    unsafe {
        smk_edit_result_free(result);
        smk_engine_free(engine);
    }
}

fn utf8(value: SmkUtf8Slice) -> String {
    if value.ptr.is_null() || value.len == 0 {
        return String::new();
    }
    // SAFETY: tests only read slices returned by live FFI handles.
    let bytes = unsafe { slice::from_raw_parts(value.ptr, value.len) };
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

fn utf8_slice(value: &str) -> SmkUtf8Slice {
    SmkUtf8Slice {
        ptr: value.as_ptr(),
        len: value.len(),
    }
}

#[cfg(all(target_os = "macos", feature = "native-watch"))]
fn create_macos_alias(target: &std::path::Path, alias_path: &std::path::Path, is_directory: bool) {
    use objc2_foundation::{NSURL, NSURLBookmarkCreationOptions};

    let target_url = if is_directory {
        NSURL::from_directory_path(target)
    } else {
        NSURL::from_file_path(target)
    }
    .expect("target NSURL");
    let alias_url = NSURL::from_file_path(alias_path).expect("alias NSURL");
    let bookmark_data = target_url
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            NSURLBookmarkCreationOptions::SuitableForBookmarkFile,
            None,
            None,
        )
        .expect("bookmark data");
    NSURL::writeBookmarkData_toURL_options_error(&bookmark_data, &alias_url, 0)
        .expect("write alias");
}

extern "C" fn collect_progress_phase(progress: *const SmkUpdateProgress, context: *mut c_void) {
    if progress.is_null() || context.is_null() {
        return;
    }
    // SAFETY: the test passes a live `Vec<String>` context for the duration of the callback.
    let phases = unsafe { &mut *context.cast::<Vec<String>>() };
    // SAFETY: the callback receives a live progress pointer for this call.
    let progress = unsafe { &*progress };
    phases.push(utf8(progress.phase));
    assert!(progress.completed_items <= progress.total_items);
}

struct CancelProgressContext {
    engine: *mut SmkEngine,
    phases: Vec<String>,
}

extern "C" fn cancel_from_progress(progress: *const SmkUpdateProgress, context: *mut c_void) {
    if progress.is_null() || context.is_null() {
        return;
    }
    let context = unsafe { &mut *context.cast::<CancelProgressContext>() };
    let progress = unsafe { &*progress };
    let phase = utf8(progress.phase);
    context.phases.push(phase.clone());
    if phase == "started" {
        assert_eq!(
            unsafe { smk_engine_cancel_current_operation(context.engine) },
            SmkStatus::Ok
        );
    }
}
