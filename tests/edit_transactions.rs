use scriptmetakit::{
    ScriptMetaBackupOptions, ScriptMetaBackupReason, ScriptMetaKitError, ScriptMetaWriteMode,
    create_scriptmeta_backup, read_script_metadata_draft_from_file, restore_scriptmeta_backup,
    scriptmeta_backup_generations, write_script_metadata_to_file_if_unchanged,
};
use std::{fs, path::PathBuf, sync::Barrier, thread};

const SCRIPT: &str =
    "/*\nSCRIPTMETA-BEGIN\nScript-ID=com.example.test\nVersion=1.0\nSCRIPTMETA-END\n*/\nvar x=1;\n";

fn file() -> (tempfile::TempDir, PathBuf, ScriptMetaBackupOptions) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("script.jsx");
    let options = ScriptMetaBackupOptions {
        root_directory: dir.path().join("backups"),
    };
    fs::write(&path, SCRIPT).unwrap();
    (dir, path, options)
}

#[test]
fn invalid_generation_must_leave_the_script_and_history_intact() {
    for replacement in ["", &SCRIPT.replace("x=1", "x=2")] {
        let (_dir, path, opts) = file();
        let first =
            create_scriptmeta_backup(&path, &opts, ScriptMetaBackupReason::BeforeSave).unwrap();
        fs::write(&path, "other text").unwrap();
        fs::write(&first.backup_file_path, replacement).unwrap();
        let before = scriptmeta_backup_generations(&path, &opts).unwrap();
        assert!(restore_scriptmeta_backup(&path, &opts, &first.id).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "other text");
        assert_eq!(scriptmeta_backup_generations(&path, &opts).unwrap(), before);
    }
}

#[test]
fn restore_has_the_same_read_only_guard_as_save() {
    let (_dir, path, opts) = file();
    let first = create_scriptmeta_backup(&path, &opts, ScriptMetaBackupReason::BeforeSave).unwrap();
    fs::write(&path, "keep this").unwrap();
    let original = path.metadata().unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&path, read_only).unwrap();
    let result = restore_scriptmeta_backup(&path, &opts, &first.id);
    fs::set_permissions(&path, original).unwrap();
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep this");
}

#[test]
fn conditional_writers_share_the_same_commit_boundary() {
    let (_dir, path, opts) = file();
    let loaded = read_script_metadata_draft_from_file(&path).unwrap();
    let gate = Barrier::new(2);
    let save = |v: &str| {
        let mut draft = loaded.draft.clone();
        draft.version = Some(v.into());
        gate.wait();
        write_script_metadata_to_file_if_unchanged(
            &path,
            &draft,
            ScriptMetaWriteMode::InsertOrReplace,
            Some(&opts),
            Some(&loaded.source_fingerprint),
        )
    };
    let (a, b) = thread::scope(|s| {
        let a = s.spawn(|| save("2.0"));
        let b = save("3.0");
        (a.join().unwrap(), b)
    });
    let (ok, err) = if a.is_ok() { (a, b) } else { (b, a) };
    assert!(matches!(err, Err(ScriptMetaKitError::Conflict(_))));
    let committed = ok.unwrap().backup.unwrap();
    let generations = scriptmeta_backup_generations(&path, &opts).unwrap();
    assert_eq!(generations.iter().filter(|g| !g.is_current_file).count(), 1);
    assert_eq!(generations[0].id, committed.id);
    assert_eq!(
        fs::read_to_string(&committed.backup_file_path).unwrap(),
        SCRIPT
    );
}

#[test]
fn concurrent_backups_remain_listed() {
    let (_dir, path, opts) = file();
    let gate = Barrier::new(2);
    let backup = || {
        gate.wait();
        create_scriptmeta_backup(&path, &opts, ScriptMetaBackupReason::BeforeSave)
            .unwrap()
            .id
    };
    let ids = thread::scope(|s| {
        let writer = s.spawn(backup);
        [backup(), writer.join().unwrap()]
    });
    let listed = scriptmeta_backup_generations(&path, &opts).unwrap();
    assert!(ids.iter().all(|id| listed.iter().any(|g| &g.id == id)));
}

#[test]
fn missing_initial_backup_cannot_promote_or_clear_a_later_generation() {
    let (tmp, path, opts) = file();
    let first = create_scriptmeta_backup(&path, &opts, ScriptMetaBackupReason::BeforeSave).unwrap();
    let later = create_scriptmeta_backup(&path, &opts, ScriptMetaBackupReason::BeforeSave).unwrap();
    fs::rename(first.backup_file_path, tmp.path().join("removed")).unwrap();
    fs::write(&path, "keep this").unwrap();
    let listed = scriptmeta_backup_generations(&path, &opts).unwrap();
    assert_eq!(listed[0].id, later.id);
    assert!(!listed[0].is_initial);
    assert_ne!(listed[0].sequence_number, 0);
    assert!(scriptmetakit::restore_initial_scriptmeta_backup(&path, &opts, &later.id).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "keep this");
    assert_eq!(scriptmeta_backup_generations(&path, &opts).unwrap(), listed);
}

#[test]
fn legacy_size_only_index_can_restore_valid_data_and_rejects_truncation() {
    let (_tmp, path, opts) = file();
    let original =
        create_scriptmeta_backup(&path, &opts, ScriptMetaBackupReason::BeforeSave).unwrap();
    let index_path = original
        .backup_file_path
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("index.json");
    let mut index: serde_json::Value =
        serde_json::from_slice(&fs::read(&index_path).unwrap()).unwrap();
    let record = index["generations"][0].as_object_mut().unwrap();
    assert_eq!(record.remove("sha256").unwrap().as_str().unwrap().len(), 64);
    fs::write(&index_path, serde_json::to_vec(&index).unwrap()).unwrap();
    fs::write(&path, "new").unwrap();
    fs::write(&original.backup_file_path, "").unwrap();
    assert!(restore_scriptmeta_backup(&path, &opts, &original.id).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    fs::write(&original.backup_file_path, SCRIPT).unwrap();
    scriptmetakit::restore_initial_scriptmeta_backup(&path, &opts, &original.id).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), SCRIPT);
    assert!(
        scriptmeta_backup_generations(&path, &opts)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn recovered_index_entries_cannot_be_treated_as_verified_originals() {
    for missing in [false, true] {
        let (tmp, path, opts) = file();
        let first =
            create_scriptmeta_backup(&path, &opts, ScriptMetaBackupReason::BeforeSave).unwrap();
        let index = first
            .backup_file_path
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("index.json");
        if missing {
            fs::rename(index, tmp.path().join("moved")).unwrap();
        } else {
            fs::write(index, "{invalid").unwrap();
        }
        fs::write(&path, "new").unwrap();
        fs::write(&first.backup_file_path, b"").unwrap();
        let listed = scriptmeta_backup_generations(&path, &opts).unwrap();
        assert_eq!(listed[0].id, first.id);
        assert!(!listed[0].is_initial);
        assert!(restore_scriptmeta_backup(&path, &opts, &first.id).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }
}
