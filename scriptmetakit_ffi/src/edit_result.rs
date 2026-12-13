use super::*;

impl SmkEditResult {
    pub(super) fn empty(string_capacity: usize, generation_capacity: usize) -> Self {
        Self {
            string_storage: Vec::with_capacity(string_capacity),
            string_overflow: Vec::new(),
            custom_metadata_json: SmkUtf8Slice::empty(),
            text: SmkUtf8Slice::empty(),
            file_write_result: SmkScriptMetadataFileWriteResult::default(),
            edit_read_result: SmkScriptMetadataEditReadResult::default(),
            edit_preview_result: SmkScriptMetadataEditPreviewResult::default(),
            existing_lines: Vec::new(),
            unknown_lines: Vec::new(),
            metadata_extensions: SmkMetadataEditExtensions::default(),
            localized_names: Vec::new(),
            localized_authors: Vec::new(),
            metadata_tags: Vec::new(),
            metadata_diagnostics: Vec::new(),
            has_backup_record: 0,
            backup_record: SmkScriptMetaBackupRecord::default(),
            backup_generations: Vec::with_capacity(generation_capacity),
            initial_backup_id: SmkUtf8Slice::default(),
        }
    }

    pub(super) fn from_text(text: &str) -> Self {
        let mut result = Self::empty(text.len(), 0);
        result.text = result.push_string(Some(text));
        result
    }

    pub(super) fn from_owned_text(text: String) -> Self {
        let mut result = Self::empty(0, 0);
        result.string_storage = text.into_bytes();
        result.text = borrowed_slice(&result.string_storage);
        result
    }

    pub(super) fn from_file_write_result(value: &KitScriptMetadataFileWriteResult) -> Self {
        let capacity = file_write_result_string_bytes(value);
        let mut result = Self::empty(capacity, 0);
        result.file_write_result = result.file_write_result(value);
        result
    }

    pub(super) fn from_edit_read_result(
        value: &KitScriptMetadataEditReadResult,
    ) -> Result<Self, serde_json::Error> {
        let capacity = edit_read_result_string_bytes(value);
        let mut result = Self::empty(capacity, 0);
        result.edit_read_result = result.edit_read_result(value);
        if !value.draft.custom_fields.is_empty() {
            let json = serde_json::to_string(&value.draft.custom_fields)?;
            result.custom_metadata_json = result.push_string(Some(&json));
        }
        for line in &value.existing_lines {
            let line = result.push_string(Some(line.as_str()));
            result.existing_lines.push(line);
        }
        for line in &value.unknown_lines {
            let line = result.push_string(Some(line.as_str()));
            result.unknown_lines.push(line);
        }
        if let Some(extensions) = &value.draft.extensions {
            let default_language = result.push_string(extensions.default_language.as_deref());
            for (language, value) in &extensions.names {
                let item = SmkLocalizedText {
                    language: result.push_string(Some(language)),
                    value: result.push_string(Some(value)),
                };
                result.localized_names.push(item);
            }
            for (language, value) in &extensions.authors {
                let item = SmkLocalizedText {
                    language: result.push_string(Some(language)),
                    value: result.push_string(Some(value)),
                };
                result.localized_authors.push(item);
            }
            for tag in &extensions.tags {
                let tag = result.push_string(Some(tag));
                result.metadata_tags.push(tag);
            }
            result.metadata_extensions = SmkMetadataEditExtensions {
                has_extensions: 1,
                default_language,
                names: SmkLocalizedTextSlice {
                    ptr: result.localized_names.as_ptr(),
                    len: result.localized_names.len(),
                },
                authors: SmkLocalizedTextSlice {
                    ptr: result.localized_authors.as_ptr(),
                    len: result.localized_authors.len(),
                },
                tags: SmkUtf8SliceSlice {
                    ptr: result.metadata_tags.as_ptr(),
                    len: result.metadata_tags.len(),
                },
            };
        }
        for diagnostic in &value.diagnostics {
            let diagnostic = SmkMetadataDiagnostic {
                code: result.push_string(Some(&diagnostic.code)),
                field: result.push_string(Some(&diagnostic.field)),
                language: result.push_string(diagnostic.language.as_deref()),
                line: diagnostic.line.unwrap_or_default(),
                has_line: bool_byte(diagnostic.line.is_some()),
            };
            result.metadata_diagnostics.push(diagnostic);
        }
        Ok(result)
    }

    pub(super) fn from_edit_preview_result(value: &KitScriptMetadataEditPreviewResult) -> Self {
        let capacity = edit_preview_result_string_bytes(value);
        let mut result = Self::empty(capacity, 0);
        result.edit_preview_result = result.edit_preview_result(value);
        result
    }

    pub(super) fn from_backup_record(value: &KitScriptMetaBackupRecord) -> Self {
        let capacity = backup_record_string_bytes(value);
        let mut result = Self::empty(capacity, 0);
        result.has_backup_record = 1;
        result.backup_record = result.backup_record(value);
        result
    }

    pub(super) fn from_backup_generations(values: &[KitScriptMetaBackupGeneration]) -> Self {
        let capacity = values
            .iter()
            .map(backup_generation_string_bytes)
            .fold(0usize, usize::saturating_add);
        let mut result = Self::empty(capacity, values.len());
        for generation in values {
            let initial = generation.is_initial;
            let generation = result.backup_generation(generation);
            if initial {
                result.initial_backup_id = generation.id;
            }
            result.backup_generations.push(generation);
        }
        result
    }

    fn file_write_result(
        &mut self,
        value: &KitScriptMetadataFileWriteResult,
    ) -> SmkScriptMetadataFileWriteResult {
        let backup = value
            .backup
            .as_ref()
            .map(|record| self.backup_record(record))
            .unwrap_or_default();
        SmkScriptMetadataFileWriteResult {
            file_path: self.push_path(&value.file_path),
            operation: static_slice(script_meta_write_operation(value.operation)),
            has_backup: bool_byte(value.backup.is_some()),
            backup,
        }
    }

    fn edit_read_result(
        &mut self,
        value: &KitScriptMetadataEditReadResult,
    ) -> SmkScriptMetadataEditReadResult {
        SmkScriptMetadataEditReadResult {
            file_path: self.push_path(&value.file_path),
            draft: self.script_metadata_draft(&value.draft),
            comment_style: static_slice(script_meta_comment_style(value.comment_style)),
            line_ending: self.push_string(Some(value.line_ending.as_str())),
            has_existing_block: bool_byte(value.has_existing_block),
            existing_block_text: self.push_string(value.existing_block_text.as_deref()),
            source_fingerprint: self.push_string(Some(value.source_fingerprint.as_str())),
        }
    }

    fn edit_preview_result(
        &mut self,
        value: &KitScriptMetadataEditPreviewResult,
    ) -> SmkScriptMetadataEditPreviewResult {
        SmkScriptMetadataEditPreviewResult {
            file_path: self.push_path(&value.file_path),
            preview_text: self.push_string(Some(value.preview_text.as_str())),
            preview_byte_count: value.preview_byte_count,
            file_size: value.file_size.unwrap_or_default(),
            has_file_size: bool_byte(value.file_size.is_some()),
            comment_style: value
                .comment_style
                .map(|style| static_slice(script_meta_comment_style(style)))
                .unwrap_or_else(SmkUtf8Slice::empty),
            line_ending: self.push_string(Some(value.line_ending.as_str())),
            has_scriptmeta_marker_in_preview: bool_byte(value.has_scriptmeta_marker_in_preview),
            is_truncated: bool_byte(value.is_truncated),
            requires_full_read: bool_byte(value.requires_full_read),
            file_state_fingerprint: self.push_string(Some(value.file_state_fingerprint.as_str())),
        }
    }

    fn script_metadata_draft(&mut self, draft: &KitScriptMetadataDraft) -> SmkScriptMetadataDraft {
        SmkScriptMetadataDraft {
            script_id: self.push_string(Some(draft.script_id.as_str())),
            version: self.push_string(draft.version.as_deref()),
            description: self.push_string(draft.description.as_deref()),
            target_app: self.push_string(draft.target_app.as_deref()),
            min_target_version: self.push_string(draft.min_target_version.as_deref()),
            meta_url: self.push_string(draft.meta_url.as_ref().map(Url::as_str)),
            name: self.push_string(draft.name.as_deref()),
            author: self.push_string(draft.author.as_deref()),
            release_date: self.push_string(draft.release_date.as_deref()),
            edit_password_sha256: self.push_string(draft.edit_password_sha256.as_deref()),
        }
    }

    fn backup_record(&mut self, value: &KitScriptMetaBackupRecord) -> SmkScriptMetaBackupRecord {
        SmkScriptMetaBackupRecord {
            id: self.push_string(Some(value.id.as_str())),
            created_at_millis: value.created_at_millis,
            backup_file_name: self.push_string(Some(value.backup_file_name.as_str())),
            backup_file_path: self.push_string(Some(&value.backup_file_path.to_string_lossy())),
            file_size: value.file_size,
            reason: static_slice(script_meta_backup_reason_string(value.reason)),
        }
    }

    fn backup_generation(
        &mut self,
        value: &KitScriptMetaBackupGeneration,
    ) -> SmkScriptMetaBackupGeneration {
        SmkScriptMetaBackupGeneration {
            id: self.push_string(Some(value.id.as_str())),
            sequence_number: value.sequence_number,
            created_at_millis: value.created_at_millis,
            file_path: self.push_path(&value.file_path),
            file_size: value.file_size,
            reason: static_slice(script_meta_backup_reason_string(value.reason)),
            is_current_file: bool_byte(value.is_current_file),
        }
    }

    pub(super) fn push_string(&mut self, value: Option<&str>) -> SmkUtf8Slice {
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            return SmkUtf8Slice::empty();
        };
        push_stable_string(&mut self.string_storage, &mut self.string_overflow, value)
    }

    fn push_path(&mut self, path: &Path) -> SmkUtf8Slice {
        let value = path.to_string_lossy();
        self.push_string(Some(value.as_ref()))
    }
}
