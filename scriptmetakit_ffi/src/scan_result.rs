use super::*;

impl SmkScanResult {
    pub(super) fn from_scan_result(
        scan_result: ScanResult,
        update_result: Option<Arc<UpdateCheckResult>>,
    ) -> Self {
        let update_result = update_result
            .as_deref()
            .or(scan_result.update_check_result.as_deref());
        let file_entry_capacity = total_file_entry_count(&scan_result);
        let mut result = Self {
            string_storage: Vec::new(),
            string_index: BTreeMap::new(),
            custom_metadata_values: Vec::new(),
            custom_metadata_ranges: Default::default(),
            preferred_languages: Vec::new(),
            metadata_tags: Vec::new(),
            metadata_diagnostics: Vec::new(),
            item_presentations: Vec::new(),
            file_item_presentations: Vec::new(),
            file_entry_presentations: Vec::new(),
            candidate_presentations: Vec::new(),
            presentation_index: BTreeMap::new(),
            catalog_info: SmkCatalogInfo::default(),
            registered_root_signatures: scan_result
                .catalog_snapshot
                .as_ref()
                .map_or_else(Vec::new, |snapshot| {
                    Vec::with_capacity(snapshot.candidate_cache.registered_roots.len())
                }),
            roots: Vec::with_capacity(scan_result.roots.len()),
            root_revisions: Vec::with_capacity(scan_result.roots.len()),
            file_lists: Vec::with_capacity(scan_result.file_list_snapshots.len()),
            file_list_details: Vec::with_capacity(scan_result.file_list_snapshots.len()),
            file_list_directory_state_ranges: Vec::with_capacity(
                scan_result.file_list_snapshots.len(),
            ),
            file_entries: Vec::with_capacity(file_entry_capacity),
            directory_states: Vec::with_capacity(
                scan_result
                    .file_list_snapshots
                    .iter()
                    .map(|snapshot| snapshot.directory_states.len())
                    .sum(),
            ),
            items: scan_result
                .catalog_snapshot
                .as_ref()
                .map_or_else(Vec::new, |snapshot| {
                    Vec::with_capacity(snapshot.all_items.len())
                }),
            file_items: scan_result
                .catalog_snapshot
                .as_ref()
                .map_or_else(Vec::new, |snapshot| {
                    Vec::with_capacity(snapshot.file_items.len())
                }),
            candidate_records: scan_result
                .catalog_snapshot
                .as_ref()
                .map_or_else(Vec::new, |snapshot| {
                    Vec::with_capacity(snapshot.candidate_cache.records.len())
                }),
            update_info: SmkUpdateCheckInfo::default(),
            update_statuses: Vec::new(),
            update_resolutions: Vec::new(),
            update_failures: Vec::new(),
            update_errors: Vec::new(),
            latest_url_history_urls: Vec::new(),
            change_info: SmkScanChangeInfo::default(),
            file_entry_changes: Vec::new(),
            operation_info: SmkOperationInfo::default(),
            update_operation_info: SmkOperationInfo::default(),
            file_issues: Vec::with_capacity(scan_result.file_issues.len()),
            watch_info: SmkWatchChangeInfo::default(),
            watch_delivery_info: SmkWatchDeliveryInfo {
                is_watch_update: bool_byte(
                    scan_result.watch_change_batch.is_some() || scan_result.watch_reconciliation,
                ),
                is_reconciliation: bool_byte(scan_result.watch_reconciliation),
                covers_all_watched_roots: bool_byte(scan_result.watch_covers_all_roots),
            },
            watch_events: Vec::new(),
            ignored_watch_paths: Vec::new(),
            watch_rename_candidates: Vec::new(),
            watch_rescan_targets: Vec::new(),
        };

        for language in scan_result.preferred_languages.as_slice() {
            let value = result.push_string(Some(language));
            result.preferred_languages.push(value);
        }
        let root_indices: BTreeMap<_, _> = scan_result
            .roots
            .iter()
            .enumerate()
            .map(|(index, root)| (root.root_id.as_ref(), index))
            .collect();
        for root in &scan_result.roots {
            result.push_root(root);
        }
        result.operation_info = result.operation(&scan_result.operation);
        for issue in &scan_result.file_issues {
            result.push_file_issue(issue);
        }

        for snapshot in &scan_result.file_list_snapshots {
            result.push_file_list(snapshot, &root_indices);
        }

        if let Some(snapshot) = scan_result.catalog_snapshot.as_ref() {
            result.push_catalog_info(snapshot);
            let mut all_item_indices = BTreeMap::new();
            for item in &snapshot.all_items {
                let item_key = std::sync::Arc::as_ptr(item) as usize;
                let item_index = result.items.len();
                result.push_script_item(item);
                all_item_indices.insert(item_key, item_index);
            }
            for item in &snapshot.file_items {
                let item_key = std::sync::Arc::as_ptr(item) as usize;
                if let Some(item_index) = all_item_indices.get(&item_key) {
                    result.file_items.push(result.items[*item_index]);
                    let custom_range = result.custom_metadata_ranges[0]
                        .get(*item_index)
                        .copied()
                        .unwrap_or_default();
                    result.push_custom_metadata_range(
                        1,
                        result.file_item_presentations.len(),
                        custom_range,
                    );
                    result
                        .file_item_presentations
                        .push(result.item_presentations[*item_index]);
                } else {
                    result.push_file_script_item(item);
                }
            }
            for record in &snapshot.candidate_cache.records {
                result.push_candidate_record(record);
            }
        }

        if let Some(change_summary) = scan_result.change_summary.as_ref() {
            result.push_change_summary(change_summary);
        }
        if let Some(batch) = scan_result.watch_change_batch.as_ref() {
            result.push_watch_change_batch(batch);
        }

        if let Some(update_result) = update_result {
            result.push_update_result(update_result);
        }

        result.finish_string_storage();
        result.presentation_index.clear();
        result
    }

    pub(super) fn from_update_result(update_result: &UpdateCheckResult) -> Self {
        let mut result = Self {
            string_storage: Vec::new(),
            string_index: BTreeMap::new(),
            custom_metadata_values: Vec::new(),
            custom_metadata_ranges: Default::default(),
            preferred_languages: Vec::new(),
            metadata_tags: Vec::new(),
            metadata_diagnostics: Vec::new(),
            item_presentations: Vec::new(),
            file_item_presentations: Vec::new(),
            file_entry_presentations: Vec::new(),
            candidate_presentations: Vec::new(),
            presentation_index: BTreeMap::new(),
            catalog_info: SmkCatalogInfo::default(),
            registered_root_signatures: Vec::new(),
            roots: Vec::new(),
            root_revisions: Vec::new(),
            file_lists: Vec::new(),
            file_list_details: Vec::new(),
            file_list_directory_state_ranges: Vec::new(),
            file_entries: Vec::new(),
            directory_states: Vec::new(),
            items: Vec::new(),
            file_items: Vec::new(),
            candidate_records: Vec::new(),
            update_info: SmkUpdateCheckInfo::default(),
            update_statuses: Vec::new(),
            update_resolutions: Vec::new(),
            update_failures: Vec::new(),
            update_errors: Vec::new(),
            latest_url_history_urls: Vec::new(),
            change_info: SmkScanChangeInfo::default(),
            file_entry_changes: Vec::new(),
            operation_info: SmkOperationInfo::default(),
            update_operation_info: SmkOperationInfo::default(),
            file_issues: Vec::new(),
            watch_info: SmkWatchChangeInfo::default(),
            watch_delivery_info: SmkWatchDeliveryInfo::default(),
            watch_events: Vec::new(),
            ignored_watch_paths: Vec::new(),
            watch_rename_candidates: Vec::new(),
            watch_rescan_targets: Vec::new(),
        };
        result.push_update_result(update_result);
        result.operation_info = result.update_operation_info;
        result.finish_string_storage();
        result.presentation_index.clear();
        result
    }

    fn push_root(&mut self, root: &RootSnapshot) {
        let root_index = self.roots.len();
        let (has_last_loaded_at, last_loaded_at) = optional_u64(root.last_loaded_at);
        let (has_last_event_at, last_event_at) = optional_u64(root.last_event_at);
        let ffi_root = SmkRootSnapshot {
            root_id: self.push_string(Some(root.root_id.as_ref())),
            path: self.push_path(&root.path),
            status: static_slice(root_status(root.status)),
            is_dirty: bool_byte(root.is_dirty),
            has_last_loaded_at,
            last_loaded_at,
            has_last_event_at,
            last_event_at,
            item_count: root.item_count,
            error_code: self.push_string(root.error.as_ref().map(|error| error.code.as_str())),
            error_message: self
                .push_string(root.error.as_ref().map(|error| error.message.as_str())),
        };
        self.roots.push(ffi_root);
        let workspace_epoch = self.push_string(Some(&root.state_revision.workspace_epoch));
        self.root_revisions.push(SmkRootSnapshotRevision {
            root_index,
            workspace_epoch,
            sequence: root.state_revision.sequence,
        });
    }

    fn push_catalog_info(&mut self, snapshot: &ScriptMetaCatalogSnapshot) {
        let source_revision = snapshot.source_revision.to_string();
        self.catalog_info = SmkCatalogInfo {
            has_catalog: 1,
            source_revision: self.push_string(Some(source_revision.as_str())),
            candidate_cache_schema_version: snapshot.candidate_cache.schema_version,
            candidate_cache_built_at: snapshot.candidate_cache.built_at,
        };
        for signature in &snapshot.candidate_cache.registered_roots {
            let ffi_signature = SmkRegisteredRootSignature {
                root_id: self.push_string(Some(signature.root_id.as_ref())),
                path: self.push_path(&signature.path),
            };
            self.registered_root_signatures.push(ffi_signature);
        }
    }

    fn operation(&mut self, operation: &OperationSummary) -> SmkOperationInfo {
        SmkOperationInfo {
            status: static_slice(operation_status(operation.status)),
            total_units: operation.total_units,
            completed_units: operation.completed_units,
            failed_units: operation.failed_units,
            cancelled: bool_byte(operation.cancelled),
            timed_out: bool_byte(operation.timed_out),
            reason_code: self.push_string(operation.reason_code.as_deref()),
            message: self.push_string(operation.message.as_deref()),
        }
    }

    fn push_file_issue(&mut self, issue: &FileIssue) {
        let ffi_issue = SmkFileIssue {
            has_root_id: bool_byte(issue.root_id.is_some()),
            root_id: self.push_string(issue.root_id.as_deref()),
            path: self.push_path(&issue.path),
            code: self.push_string(Some(issue.code.as_str())),
            message: self.push_string(Some(issue.message.as_str())),
            path_kind: self.push_string(issue.path_kind.as_deref()),
            resolution_status: self.push_string(issue.resolution_status.as_deref()),
            is_directory: bool_byte(issue.is_directory),
        };
        self.file_issues.push(ffi_issue);
    }

    fn push_file_list(
        &mut self,
        snapshot: &FileListSnapshot,
        root_indices: &BTreeMap<&str, usize>,
    ) {
        let first_child_index = self.file_entries.len();
        let child_count = snapshot
            .children
            .as_ref()
            .map_or(0, |children| self.push_file_entries(children));
        let first_directory_state_index = self.directory_states.len();
        for (path, state) in &snapshot.directory_states {
            let ffi_state = self.directory_state(path, state);
            self.directory_states.push(ffi_state);
        }
        let directory_state_count = self.directory_states.len() - first_directory_state_index;
        self.file_list_directory_state_ranges
            .push(SmkFileListDirectoryStateRange {
                first_directory_state_index,
                directory_state_count,
            });
        let root_index = root_indices
            .get(snapshot.root.root_id.as_ref())
            .copied()
            .unwrap_or(usize::MAX);
        let file_list_index = self.file_lists.len();
        self.file_lists.push(SmkFileListSnapshot {
            root_index,
            first_child_index,
            child_count,
            truncated: bool_byte(snapshot.truncated),
        });
        let workspace_epoch = self.push_string(Some(&snapshot.content_revision.workspace_epoch));
        self.file_list_details.push(SmkFileListSnapshotDetails {
            file_list_index,
            has_children: bool_byte(snapshot.children.is_some()),
            workspace_epoch,
            content_sequence: snapshot.content_revision.sequence,
        });
    }

    fn directory_state(&mut self, path: &str, state: &DirectoryState) -> SmkDirectoryStateEntry {
        let (has_modification_time_millis, modification_time_millis) =
            optional_u64(state.modification_time_millis);
        SmkDirectoryStateEntry {
            path: self.push_string(Some(path)),
            has_modification_time_millis,
            modification_time_millis,
            child_count: state.child_count,
            child_fingerprint: state.child_fingerprint,
            has_identity: bool_byte(state.identity.is_some()),
            identity: state
                .identity
                .as_ref()
                .map(|identity| self.file_identity(identity))
                .unwrap_or_default(),
        }
    }

    fn push_file_entries(&mut self, entries: &[FileSystemEntry]) -> usize {
        let first_entry_index = self.file_entries.len();
        for entry in entries {
            let scriptmeta_item = entry
                .scriptmeta_item
                .as_ref()
                .map(|item| self.script_item(item))
                .unwrap_or_default();
            let ffi_entry = SmkFileEntry {
                display_path: self.push_path(&entry.display_path),
                resolved_path: self.push_path(&entry.resolved_path),
                path_kind: static_slice(entry.path_kind.as_str()),
                resolution_status: static_slice(entry.resolution_status.as_str()),
                resolution_message: self.push_string(entry.resolution_message.as_deref()),
                is_directory: bool_byte(entry.is_directory),
                has_file_size: bool_byte(entry.file_size.is_some()),
                file_size: entry.file_size.unwrap_or_default(),
                has_content_modified_at: bool_byte(entry.content_modified_at.is_some()),
                content_modified_at: entry.content_modified_at.unwrap_or_default(),
                has_identity: bool_byte(entry.identity.is_some()),
                identity: entry
                    .identity
                    .as_ref()
                    .map(|identity| self.file_identity(identity))
                    .unwrap_or_default(),
                runtime_kind: entry.runtime_kind.map_or_else(SmkUtf8Slice::empty, |kind| {
                    static_slice(script_runtime_kind(kind))
                }),
                shebang: self.push_string(entry.shebang.as_deref()),
                has_scriptmeta: bool_byte(entry.has_scriptmeta),
                has_scriptmeta_edit_password: bool_byte(entry.has_scriptmeta_edit_password),
                is_file_locked: bool_byte(entry.is_file_locked),
                is_read_only: bool_byte(entry.is_read_only),
                can_edit_scriptmeta: bool_byte(entry.can_edit_scriptmeta),
                can_append_scriptmeta: bool_byte(entry.can_append_scriptmeta),
                scriptmeta_edit_state: static_slice(entry.scriptmeta_edit_state.as_str()),
                has_scriptmeta_item: bool_byte(entry.scriptmeta_item.is_some()),
                scriptmeta_item,
                first_child_index: 0,
                child_count: 0,
            };
            let presentation = entry
                .scriptmeta_item
                .as_ref()
                .map(|item| self.metadata_presentation(item))
                .unwrap_or_default();
            self.push_custom_metadata_range(2, self.file_entry_presentations.len(), presentation.1);
            self.file_entry_presentations.push(presentation.0);
            self.file_entries.push(ffi_entry);
        }

        for (offset, entry) in entries.iter().enumerate() {
            let entry_index = first_entry_index + offset;
            let first_child_index = self.file_entries.len();
            let child_count = self.push_file_entries(&entry.children);
            self.file_entries[entry_index].first_child_index = first_child_index;
            self.file_entries[entry_index].child_count = child_count;
        }
        entries.len()
    }

    fn push_script_item(&mut self, item: &ScriptMetaItem) {
        let ffi_item = self.script_item(item);
        self.items.push(ffi_item);
        let presentation = self.metadata_presentation(item);
        self.push_custom_metadata_range(0, self.item_presentations.len(), presentation.1);
        self.item_presentations.push(presentation.0);
    }

    fn push_file_script_item(&mut self, item: &ScriptMetaItem) {
        let ffi_item = self.script_item(item);
        self.file_items.push(ffi_item);
        let presentation = self.metadata_presentation(item);
        self.push_custom_metadata_range(1, self.file_item_presentations.len(), presentation.1);
        self.file_item_presentations.push(presentation.0);
    }

    fn script_item(&mut self, item: &ScriptMetaItem) -> SmkScriptItem {
        SmkScriptItem {
            root_id: self.push_string(Some(item.root_id.as_ref())),
            file_path: self.push_path(&item.file_path),
            identity_path: self.push_path(&item.identity_path),
            runtime_kind: item.runtime_kind.map_or_else(SmkUtf8Slice::empty, |kind| {
                static_slice(script_runtime_kind(kind))
            }),
            shebang: self.push_string(item.shebang.as_deref()),
            script_id: self.push_string(Some(item.script_id.as_str())),
            version: self.push_string(item.version.as_deref()),
            name: self.push_string(item.name.as_deref()),
            description: self.push_string(item.description.as_deref()),
            target_app: self.push_string(item.target_app.as_deref()),
            min_target_version: self.push_string(item.min_target_version.as_deref()),
            meta_url: self.push_url(item.meta_url.as_ref()),
            author: self.push_string(item.author.as_deref()),
            release_date: self.push_string(item.release_date.as_deref()),
            edit_password_sha256: self.push_string(item.edit_password_sha256.as_deref()),
            has_scriptmeta: bool_byte(item.has_scriptmeta),
            has_scriptmeta_edit_password: bool_byte(item.has_scriptmeta_edit_password),
            is_file_locked: bool_byte(item.is_file_locked),
            is_read_only: bool_byte(item.is_read_only),
            can_edit_scriptmeta: bool_byte(item.can_edit_scriptmeta),
            can_append_scriptmeta: bool_byte(item.can_append_scriptmeta),
            scriptmeta_edit_state: static_slice(item.scriptmeta_edit_state.as_str()),
        }
    }

    fn push_custom_metadata_range(
        &mut self,
        collection: usize,
        index: usize,
        range: SmkCustomMetadataRange,
    ) {
        let ranges = &mut self.custom_metadata_ranges[collection];
        if range.value_count != 0 || !ranges.is_empty() {
            ranges.resize(index, SmkCustomMetadataRange::default());
            ranges.push(range);
        }
    }

    fn metadata_presentation(
        &mut self,
        item: &ScriptMetaItem,
    ) -> (SmkMetadataPresentation, SmkCustomMetadataRange) {
        let key = std::ptr::from_ref(item) as usize;
        if let Some(value) = self.presentation_index.get(&key) {
            return *value;
        }
        let value = &item.presentation;
        let first_value_index = self.custom_metadata_values.len();
        for (key, values) in &value.custom_fields {
            let key = self.push_string(Some(key));
            for value in values {
                let value = self.push_string(Some(value));
                self.custom_metadata_values
                    .push(SmkCustomMetadataValue { key, value });
            }
        }
        let custom_range = SmkCustomMetadataRange {
            first_value_index,
            value_count: self.custom_metadata_values.len() - first_value_index,
        };
        let first_tag_index = self.metadata_tags.len();
        for tag in &value.tags {
            let tag = self.push_string(Some(tag));
            self.metadata_tags.push(tag);
        }
        let first_diagnostic_index = self.metadata_diagnostics.len();
        for diagnostic in &value.diagnostics {
            let diagnostic = SmkMetadataDiagnostic {
                code: self.push_string(Some(&diagnostic.code)),
                field: self.push_string(Some(&diagnostic.field)),
                language: self.push_string(diagnostic.language.as_deref()),
                line: diagnostic.line.unwrap_or_default(),
                has_line: bool_byte(diagnostic.line.is_some()),
            };
            self.metadata_diagnostics.push(diagnostic);
        }
        let presentation = SmkMetadataPresentation {
            default_language: self.push_string(value.default_language.as_deref()),
            name_language: self.push_string(value.name_language.as_deref()),
            author_language: self.push_string(value.author_language.as_deref()),
            description_language: self.push_string(value.description_language.as_deref()),
            first_tag_index,
            tag_count: self.metadata_tags.len() - first_tag_index,
            first_diagnostic_index,
            diagnostic_count: self.metadata_diagnostics.len() - first_diagnostic_index,
        };
        self.presentation_index
            .insert(key, (presentation, custom_range));
        (presentation, custom_range)
    }

    fn push_candidate_record(&mut self, record: &CandidateRecord) {
        let ffi_record = self.candidate_record(record);
        self.candidate_records.push(ffi_record);
        let presentation = record
            .item
            .as_ref()
            .map(|item| self.metadata_presentation(item))
            .unwrap_or_default();
        self.push_custom_metadata_range(3, self.candidate_presentations.len(), presentation.1);
        self.candidate_presentations.push(presentation.0);
    }

    fn candidate_record(&mut self, record: &CandidateRecord) -> SmkCandidateRecord {
        let (has_file_size, file_size) = optional_u64(record.file_size);
        let (has_content_modified_at, content_modified_at) =
            optional_u64(record.content_modified_at);
        let item = record
            .item
            .as_ref()
            .map(|item| self.script_item(item))
            .unwrap_or_default();
        SmkCandidateRecord {
            root_id: self.push_string(Some(record.root_id.as_ref())),
            root_path: self.push_path(&record.root_path),
            file_path: self.push_path(&record.file_path),
            identity_path: self.push_path(&record.identity_path),
            path_kind: static_slice(record.path_kind.as_str()),
            resolution_status: static_slice(record.resolution_status.as_str()),
            resolution_message: self.push_string(record.resolution_message.as_deref()),
            runtime_kind: record
                .runtime_kind
                .map_or_else(SmkUtf8Slice::empty, |kind| {
                    static_slice(script_runtime_kind(kind))
                }),
            shebang: self.push_string(record.shebang.as_deref()),
            has_scriptmeta: bool_byte(record.has_scriptmeta),
            has_scriptmeta_edit_password: bool_byte(record.has_scriptmeta_edit_password),
            is_file_locked: bool_byte(record.is_file_locked),
            is_read_only: bool_byte(record.is_read_only),
            can_edit_scriptmeta: bool_byte(record.can_edit_scriptmeta),
            can_append_scriptmeta: bool_byte(record.can_append_scriptmeta),
            scriptmeta_edit_state: static_slice(record.scriptmeta_edit_state.as_str()),
            has_file_size,
            file_size,
            has_content_modified_at,
            content_modified_at,
            has_item: bool_byte(record.item.is_some()),
            item,
        }
    }

    fn push_change_summary(&mut self, summary: &ScanChangeSummary) {
        self.change_info = SmkScanChangeInfo {
            has_change_summary: 1,
            added_count: summary.added_count,
            removed_count: summary.removed_count,
            modified_count: summary.modified_count,
        };
        self.file_entry_changes.reserve(summary.changes.len());
        for change in &summary.changes {
            self.push_file_entry_change(change);
        }
    }

    fn push_file_entry_change(&mut self, change: &FileEntryChange) {
        let entry = SmkFileEntryChange {
            root_id: self.push_string(Some(change.root_id.as_ref())),
            kind: static_slice(file_entry_change_kind(change.kind)),
            display_path: self.push_path(&change.display_path),
            resolved_path: self.push_path(&change.resolved_path),
            path_kind: static_slice(change.path_kind.as_str()),
            resolution_status: static_slice(change.resolution_status.as_str()),
            resolution_message: self.push_string(change.resolution_message.as_deref()),
            is_directory: bool_byte(change.is_directory),
            has_file_size: bool_byte(change.file_size.is_some()),
            file_size: change.file_size.unwrap_or_default(),
            has_content_modified_at: bool_byte(change.content_modified_at.is_some()),
            content_modified_at: change.content_modified_at.unwrap_or_default(),
            has_identity: bool_byte(change.identity.is_some()),
            identity: change
                .identity
                .as_ref()
                .map(|identity| self.file_identity(identity))
                .unwrap_or_default(),
            runtime_kind: change
                .runtime_kind
                .map_or_else(SmkUtf8Slice::empty, |kind| {
                    static_slice(script_runtime_kind(kind))
                }),
            shebang: self.push_string(change.shebang.as_deref()),
            has_scriptmeta: bool_byte(change.has_scriptmeta),
            has_scriptmeta_edit_password: bool_byte(change.has_scriptmeta_edit_password),
            is_file_locked: bool_byte(change.is_file_locked),
            is_read_only: bool_byte(change.is_read_only),
            can_edit_scriptmeta: bool_byte(change.can_edit_scriptmeta),
            can_append_scriptmeta: bool_byte(change.can_append_scriptmeta),
            scriptmeta_edit_state: static_slice(change.scriptmeta_edit_state.as_str()),
        };
        self.file_entry_changes.push(entry);
    }

    fn push_watch_change_batch(&mut self, batch: &RootChangeBatch) {
        let rescan_target_count = batch
            .affected_roots
            .iter()
            .map(|root| root.rescan_targets.len())
            .sum();
        self.watch_info = SmkWatchChangeInfo {
            has_watch_change: 1,
            overflowed: bool_byte(batch.overflowed),
            path_count: batch.paths.len(),
            affected_root_count: batch.affected_roots.len(),
            event_count: batch.events.len(),
            ignored_path_count: batch.ignored_paths.len(),
            rename_candidate_count: batch.rename_candidates.len(),
            rescan_target_count,
        };
        for event in &batch.events {
            let event = self.watch_event(event);
            self.watch_events.push(event);
        }
        for ignored in &batch.ignored_paths {
            let ignored = self.ignored_watch_path(ignored);
            self.ignored_watch_paths.push(ignored);
        }
        for candidate in &batch.rename_candidates {
            let candidate = self.watch_rename_candidate(candidate);
            self.watch_rename_candidates.push(candidate);
        }
        for target in batch
            .affected_roots
            .iter()
            .flat_map(|root| root.rescan_targets.iter())
        {
            let target = self.watch_rescan_target(target);
            self.watch_rescan_targets.push(target);
        }
    }

    fn watch_event(&mut self, event: &WatchPathEvent) -> SmkWatchPathEvent {
        SmkWatchPathEvent {
            root_id: self.push_string(Some(event.root_id.as_ref())),
            path: self.push_path(&event.path),
            kind: static_slice(watch_path_event_kind(event.kind)),
            is_directory: bool_byte(event.is_directory),
            rescan_directory: self.push_path(&event.rescan_directory),
        }
    }

    fn ignored_watch_path(&mut self, ignored: &IgnoredWatchPath) -> SmkIgnoredWatchPath {
        SmkIgnoredWatchPath {
            has_root_id: bool_byte(ignored.root_id.is_some()),
            root_id: self.push_string(ignored.root_id.as_deref()),
            path: self.push_path(&ignored.path),
            reason: static_slice(watch_ignore_reason(ignored.reason)),
        }
    }

    fn watch_rename_candidate(
        &mut self,
        candidate: &WatchRenameCandidate,
    ) -> SmkWatchRenameCandidate {
        SmkWatchRenameCandidate {
            root_id: self.push_string(Some(candidate.root_id.as_ref())),
            old_path: self.push_path(&candidate.old_path),
            new_path: self.push_path(&candidate.new_path),
            confidence: static_slice(watch_rename_confidence(candidate.confidence)),
        }
    }

    fn watch_rescan_target(&mut self, target: &WatchRescanTarget) -> SmkWatchRescanTarget {
        SmkWatchRescanTarget {
            root_id: self.push_string(Some(target.root_id.as_ref())),
            path: self.push_path(&target.path),
            reason: static_slice(watch_rescan_reason(target.reason)),
        }
    }

    fn file_identity(&mut self, identity: &FileIdentity) -> SmkFileIdentity {
        let (has_file_size, file_size) = optional_u64(identity.file_size);
        let (has_content_modified_at, content_modified_at) =
            optional_u64(identity.content_modified_at);
        SmkFileIdentity {
            stable_id: self.push_string(Some(identity.stable_id.as_str())),
            volume_id: self.push_string(identity.volume_id.as_deref()),
            file_id: self.push_string(identity.file_id.as_deref()),
            has_file_size,
            file_size,
            has_content_modified_at,
            content_modified_at,
        }
    }

    fn push_update_result(&mut self, update_result: &UpdateCheckResult) {
        self.update_operation_info = self.operation(&update_result.operation);
        self.update_info = SmkUpdateCheckInfo {
            has_update_check: 1,
            checked_at: update_result.checked_at,
        };
        self.update_statuses
            .reserve(update_result.statuses_by_item_id.len());
        self.update_resolutions
            .reserve(update_result.resolutions_by_item_id.len());
        self.update_failures
            .reserve(update_result.failures_by_item_id.len());
        self.update_errors
            .reserve(update_result.errors_by_item_id.len());
        self.latest_url_history_urls.reserve(
            update_result
                .resolutions_by_item_id
                .values()
                .map(|resolution| resolution.latest_url_history.len())
                .sum(),
        );

        for (item_id, status) in &update_result.statuses_by_item_id {
            let entry = SmkUpdateStatusEntry {
                item_id: self.push_string(Some(item_id.as_str())),
                status: static_slice(update_status(*status)),
            };
            self.update_statuses.push(entry);
        }

        for (item_id, resolution) in &update_result.resolutions_by_item_id {
            self.push_distribution_resolution(item_id, resolution);
        }

        for (item_id, failure) in &update_result.failures_by_item_id {
            self.push_update_failure(item_id, failure);
        }

        for (item_id, message) in &update_result.errors_by_item_id {
            let entry = SmkUpdateErrorEntry {
                item_id: self.push_string(Some(item_id.as_str())),
                message: self.push_string(Some(message.as_str())),
            };
            self.update_errors.push(entry);
        }
    }

    fn push_distribution_resolution(&mut self, item_id: &str, resolution: &DistributionResolution) {
        let first_latest_url_history_index = self.latest_url_history_urls.len();
        for url in &resolution.latest_url_history {
            let slice = self.push_url(Some(url));
            self.latest_url_history_urls.push(slice);
        }
        let (has_redirect_count, redirect_count) = optional_u32(resolution.redirect_count);
        let entry = SmkDistributionResolutionEntry {
            item_id: self.push_string(Some(item_id)),
            latest_version: self.push_string(resolution.latest_version.as_deref()),
            latest_page_url: self.push_url(resolution.latest_page_url.as_ref()),
            final_page_url: self.push_url(Some(&resolution.final_page_url)),
            first_latest_url_history_index,
            latest_url_history_count: resolution.latest_url_history.len(),
            checked_at: resolution.checked_at,
            is_unresolved: bool_byte(resolution.is_unresolved),
            note: self.push_string(resolution.note.as_deref()),
            has_redirect_count,
            redirect_count,
        };
        self.update_resolutions.push(entry);
    }

    fn push_update_failure(&mut self, item_id: &str, failure: &UpdateFailure) {
        let entry = SmkUpdateFailureEntry {
            item_id: self.push_string(Some(item_id)),
            code: self.push_string(Some(failure.code.as_str())),
            message: self.push_string(Some(failure.message.as_str())),
            file_path: self.push_path(&failure.file_path),
            script_id: self.push_string(Some(failure.script_id.as_str())),
            current_version: self.push_string(failure.current_version.as_deref()),
            meta_url: self.push_url(failure.meta_url.as_ref()),
            source_url: self.push_url(failure.source_url.as_ref()),
            checked_at: failure.checked_at,
        };
        self.update_failures.push(entry);
    }

    pub(super) fn push_string(&mut self, value: Option<&str>) -> SmkUtf8Slice {
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            return SmkUtf8Slice::empty();
        };
        if let Some(slice) = self.string_index.get(value) {
            return *slice;
        }
        let value: Box<str> = value.into();
        let slice = borrowed_slice(value.as_bytes());
        self.string_index.insert(value, slice);
        slice
    }

    pub(super) fn finish_string_storage(&mut self) {
        // Moving each Box keeps its byte address stable. The interner's keys
        // become the result's storage without a second copy or oversized arena.
        self.string_storage
            .extend(std::mem::take(&mut self.string_index).into_keys());
    }

    fn push_path(&mut self, path: &Path) -> SmkUtf8Slice {
        let value = path.to_string_lossy();
        self.push_string(Some(value.as_ref()))
    }

    fn push_url(&mut self, url: Option<&Url>) -> SmkUtf8Slice {
        self.push_string(url.map(Url::as_str))
    }
}
