use scriptmetakit::{
    RootRegistration, ScanMode, ScanRequest, ScriptMetaKitConfig, ScriptMetaKitEngine,
};
use std::fs;

fn fixture() -> (tempfile::TempDir, ScriptMetaKitEngine) {
    let tmp = tempfile::tempdir().unwrap();
    let mut config = ScriptMetaKitConfig::new("Test", "ScopedCatalog");
    config.update_check.retry_attempts = 0;
    let mut engine = ScriptMetaKitEngine::new(config).unwrap();
    let mut roots = Vec::new();
    for id in ["a", "b"] {
        let folder = tmp.path().join(id);
        fs::create_dir(&folder).unwrap();
        let dist = tmp.path().join(format!("{id}.txt"));
        fs::write(&dist, format!("SCRIPTMETA-DIST-BEGIN\nScript-ID=example.{id}\nLatest-Version=2.0\nSCRIPTMETA-DIST-END\n")).unwrap();
        let url = url::Url::from_file_path(dist).unwrap();
        fs::write(folder.join("script.jsx"), format!("/*\nSCRIPTMETA-BEGIN\nScript-ID=example.{id}\nVersion=1.0\nMeta-URL={url}\nSCRIPTMETA-END\n*/")).unwrap();
        roots.push(RootRegistration::file_list_and_metadata(id, folder));
    }
    engine.set_roots(roots).unwrap();
    (tmp, engine)
}

#[test]
#[cfg(unix)]
fn full_scan_observes_a_new_duplicate_even_when_mtime_and_length_are_restored() {
    let (tmp, mut engine) = fixture();
    let scan = ScanRequest::all(ScanMode::MetadataOnly);
    let first = engine
        .scan_roots(scan.clone())
        .unwrap()
        .catalog_snapshot
        .unwrap();
    assert_eq!(first.file_items.len(), 2);
    let file = tmp.path().join("b/script.jsx");
    let original = file.metadata().unwrap();
    let contents = fs::read_to_string(&file).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(10));
    fs::write(&file, contents.replace("example.b", "example.a")).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(original.modified().unwrap()))
        .unwrap();
    let after = file.metadata().unwrap();
    assert_eq!(original.len(), after.len());
    assert_eq!(original.modified().unwrap(), after.modified().unwrap());
    let snapshot = engine.scan_roots(scan).unwrap().catalog_snapshot.unwrap();
    assert_eq!(
        snapshot
            .file_items
            .iter()
            .filter(|item| item.script_id == "example.a")
            .count(),
        2
    );
}

#[test]
fn partial_update_checks_keep_unselected_results_but_return_only_selected_items() {
    let (tmp, mut engine) = fixture();
    engine
        .scan_roots(ScanRequest::all(ScanMode::MetadataOnly))
        .unwrap();
    for id in ["a", "b"] {
        let (_, reply) = engine
            .scan_roots_and_check_updates(
                ScanRequest {
                    root_ids: vec![id.into()],
                    mode: ScanMode::MetadataOnly,
                },
                true,
            )
            .unwrap();
        let reply = reply.unwrap();
        assert_eq!(reply.resolutions_by_item_id.len(), 1);
        assert!(
            std::path::Path::new(reply.resolutions_by_item_id.keys().next().unwrap())
                .ends_with(std::path::Path::new(id).join("script.jsx"))
        );
    }
    assert_eq!(
        engine
            .update_check_result()
            .unwrap()
            .resolutions_by_item_id
            .len(),
        2
    );
    fs::remove_file(tmp.path().join("b.txt")).unwrap();
    let (_, reply) = engine
        .scan_roots_and_check_updates(
            ScanRequest {
                root_ids: vec!["b".into()],
                mode: ScanMode::MetadataOnly,
            },
            true,
        )
        .unwrap();
    assert_eq!(reply.unwrap().errors_by_item_id.len(), 1);
    let cached = engine.update_check_result().unwrap();
    let resolutions = &cached.resolutions_by_item_id;
    assert_eq!(resolutions.len(), 2);
    for (path, result) in resolutions {
        let failed =
            std::path::Path::new(path).ends_with(std::path::Path::new("b").join("script.jsx"));
        assert_eq!(result.is_unresolved, failed);
        assert_eq!(
            result.latest_version.as_deref(),
            if failed { None } else { Some("2.0") }
        );
    }
    assert_eq!(cached.errors_by_item_id.len(), 1);
}

#[test]
fn scoped_catalog_reads_keep_items_and_cached_updates_inside_the_requested_roots() {
    let (_tmp, mut engine) = fixture();
    let all = ScanRequest::all(ScanMode::MetadataOnly);
    engine
        .scan_roots_and_check_updates(all.clone(), true)
        .unwrap();
    let request = ScanRequest {
        root_ids: vec!["b".into()],
        mode: ScanMode::MetadataOnly,
    };
    for reply in [
        engine.cached_scan_result(request.clone()),
        engine.scan_roots(request).unwrap(),
    ] {
        let catalog = reply.catalog_snapshot.unwrap();
        assert_eq!(catalog.roots.len(), 1);
        assert_eq!(catalog.candidate_cache.registered_roots.len(), 1);
        assert_eq!(catalog.candidate_cache.records.len(), 1);
        assert_eq!(catalog.file_items.len(), 1);
        assert_eq!(catalog.all_items[0].script_id, "example.b");
        let updates = reply.update_check_result.unwrap();
        assert_eq!(updates.resolutions_by_item_id.len(), 1);
        assert!(
            updates
                .resolutions_by_item_id
                .contains_key(&catalog.file_items[0].item_id())
        );
    }
    let unknown = engine.cached_scan_result(ScanRequest {
        root_ids: vec!["missing".into()],
        mode: ScanMode::MetadataOnly,
    });
    assert!(unknown.catalog_snapshot.unwrap().file_items.is_empty());
    assert!(unknown.update_check_result.is_none());
    let combined = engine.cached_scan_result(all);
    assert_eq!(combined.catalog_snapshot.unwrap().file_items.len(), 2);
    assert_eq!(
        combined
            .update_check_result
            .unwrap()
            .resolutions_by_item_id
            .len(),
        2
    );
}

fn scoped(id: &str) -> ScanRequest {
    ScanRequest {
        root_ids: vec![id.into()],
        mode: ScanMode::MetadataOnly,
    }
}

#[test]
fn shared_path_never_transfers_an_update_to_a_different_script() {
    for id in ["a", "b"] {
        let (tmp, mut engine) = fixture();
        let folder = tmp.path().join("a");
        engine
            .set_roots(
                ["a", "b"]
                    .into_iter()
                    .map(|id| RootRegistration::file_list_and_metadata(id, folder.clone()))
                    .collect(),
            )
            .unwrap();
        engine
            .scan_roots_and_check_updates(ScanRequest::all(ScanMode::MetadataOnly), true)
            .unwrap();
        fs::write(
            folder.join("script.jsx"),
            fs::read(tmp.path().join("b/script.jsx")).unwrap(),
        )
        .unwrap();
        let partial = engine.scan_roots(scoped(id)).unwrap();
        assert_eq!(
            partial.catalog_snapshot.unwrap().file_items[0].script_id,
            "example.b"
        );
        assert!(partial.update_check_result.is_none());
        let (_, direct) = engine
            .scan_roots_and_check_updates(scoped(id), true)
            .unwrap();
        assert_eq!(direct.unwrap().resolutions_by_item_id.len(), 1);
        let other = if id == "a" { "b" } else { "a" };
        assert!(
            engine
                .cached_scan_result(scoped(other))
                .update_check_result
                .is_none()
        );
        let persisted = engine
            .export_cache(scriptmetakit::CacheScope::Catalog)
            .unwrap();
        engine.load_cache(persisted).unwrap();
        assert!(
            engine
                .cached_scan_result(scoped(other))
                .update_check_result
                .is_none()
        );
    }
}

#[test]
fn cached_update_totals_and_failures_are_scoped_to_the_returned_items() {
    let (tmp, mut engine) = fixture();
    fs::remove_file(tmp.path().join("b.txt")).unwrap();
    let all = ScanRequest::all(ScanMode::MetadataOnly);
    engine
        .scan_roots_and_check_updates(all.clone(), true)
        .unwrap();
    let good = engine
        .cached_scan_result(scoped("a"))
        .update_check_result
        .unwrap();
    assert_eq!(
        (good.operation.total_units, good.operation.failed_units),
        (1, 0)
    );
    engine
        .scan_roots_and_check_updates(scoped("a"), true)
        .unwrap();
    let both = engine.cached_scan_result(all).update_check_result.unwrap();
    assert_eq!(
        (both.operation.total_units, both.operation.failed_units),
        (2, 1)
    );
    let bad = engine
        .cached_scan_result(scoped("b"))
        .update_check_result
        .unwrap();
    assert_eq!(
        (bad.operation.total_units, bad.operation.failed_units),
        (1, 1)
    );
}

#[test]
fn refresh_projects_only_active_roots_even_when_all_are_paused() {
    let (_tmp, mut engine) = fixture();
    let all = ScanRequest::all(ScanMode::MetadataOnly);
    engine
        .scan_roots_and_check_updates(all.clone(), true)
        .unwrap();
    for id in ["b", "a"] {
        engine.pause_root_watching(&[id.into()]).unwrap();
        let r = engine
            .refresh_dirty_roots(scriptmetakit::RefreshRequest {
                mode: ScanMode::MetadataOnly,
            })
            .unwrap();
        let count = usize::from(id == "b");
        assert_eq!(r.roots.len(), count);
        assert_eq!(r.catalog_snapshot.unwrap().file_items.len(), count);
        assert_eq!(
            r.update_check_result
                .map_or(0, |u| u.statuses_by_item_id.len()),
            count
        );
        assert_eq!(
            engine
                .cached_scan_result(all.clone())
                .catalog_snapshot
                .unwrap()
                .file_items
                .len(),
            2
        );
    }
}

#[test]
fn refreshing_a_cached_failure_removes_old_errors_from_the_persisted_catalog() {
    use scriptmetakit::CacheScope;
    let (tmp, mut engine) = fixture();
    let url = tmp.path().join("b.txt");
    let content = fs::read(&url).unwrap();
    fs::remove_file(&url).unwrap();
    let all = ScanRequest::all(ScanMode::MetadataOnly);
    engine
        .scan_roots_and_check_updates(all.clone(), true)
        .unwrap();
    let old = engine.export_cache(CacheScope::Catalog).unwrap();
    engine.mark_cache_persisted(CacheScope::Catalog);
    fs::write(&url, content).unwrap();
    engine
        .scan_roots_and_check_updates(scoped("b"), true)
        .unwrap();
    let saved = engine
        .export_cache_merged(CacheScope::Catalog, Some(old))
        .unwrap();
    let mut fresh = ScriptMetaKitEngine::new(engine.config().clone()).unwrap();
    fresh.set_roots(engine.roots().to_vec()).unwrap();
    fresh.load_cache(saved).unwrap();
    let updates = fresh.cached_scan_result(all).update_check_result.unwrap();
    assert_eq!(updates.statuses_by_item_id.len(), 2);
    assert!(updates.errors_by_item_id.is_empty());
    assert!(updates.failures_by_item_id.is_empty());
    assert_eq!(updates.operation.failed_units, 0);
}

#[test]
fn scoped_watch_delivery_omits_paused_catalog_with_pending_changes() {
    use scriptmetakit::{RawChangeBatch, RefreshRequest};
    let (tmp, mut engine) = fixture();
    let all = ScanRequest::all(ScanMode::FileListAndMetadata);
    engine.scan_roots_and_check_updates(all, true).unwrap();
    engine.pause_root_watching(&["a".into()]).unwrap();
    engine
        .mark_changed_paths(RawChangeBatch {
            paths: vec![tmp.path().to_path_buf()],
            overflowed: true,
        })
        .unwrap();
    let changed = engine
        .refresh_dirty_roots(RefreshRequest {
            mode: ScanMode::FileListAndMetadata,
        })
        .unwrap();
    assert_eq!(changed.roots.len(), 1);
    assert_eq!(changed.file_list_snapshots.len(), 1);
    let catalog = changed.catalog_snapshot.unwrap();
    assert_eq!(catalog.file_items.len(), 1);
    assert_eq!(catalog.file_items[0].root_id.as_ref(), "b");
    assert_eq!(engine.catalog_snapshot().unwrap().file_items.len(), 2);
}
