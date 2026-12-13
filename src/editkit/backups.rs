//! Backup records, validation and history changes for script editing.
use super::*;

pub fn create_scriptmeta_backup(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    reason: ScriptMetaBackupReason,
) -> ScriptMetaKitResult<ScriptMetaBackupRecord> {
    let _guard = EditGuard::acquire(path)?;
    create_locked(path, options, reason, None)
}

pub(super) fn create_locked(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    reason: ScriptMetaBackupReason,
    expected: Option<&str>,
) -> ScriptMetaKitResult<ScriptMetaBackupRecord> {
    let backup_directory = backup_generations_directory(path, options);
    let index_path = backup_index_path(path, options);
    fs::create_dir_all(&backup_directory).map_err(|error| ScriptMetaKitError::Io {
        path: backup_directory.clone(),
        message: error.to_string(),
    })?;

    let mut index = load_backup_index(path, options)?;
    let generation_id = format!("{}-{}", backup_timestamp_millis(), short_uuid());
    let backup_file_name = backup_file_name(&generation_id, path);
    let backup_path = backup_directory.join(&backup_file_name);

    // Reserve a new name before arming cleanup. Never overwrite an existing generation.
    File::create_new(&backup_path).map_err(|e| ScriptMetaKitError::Io {
        path: backup_path.clone(),
        message: e.to_string(),
    })?;
    let mut pending = TemporaryEditFile::new(backup_path.clone());
    let file_size = fs::copy(path, &backup_path).map_err(|error| ScriptMetaKitError::Io {
        path: path.to_owned(),
        message: error.to_string(),
    })?;
    let sha256 = file_hash(&backup_path)?;
    ensure_expected_source_fingerprint(path, expected, &sha256)?;
    let record = ScriptMetaBackupIndexRecord {
        id: generation_id,
        created_at_millis: now_millis(),
        backup_file_name,
        file_size,
        sha256: Some(sha256),
        unverified: false,
        reason,
    };

    if index.generations.is_empty() && index.first_generation_id.is_none() {
        index.first_generation_id = Some(record.id.clone());
    }
    index.generations.push(record.clone());
    write_backup_index_inner(&index, &index_path, Some(&mut pending))?;

    Ok(scriptmeta_backup_record_from_index(&record, backup_path))
}

pub fn scriptmeta_backup_generations(
    path: &Path,
    options: &ScriptMetaBackupOptions,
) -> ScriptMetaKitResult<Vec<ScriptMetaBackupGeneration>> {
    let index = load_backup_index(path, options)?;
    let backup_directory = backup_generations_directory(path, options);
    let mut generations = Vec::with_capacity(index.generations.len() + 1);

    for (position, record) in index.generations.iter().enumerate() {
        let backup_path = backup_directory.join(&record.backup_file_name);
        if !backup_path.exists() {
            continue;
        }
        generations.push(ScriptMetaBackupGeneration {
            id: record.id.clone(),
            sequence_number: position,
            created_at_millis: record.created_at_millis,
            file_path: backup_path,
            file_size: record.file_size,
            reason: record.reason,
            is_current_file: false,
            is_initial: index.first_generation_id.as_ref() == Some(&record.id),
        });
    }

    if let Ok(file_size) = file_size(path) {
        let current_modified_at = file_modified_millis(path);
        // Listing backups should stay cheap: do not hash the current script just
        // to decide whether to show a non-restorable "current file" row.
        let should_add_current = generations.last().is_some_and(|generation| {
            generation.file_size != file_size
                || current_modified_at
                    .is_some_and(|modified_at| modified_at > generation.created_at_millis)
        });
        if should_add_current {
            generations.push(ScriptMetaBackupGeneration {
                id: format!("current-{}", backup_file_id(path)),
                sequence_number: index.generations.len(),
                created_at_millis: current_modified_at.unwrap_or_else(now_millis),
                file_path: path.to_path_buf(),
                file_size,
                reason: ScriptMetaBackupReason::BeforeSave,
                is_current_file: true,
                is_initial: false,
            });
        }
    }

    Ok(generations)
}

pub fn restore_scriptmeta_backup(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    generation_id: &str,
) -> ScriptMetaKitResult<ScriptMetaBackupRecord> {
    let _guard = EditGuard::acquire(path)?;
    restore_locked(path, options, generation_id, false)
}

/// Only an explicitly identified initial generation can reset the history.
/// Recheck that identity inside the same transaction as the replacement.
pub fn restore_initial_scriptmeta_backup(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    generation_id: &str,
) -> ScriptMetaKitResult<()> {
    let _guard = EditGuard::acquire(path)?;
    restore_locked(path, options, generation_id, true)?;
    clear_locked(path, options)
}

fn file_hash(path: &Path) -> ScriptMetaKitResult<String> {
    let mut hasher = Sha256::new();
    File::open(path)
        .and_then(|mut file| std::io::copy(&mut file, &mut hasher))
        .map_err(|error| ScriptMetaKitError::Io {
            path: path.to_owned(),
            message: error.to_string(),
        })?;
    Ok(digest_to_hex(&hasher.finalize()))
}

fn verified_backup(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    id: &str,
    initial_only: bool,
) -> ScriptMetaKitResult<Vec<u8>> {
    let index = load_backup_index(path, options)?;
    if initial_only && index.first_generation_id.as_deref() != Some(id) {
        return Err(ScriptMetaKitError::Conflict(
            "initial backup has changed or is unavailable".into(),
        ));
    }
    let record = index
        .generations
        .iter()
        .find(|g| g.id == id)
        .ok_or_else(|| {
            ScriptMetaKitError::InvalidConfig(format!("backup generation {id} was not found"))
        })?;
    if record.unverified {
        return Err(ScriptMetaKitError::Cache(
            "cannot verify a generation recovered from a damaged index".into(),
        ));
    }
    let file = backup_generations_directory(path, options).join(&record.backup_file_name);
    let metadata = fs::symlink_metadata(&file).map_err(|e| ScriptMetaKitError::Io {
        path: file.clone(),
        message: e.to_string(),
    })?;
    let invalid = || ScriptMetaKitError::Cache(format!("backup {id} failed integrity validation"));
    if !metadata.is_file() || metadata.len() != record.file_size {
        return Err(invalid());
    }
    let bytes = read_script_bytes_file(&file)?;
    if bytes.len() as u64 != record.file_size
        || record
            .sha256
            .as_ref()
            .is_some_and(|digest| !digest.eq_ignore_ascii_case(&file_content_fingerprint(&bytes)))
    {
        return Err(invalid());
    }
    Ok(bytes)
}

fn restore_locked(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    generation_id: &str,
    initial_only: bool,
) -> ScriptMetaKitResult<ScriptMetaBackupRecord> {
    ensure_script_file_writable(path)?;
    let bytes = verified_backup(path, options, generation_id, initial_only)?;
    let initial = file_hash(path)?;
    let staged = stage_bytes(path, &bytes)?;
    let before_restore = commit_script(
        path,
        staged,
        &initial,
        Some(options),
        ScriptMetaBackupReason::BeforeRestore,
    )?
    .ok_or_else(|| ScriptMetaKitError::Cache("restore requires a safety copy".into()))?;
    clear_scriptmeta_backups_after_preserving(
        path,
        options,
        generation_id,
        Some(&before_restore.id),
    )?;
    Ok(before_restore)
}

pub fn clear_scriptmeta_backups(
    path: &Path,
    options: &ScriptMetaBackupOptions,
) -> ScriptMetaKitResult<()> {
    let _guard = EditGuard::acquire(path)?;
    clear_locked(path, options)
}

fn clear_locked(path: &Path, options: &ScriptMetaBackupOptions) -> ScriptMetaKitResult<()> {
    let directory = backup_file_directory(path, options);
    if !directory.exists() {
        return Ok(());
    }
    fs::remove_dir_all(&directory).map_err(|error| ScriptMetaKitError::Io {
        path: directory,
        message: error.to_string(),
    })
}

pub fn reset_scriptmeta_backups_with_current_as_initial(
    path: &Path,
    options: &ScriptMetaBackupOptions,
) -> ScriptMetaKitResult<ScriptMetaBackupRecord> {
    let _guard = EditGuard::acquire(path)?;
    let transaction_id = Uuid::new_v4();
    let staged_root = options
        .root_directory
        .join(format!(".reset-{transaction_id}"));
    let staged_options = ScriptMetaBackupOptions {
        root_directory: staged_root.clone(),
    };
    let mut record = match create_locked(
        path,
        &staged_options,
        ScriptMetaBackupReason::ResetInitial,
        None,
    ) {
        Ok(record) => record,
        Err(error) => {
            let _ = fs::remove_dir_all(&staged_root);
            return Err(error);
        }
    };

    let target_directory = backup_file_directory(path, options);
    let staged_directory = backup_file_directory(path, &staged_options);
    let target_parent = target_directory.parent().unwrap_or(&options.root_directory);
    if let Err(error) = fs::create_dir_all(target_parent) {
        let _ = fs::remove_dir_all(&staged_root);
        return Err(ScriptMetaKitError::Io {
            path: target_parent.to_path_buf(),
            message: error.to_string(),
        });
    }

    let previous_directory = target_parent.join(format!(
        ".{}.reset-previous-{transaction_id}",
        target_directory
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default()
    ));
    let had_previous_directory = target_directory.exists();
    if had_previous_directory && let Err(error) = fs::rename(&target_directory, &previous_directory)
    {
        let _ = fs::remove_dir_all(&staged_root);
        return Err(ScriptMetaKitError::Io {
            path: target_directory,
            message: error.to_string(),
        });
    }

    if let Err(error) = fs::rename(&staged_directory, &target_directory) {
        let rollback_error = had_previous_directory
            .then(|| fs::rename(&previous_directory, &target_directory).err())
            .flatten();
        let _ = fs::remove_dir_all(&staged_root);
        let message = match rollback_error {
            Some(rollback_error) => format!(
                "{error}; restoring the previous backup history also failed: {rollback_error}"
            ),
            None => error.to_string(),
        };
        return Err(ScriptMetaKitError::Io {
            path: target_directory,
            message,
        });
    }

    if had_previous_directory {
        let _ = fs::remove_dir_all(previous_directory);
    }
    let _ = fs::remove_dir_all(staged_root);
    record.backup_file_path =
        backup_generations_directory(path, options).join(&record.backup_file_name);
    Ok(record)
}

fn load_backup_index(
    path: &Path,
    options: &ScriptMetaBackupOptions,
) -> ScriptMetaKitResult<ScriptMetaBackupIndex> {
    let index_path = backup_index_path(path, options);
    let file_id = backup_file_id(path);
    let original_path = path.to_path_buf();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "script".to_string());

    if !index_path
        .try_exists()
        .map_err(|error| ScriptMetaKitError::Io {
            path: index_path.clone(),
            message: error.to_string(),
        })?
    {
        return Ok(fallback_backup_index_from_generations(
            path,
            options,
            file_id,
            original_path,
            file_name,
        ));
    }

    let data = fs::read(&index_path).map_err(|error| ScriptMetaKitError::Io {
        path: index_path.clone(),
        message: error.to_string(),
    })?;
    match serde_json::from_slice::<ScriptMetaBackupIndex>(&data) {
        Ok(mut index) => {
            if index.schema_version != BACKUP_SCHEMA_VERSION {
                return Err(ScriptMetaKitError::Cache(format!(
                    "unsupported backup schema {}",
                    index.schema_version
                )));
            }
            validate_backup_file_names(&index.generations)?;
            index.file_id = file_id;
            index.original_path = original_path;
            index.file_name = file_name;
            Ok(index)
        }
        Err(_) => {
            if let Ok(legacy_index) = serde_json::from_slice::<LegacyScriptaBackupIndex>(&data) {
                return legacy_scripta_backup_index(
                    legacy_index,
                    path,
                    options,
                    file_id,
                    original_path,
                    file_name,
                );
            }
            Ok(fallback_backup_index_from_generations(
                path,
                options,
                file_id,
                original_path,
                file_name,
            ))
        }
    }
}

fn write_backup_index(index: &ScriptMetaBackupIndex, index_path: &Path) -> ScriptMetaKitResult<()> {
    write_backup_index_inner(index, index_path, None)
}

fn write_backup_index_inner(
    index: &ScriptMetaBackupIndex,
    index_path: &Path,
    pending: Option<&mut TemporaryEditFile>,
) -> ScriptMetaKitResult<()> {
    let data = serde_json::to_vec_pretty(index)
        .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?;
    let result = write_bytes_file_atomic(index_path, &data);
    if let Some(backup) = pending
        && (result.is_ok() || result.as_ref().is_err_and(|error| error.is_committed()))
    {
        backup.disarm();
    }
    result.map_err(|error| ScriptMetaKitError::Io {
        path: index_path.to_owned(),
        message: error.to_string(),
    })
}

fn legacy_scripta_backup_index(
    legacy_index: LegacyScriptaBackupIndex,
    path: &Path,
    options: &ScriptMetaBackupOptions,
    file_id: String,
    original_path: PathBuf,
    file_name: String,
) -> ScriptMetaKitResult<ScriptMetaBackupIndex> {
    if legacy_index.schema_version != BACKUP_SCHEMA_VERSION {
        return Err(ScriptMetaKitError::Cache(format!(
            "unsupported legacy backup schema {}",
            legacy_index.schema_version
        )));
    }
    for record in &legacy_index.generations {
        validate_backup_file_name(&record.backup_file_name)?;
    }

    let backup_directory = backup_generations_directory(path, options);
    let generations = legacy_index
        .generations
        .into_iter()
        .map(|record| {
            let backup_path = backup_directory.join(&record.backup_file_name);
            ScriptMetaBackupIndexRecord {
                id: record.id,
                created_at_millis: file_modified_millis(&backup_path).unwrap_or(0),
                backup_file_name: record.backup_file_name,
                file_size: record.file_size,
                sha256: record
                    .sha256
                    .filter(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())),
                unverified: false,
                reason: legacy_scripta_backup_reason(&record.reason),
            }
        })
        .collect::<Vec<_>>();

    let first_generation_id = legacy_index.first_generation_id;

    Ok(ScriptMetaBackupIndex {
        schema_version: BACKUP_SCHEMA_VERSION,
        file_id,
        original_path,
        file_name,
        first_generation_id,
        generations,
    })
}

fn fallback_backup_index_from_generations(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    file_id: String,
    original_path: PathBuf,
    file_name: String,
) -> ScriptMetaBackupIndex {
    let backup_directory = backup_generations_directory(path, options);
    let mut generation_paths = fs::read_dir(&backup_directory)
        .ok()
        .into_iter()
        .flat_map(|entries| entries.filter_map(Result::ok))
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();
    generation_paths.sort_by(|left, right| left.file_name().cmp(&right.file_name()));

    let generations = generation_paths
        .into_iter()
        .filter_map(|generation_path| {
            let metadata = fs::metadata(&generation_path).ok()?;
            let backup_file_name = generation_path.file_name()?.to_string_lossy().into_owned();
            Some(ScriptMetaBackupIndexRecord {
                id: generation_path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| backup_file_name.clone()),
                created_at_millis: file_modified_millis(&generation_path).unwrap_or(0),
                backup_file_name,
                file_size: metadata.len(),
                sha256: None,
                unverified: true,
                reason: ScriptMetaBackupReason::BeforeSave,
            })
        })
        .collect::<Vec<_>>();

    ScriptMetaBackupIndex {
        schema_version: BACKUP_SCHEMA_VERSION,
        file_id,
        original_path,
        file_name,
        first_generation_id: None,
        generations,
    }
}

fn legacy_scripta_backup_reason(reason: &str) -> ScriptMetaBackupReason {
    match reason {
        "beforeRestore" => ScriptMetaBackupReason::BeforeRestore,
        "resetInitial" => ScriptMetaBackupReason::ResetInitial,
        _ => ScriptMetaBackupReason::BeforeSave,
    }
}

fn validate_backup_file_names(records: &[ScriptMetaBackupIndexRecord]) -> ScriptMetaKitResult<()> {
    for record in records {
        validate_backup_file_name(&record.backup_file_name)?;
    }
    Ok(())
}

fn validate_backup_file_name(file_name: &str) -> ScriptMetaKitResult<()> {
    let mut components = Path::new(file_name).components();
    let is_single_file_name = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none();
    if !is_single_file_name {
        return Err(ScriptMetaKitError::Cache(format!(
            "backup file name `{file_name}` must not contain a directory path"
        )));
    }
    Ok(())
}

fn scriptmeta_backup_record_from_index(
    record: &ScriptMetaBackupIndexRecord,
    backup_file_path: PathBuf,
) -> ScriptMetaBackupRecord {
    ScriptMetaBackupRecord {
        id: record.id.clone(),
        created_at_millis: record.created_at_millis,
        backup_file_name: record.backup_file_name.clone(),
        backup_file_path,
        file_size: record.file_size,
        reason: record.reason,
    }
}

fn clear_scriptmeta_backups_after_preserving(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    generation_id: &str,
    preserved_generation_id: Option<&str>,
) -> ScriptMetaKitResult<()> {
    let mut index = load_backup_index(path, options)?;
    let Some(selected_index) = index
        .generations
        .iter()
        .position(|record| record.id == generation_id)
    else {
        return Err(ScriptMetaKitError::InvalidConfig(format!(
            "backup generation `{generation_id}` was not found"
        )));
    };
    let removed_records = index.generations.split_off(selected_index + 1);
    if removed_records.is_empty() {
        return Ok(());
    }
    let backup_directory = backup_generations_directory(path, options);
    let mut removed_paths = Vec::new();
    let mut preserved_records = Vec::new();
    for record in removed_records {
        if preserved_generation_id.is_some_and(|id| id == record.id) {
            preserved_records.push(record);
        } else {
            removed_paths.push(backup_directory.join(record.backup_file_name));
        }
    }
    index.generations.extend(preserved_records);
    write_backup_index(&index, &backup_index_path(path, options))?;
    for backup_path in removed_paths {
        if backup_path.exists() {
            let _ = fs::remove_file(backup_path);
        }
    }
    Ok(())
}

pub(super) fn remove_scriptmeta_backup_if_possible(
    path: &Path,
    options: &ScriptMetaBackupOptions,
    record: &ScriptMetaBackupRecord,
) {
    if record.backup_file_path.exists() {
        let _ = fs::remove_file(&record.backup_file_path);
    }
    let Ok(mut index) = load_backup_index(path, options) else {
        return;
    };
    index.generations.retain(|entry| entry.id != record.id);
    if index
        .first_generation_id
        .as_ref()
        .is_some_and(|id| id == &record.id)
    {
        index.first_generation_id = index.generations.first().map(|entry| entry.id.clone());
    }
    let _ = write_backup_index(&index, &backup_index_path(path, options));
}

pub(super) fn backup_file_directory(path: &Path, options: &ScriptMetaBackupOptions) -> PathBuf {
    options
        .root_directory
        .join("v1")
        .join("files")
        .join(backup_file_id(path))
}

fn backup_generations_directory(path: &Path, options: &ScriptMetaBackupOptions) -> PathBuf {
    backup_file_directory(path, options).join("generations")
}

pub(super) fn backup_index_path(path: &Path, options: &ScriptMetaBackupOptions) -> PathBuf {
    backup_file_directory(path, options).join("index.json")
}

fn backup_file_id(path: &Path) -> String {
    path_key(path.to_string_lossy().as_bytes())
}

fn backup_file_name(generation_id: &str, path: &Path) -> String {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some(extension) if !extension.is_empty() => format!("{generation_id}.{extension}"),
        _ => generation_id.to_string(),
    }
}

fn file_size(path: &Path) -> ScriptMetaKitResult<u64> {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|error| ScriptMetaKitError::Io {
            path: path.to_path_buf(),
            message: error.to_string(),
        })
}

fn file_modified_millis(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
}
