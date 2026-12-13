//! Loading, merging and exporting cache payloads. Memory eviction and
//! watch policy remain independent of the on-disk representation.
use super::*;
use serde::{Deserialize, Serialize};

impl ScriptMetaKitEngine {
    pub fn load_cache(
        &mut self,
        payload: CachePayload,
    ) -> ScriptMetaKitResult<Vec<ScriptMetaKitEvent>> {
        self.synchronize_configuration();
        if !self.persistent_cache_enabled() {
            return Err(ScriptMetaKitError::InvalidConfig(
                "persistent cache is disabled".to_string(),
            ));
        }
        if !self.memory_cache_enabled() {
            return Err(ScriptMetaKitError::InvalidConfig(
                "memory cache is disabled; persistent cache cannot be loaded".to_string(),
            ));
        }
        let mut payload = payload.migrate()?;
        payload.validate_for_config(&self.config)?;
        payload.scope = canonical_cache_scope(payload.scope);
        match payload.scope {
            CacheScope::All => {
                let all_data = decode_all_cache_data(payload.data)?;
                if let Some(catalog) = all_data.catalog {
                    self.load_catalog_cache_data(catalog)?;
                }
                self.load_file_list_cache_snapshots(all_data.file_list_snapshots)?;
                Ok(vec![ScriptMetaKitEvent::CacheLoaded {
                    scope: CacheScope::All,
                }])
            }
            CacheScope::Catalog => {
                self.load_catalog_cache_data(decode_catalog_cache_data(payload.data)?)?;
                Ok(vec![ScriptMetaKitEvent::CacheLoaded {
                    scope: CacheScope::Catalog,
                }])
            }
            CacheScope::FileList | CacheScope::Root => {
                let snapshots: BTreeMap<RootId, Arc<FileListSnapshot>> =
                    serde_json::from_value(payload.data)
                        .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?;
                self.load_file_list_cache_snapshots(snapshots)?;
                Ok(vec![ScriptMetaKitEvent::CacheLoaded {
                    scope: payload.scope,
                }])
            }
        }
    }

    pub fn export_cache(&self, scope: CacheScope) -> ScriptMetaKitResult<CachePayload> {
        if !self.persistent_cache_enabled() {
            return Err(ScriptMetaKitError::InvalidConfig(
                "persistent cache is disabled".to_string(),
            ));
        }
        self.export_cache_merged(scope, None)
    }

    pub fn export_cache_merged(
        &self,
        scope: CacheScope,
        existing: Option<CachePayload>,
    ) -> ScriptMetaKitResult<CachePayload> {
        if self.configuration_dirty && self.config != self.applied_config {
            return Err(ScriptMetaKitError::InvalidConfig(
                "apply_configuration before exporting after direct configuration changes".into(),
            ));
        }
        if !self.persistent_cache_enabled() {
            return Err(ScriptMetaKitError::InvalidConfig(
                "persistent cache is disabled".into(),
            ));
        }
        let scope = canonical_cache_scope(scope);
        let existing = existing
            .map(CachePayload::migrate)
            .transpose()?
            .map(|mut payload| {
                payload.validate_for_config(&self.config)?;
                payload.scope = canonical_cache_scope(payload.scope);
                if payload.scope != scope {
                    return Err(ScriptMetaKitError::Cache(
                        "existing cache scope does not match requested scope".to_string(),
                    ));
                }
                Ok(payload)
            })
            .transpose()?;
        if existing.is_none() {
            self.ensure_standalone_cache_export_is_complete(scope)?;
        }
        match scope {
            CacheScope::All => {
                let existing = existing
                    .map(|payload| decode_all_cache_data(payload.data))
                    .transpose()?;
                let mut file_list_snapshots = self.merged_persistent_file_list_cache_snapshots(
                    if self.invalidate_persistent_file_list_on_next_export {
                        None
                    } else {
                        existing.as_ref().map(|data| &data.file_list_snapshots)
                    },
                );
                let catalog = self.merged_catalog_cache_data(
                    if self.invalidate_persistent_catalog_on_next_export {
                        None
                    } else {
                        existing.and_then(|data| data.catalog)
                    },
                );
                share_equal_metadata_in_file_lists(
                    &mut file_list_snapshots,
                    &catalog.catalog_snapshot.candidate_cache.records,
                );
                let data = serde_json::to_value(AllCacheDataRef {
                    catalog: catalog.as_serializable(),
                    file_list_snapshots: &file_list_snapshots,
                })
                .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?;
                Ok(CachePayload::new_for_config(
                    CacheScope::All,
                    data,
                    &self.config,
                ))
            }
            CacheScope::Catalog => {
                let existing_catalog = if self.invalidate_persistent_catalog_on_next_export {
                    None
                } else {
                    existing.map(|payload| payload.data)
                }
                .map(decode_catalog_cache_data)
                .transpose()?;
                let catalog = self.merged_catalog_cache_data(existing_catalog);
                let data = serde_json::to_value(catalog.as_serializable())
                    .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?;
                Ok(CachePayload::new_for_config(
                    CacheScope::Catalog,
                    data,
                    &self.config,
                ))
            }
            CacheScope::FileList | CacheScope::Root => {
                let existing_snapshots = existing
                    .map(|payload| {
                        serde_json::from_value::<BTreeMap<RootId, Arc<FileListSnapshot>>>(
                            payload.data,
                        )
                        .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))
                    })
                    .transpose()?;
                let snapshots = self.merged_persistent_file_list_cache_snapshots(
                    if self.invalidate_persistent_file_list_on_next_export {
                        None
                    } else {
                        existing_snapshots.as_ref()
                    },
                );
                let data = serde_json::to_value(&snapshots)
                    .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?;
                Ok(CachePayload::new_for_config(scope, data, &self.config))
            }
        }
    }

    fn ensure_standalone_cache_export_is_complete(
        &self,
        scope: CacheScope,
    ) -> ScriptMetaKitResult<()> {
        if matches!(
            scope,
            CacheScope::All | CacheScope::FileList | CacheScope::Root
        ) {
            let available = self
                .persistent_file_list_cache_snapshots()
                .into_keys()
                .collect::<BTreeSet<_>>();
            let missing = self.evicted_file_list_roots.iter().any(|root_id| {
                self.root_by_id(root_id)
                    .is_some_and(root_allows_persistent_file_list_cache)
                    && !available.contains(root_id)
            });
            if missing {
                return Err(ScriptMetaKitError::Cache(
                    "file-list memory is incomplete and no durable cache was supplied for merge"
                        .to_string(),
                ));
            }
        }
        if matches!(scope, CacheScope::All | CacheScope::Catalog) {
            let mut available = self
                .catalog_snapshot
                .iter()
                .flat_map(|snapshot| snapshot.roots.iter().map(|root| root.root_id.clone()))
                .collect::<BTreeSet<_>>();
            available.extend(
                self.pending_catalog_persistence
                    .iter()
                    .flat_map(|snapshot| snapshot.roots.iter().map(|root| root.root_id.clone())),
            );
            let missing = self.evicted_catalog_roots.iter().any(|root_id| {
                self.root_by_id(root_id)
                    .is_some_and(root_allows_persistent_catalog_cache)
                    && !available.contains(root_id)
            });
            if missing {
                return Err(ScriptMetaKitError::Cache(
                    "catalog memory is incomplete and no durable cache was supplied for merge"
                        .to_string(),
                ));
            }
        }
        Ok(())
    }

    pub fn mark_cache_persisted(&mut self, scope: CacheScope) {
        self.synchronize_configuration();
        match scope {
            CacheScope::All => {
                self.mark_file_list_cache_persisted();
                self.pending_file_list_persistence.clear();
                self.pending_catalog_persistence = None;
                self.pending_update_check_persistence = None;
                self.catalog_persistence_is_current = true;
                self.invalidate_persistent_file_list_on_next_export = false;
                self.invalidate_persistent_catalog_on_next_export = false;
            }
            CacheScope::Catalog => {
                self.pending_catalog_persistence = None;
                self.pending_update_check_persistence = None;
                self.catalog_persistence_is_current = true;
                self.invalidate_persistent_catalog_on_next_export = false;
            }
            CacheScope::FileList | CacheScope::Root => {
                self.mark_file_list_cache_persisted();
                self.pending_file_list_persistence.clear();
                self.invalidate_persistent_file_list_on_next_export = false;
            }
        }
    }

    fn mark_file_list_cache_persisted(&mut self) {
        let revisions = self
            .persistent_file_list_cache_snapshots()
            .into_iter()
            .filter_map(|(root_id, snapshot)| {
                snapshot
                    .content_revision
                    .is_available()
                    .then_some((root_id, snapshot.content_revision.clone()))
            })
            .collect::<BTreeMap<_, _>>();
        let allowed_root_ids = self
            .roots
            .iter()
            .filter(|root| root_allows_persistent_file_list_cache(root))
            .map(|root| root.root_id.clone())
            .collect::<BTreeSet<_>>();
        self.persisted_file_list_revisions
            .retain(|root_id, _| allowed_root_ids.contains(root_id));
        self.persisted_file_list_revisions.extend(revisions);
    }

    fn merged_persistent_file_list_cache_snapshots(
        &self,
        existing: Option<&BTreeMap<RootId, Arc<FileListSnapshot>>>,
    ) -> BTreeMap<RootId, Arc<FileListSnapshot>> {
        let mut snapshots = existing.cloned().unwrap_or_default();
        snapshots.retain(|root_id, snapshot| {
            self.root_by_id(root_id).is_some_and(|root| {
                root_allows_persistent_file_list_cache(root)
                    && normalize_path(&snapshot.root.path) == normalize_path(&root.path)
            })
        });
        snapshots.extend(self.persistent_file_list_cache_snapshots());
        snapshots
    }

    fn load_catalog_cache_data(&mut self, data: CatalogCacheData) -> ScriptMetaKitResult<()> {
        if !data.catalog_snapshot.candidate_cache.is_current_schema() {
            return Err(ScriptMetaKitError::CacheIncompatible(format!(
                "unsupported candidate cache schema version {}",
                data.catalog_snapshot.candidate_cache.schema_version
            )));
        }
        let previous_catalog_snapshot = self.catalog_snapshot.clone();
        let has_unpersisted_catalog_data = self.pending_catalog_persistence.is_some()
            || (self.catalog_snapshot.is_some() && !self.catalog_persistence_is_current);
        let CatalogCacheData {
            mut catalog_snapshot,
            update_check_result,
        } = self.merged_catalog_cache_data(Some(data));
        if !self.catalog_snapshot_matches_policy(&catalog_snapshot, root_allows_memory_cache) {
            catalog_snapshot =
                self.catalog_snapshot_for_policy(&catalog_snapshot, root_allows_memory_cache);
        }
        let unchanged_root_ids = catalog_snapshot
            .roots
            .iter()
            .filter(|root| {
                previous_catalog_snapshot.as_ref().is_some_and(|previous| {
                    catalog_root_content_equal(previous, &catalog_snapshot, &root.root_id)
                })
            })
            .map(|root| root.root_id.clone())
            .collect::<BTreeSet<_>>();
        for root in &mut catalog_snapshot.roots {
            let root_id = root.root_id.clone();
            let mut current_root = self
                .root_snapshots
                .get(&root_id)
                .cloned()
                .unwrap_or_else(|| RootSnapshot::new(root_id.clone(), root.path.clone()));
            if !unchanged_root_ids.contains(&root_id) {
                current_root.state_revision = self.issue_revision();
            }
            self.root_snapshots.insert(root_id, current_root.clone());
            *root = current_root;
        }
        self.update_check_result = update_check_result
            .as_ref()
            .and_then(|result| filter_update_result_to_items(result, &catalog_snapshot.file_items));
        self.catalog_snapshot = Some(Arc::new(catalog_snapshot));
        self.catalog_persistence_is_current = !has_unpersisted_catalog_data;
        let loaded_root_ids = self
            .catalog_snapshot
            .iter()
            .flat_map(|snapshot| snapshot.roots.iter().map(|root| root.root_id.clone()))
            .collect::<Vec<_>>();
        if let Some(snapshot) = self.catalog_snapshot.as_ref() {
            for root in &snapshot.roots {
                self.evicted_catalog_roots.remove(&root.root_id);
            }
        }
        for root_id in loaded_root_ids {
            self.refresh_cache_unavailable_revision(&root_id);
        }
        self.reconcile_cached_metadata_sharing();
        self.enforce_memory_node_limit();
        self.rebuild_known_path_index();
        self.touch_memory_cache_if_needed();
        Ok(())
    }

    fn load_file_list_cache_snapshots(
        &mut self,
        snapshots: BTreeMap<RootId, Arc<FileListSnapshot>>,
    ) -> ScriptMetaKitResult<()> {
        for (root_id, snapshot) in snapshots {
            let Some(root) = self.root_by_id(&root_id) else {
                continue;
            };
            if !root_allows_persistent_file_list_cache(root)
                || normalize_path(&snapshot.root.path) != normalize_path(&root.path)
            {
                continue;
            }
            if self.should_store_file_list_snapshot(&root_id) {
                if self.pending_file_list_persistence.contains_key(&root_id)
                    || self.file_list_snapshots.contains_key(&root_id)
                {
                    continue;
                }
                let mut snapshot = snapshot.as_ref().clone();
                let mut current_root = self
                    .root_snapshots
                    .get(&root_id)
                    .cloned()
                    .unwrap_or_else(|| RootSnapshot::new(root_id.clone(), root.path.clone()));
                current_root.state_revision = self.issue_revision();
                snapshot.root = current_root.clone();
                snapshot.content_revision = if snapshot.children.is_some() {
                    self.issue_revision()
                } else {
                    SnapshotRevision::default()
                };
                let snapshot = Arc::new(snapshot);
                self.root_snapshots.insert(root_id.clone(), current_root);
                self.evicted_file_list_roots.remove(&root_id);
                if snapshot.content_revision.is_available() {
                    self.persisted_file_list_revisions
                        .insert(root_id.clone(), snapshot.content_revision.clone());
                }
                self.file_list_snapshots.insert(root_id.clone(), snapshot);
                self.refresh_cache_unavailable_revision(&root_id);
            }
        }
        self.reconcile_cached_metadata_sharing();
        let loaded_snapshots = self
            .file_list_snapshots
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for snapshot in &loaded_snapshots {
            self.replace_resolved_watch_paths(snapshot);
        }
        self.rebuild_known_path_index();
        self.enforce_memory_node_limit();
        self.touch_memory_cache_if_needed();
        Ok(())
    }

    fn reconcile_cached_metadata_sharing(&mut self) {
        if self.file_list_snapshots.is_empty() && self.pending_file_list_persistence.is_empty() {
            return;
        }
        let Some(catalog) = self.catalog_snapshot.as_ref() else {
            return;
        };
        let records = &catalog.candidate_cache.records;
        let by_path = metadata_records_by_path(records);
        share_equal_metadata_with_index(&mut self.file_list_snapshots, &by_path);
        share_equal_metadata_with_index(&mut self.pending_file_list_persistence, &by_path);
    }

    fn merged_catalog_cache_data(&self, existing: Option<CatalogCacheData>) -> CatalogCacheData {
        let allowed_roots = self
            .roots
            .iter()
            .filter(|root| root_allows_persistent_catalog_cache(root))
            .collect::<Vec<_>>();
        let allowed_by_id = allowed_roots
            .iter()
            .map(|root| (root.root_id.clone(), *root))
            .collect::<BTreeMap<_, _>>();
        let mut roots_by_id = BTreeMap::<RootId, RootSnapshot>::new();
        let mut records_by_root = BTreeMap::<RootId, Vec<CandidateRecord>>::new();
        let mut source_revision = Uuid::new_v4();
        let mut built_at = 0;
        let mut merged_update_result: Option<UpdateCheckResult> = None;

        let mut merge_source =
            |snapshot: &ScriptMetaCatalogSnapshot, update_result: Option<&UpdateCheckResult>| {
                source_revision = snapshot.source_revision;
                built_at = built_at.max(snapshot.candidate_cache.built_at);
                let source_root_ids = snapshot
                    .roots
                    .iter()
                    .filter_map(|root| {
                        allowed_by_id.get(&root.root_id).and_then(|registration| {
                            (normalize_path(&root.path) == normalize_path(&registration.path))
                                .then_some(root.root_id.clone())
                        })
                    })
                    .collect::<BTreeSet<_>>();
                for root in &snapshot.roots {
                    if source_root_ids.contains(&root.root_id) {
                        roots_by_id.insert(root.root_id.clone(), root.clone());
                        // An authoritative replacement supersedes the older cache
                        // even if the script no longer has an update result.
                        if let Some(previous) = records_by_root.remove(&root.root_id) {
                            forget_records(&mut merged_update_result, &previous);
                        }
                    }
                }
                for record in &snapshot.candidate_cache.records {
                    if source_root_ids.contains(&record.root_id) {
                        records_by_root
                            .entry(record.root_id.clone())
                            .or_default()
                            .push(record.clone());
                    }
                }
                if let Some(update_result) = update_result {
                    merge_update_check_result(&mut merged_update_result, update_result);
                }
            };

        if let Some(existing) = existing.as_ref() {
            merge_source(
                &existing.catalog_snapshot,
                existing.update_check_result.as_deref(),
            );
        }
        if let Some(current) = self.catalog_snapshot.as_ref() {
            merge_source(current, self.update_check_result.as_deref());
        }
        if let Some(pending) = self.pending_catalog_persistence.as_ref() {
            merge_source(pending, self.pending_update_check_persistence.as_deref());
        }

        let roots = allowed_roots
            .iter()
            .filter_map(|root| roots_by_id.remove(&root.root_id))
            .collect::<Vec<_>>();
        let mut records = records_by_root.into_values().flatten().collect::<Vec<_>>();
        records.sort_by(|lhs, rhs| lhs.identity_path.cmp(&rhs.identity_path));
        let candidate_cache = CandidateCache {
            schema_version: CandidateCache::CURRENT_SCHEMA_VERSION,
            built_at: if built_at == 0 {
                now_timestamp_millis()
            } else {
                built_at
            },
            registered_roots: registered_root_signatures(&allowed_roots),
            records,
        };
        let file_items = file_items_from_cache(&candidate_cache);
        let all_items = deduplicated_items(&file_items);
        let catalog_snapshot = ScriptMetaCatalogSnapshot {
            source_revision,
            roots,
            all_items,
            file_items,
            candidate_cache,
        };
        let update_check_result = merged_update_result
            .as_ref()
            .and_then(|result| filter_update_result_to_items(result, &catalog_snapshot.file_items));
        CatalogCacheData {
            catalog_snapshot,
            update_check_result,
        }
    }

    fn persistent_file_list_cache_snapshots(&self) -> BTreeMap<RootId, Arc<FileListSnapshot>> {
        let mut snapshots = self
            .file_list_snapshots
            .iter()
            .filter(|(root_id, snapshot)| {
                snapshot.children.is_some()
                    && self.root_by_id(root_id).is_some_and(|root| {
                        root_allows_persistent_file_list_cache(root)
                            && normalize_path(&snapshot.root.path) == normalize_path(&root.path)
                    })
            })
            .map(|(root_id, snapshot)| (root_id.clone(), Arc::clone(snapshot)))
            .collect::<BTreeMap<_, _>>();
        snapshots.extend(
            self.pending_file_list_persistence
                .iter()
                .filter(|(root_id, snapshot)| {
                    snapshot.children.is_some()
                        && self
                            .root_by_id(root_id)
                            .is_some_and(root_allows_persistent_file_list_cache)
                })
                .map(|(root_id, snapshot)| (root_id.clone(), Arc::clone(snapshot))),
        );
        snapshots
    }
}

#[derive(Clone, Debug)]
struct CatalogCacheData {
    catalog_snapshot: ScriptMetaCatalogSnapshot,
    update_check_result: Option<Arc<UpdateCheckResult>>,
}

impl CatalogCacheData {
    fn as_serializable(&self) -> CatalogCacheDataRef<'_> {
        CatalogCacheDataRef {
            catalog_snapshot: CatalogCacheSnapshotRef {
                source_revision: self.catalog_snapshot.source_revision,
                roots: &self.catalog_snapshot.roots,
                candidate_cache: &self.catalog_snapshot.candidate_cache,
            },
            update_check_result: self.update_check_result.as_deref(),
        }
    }
}

// The candidate records are authoritative. Derived item lists are rebuilt after
// loading instead of serializing the same metadata three times in the catalog.
#[derive(Debug, Serialize)]
struct CatalogCacheSnapshotRef<'a> {
    source_revision: Uuid,
    roots: &'a [RootSnapshot],
    candidate_cache: &'a CandidateCache,
}

#[derive(Debug, Deserialize)]
struct CatalogCacheSnapshotData {
    source_revision: Uuid,
    roots: Vec<RootSnapshot>,
    candidate_cache: CandidateCache,
}

#[derive(Debug, Serialize)]
struct CatalogCacheDataRef<'a> {
    catalog_snapshot: CatalogCacheSnapshotRef<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    update_check_result: Option<&'a UpdateCheckResult>,
}

#[derive(Debug)]
struct AllCacheData {
    catalog: Option<CatalogCacheData>,
    file_list_snapshots: BTreeMap<RootId, Arc<FileListSnapshot>>,
}

#[derive(Debug, Serialize)]
struct AllCacheDataRef<'a> {
    catalog: CatalogCacheDataRef<'a>,
    file_list_snapshots: &'a BTreeMap<RootId, Arc<FileListSnapshot>>,
}

fn decode_all_cache_data(mut data: serde_json::Value) -> ScriptMetaKitResult<AllCacheData> {
    if data.get("catalog").is_some() || data.get("file_list_snapshots").is_some() {
        let fields = data
            .as_object_mut()
            .ok_or_else(|| ScriptMetaKitError::Cache("cache data is not an object".into()))?;
        let catalog = fields
            .remove("catalog")
            .filter(|value| !value.is_null())
            .map(decode_catalog_cache_data)
            .transpose()?;
        let file_list_snapshots = fields
            .remove("file_list_snapshots")
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?
            .unwrap_or_default();
        return Ok(AllCacheData {
            catalog,
            file_list_snapshots,
        });
    }
    Ok(AllCacheData {
        catalog: Some(decode_catalog_cache_data(data)?),
        file_list_snapshots: BTreeMap::new(),
    })
}

fn decode_catalog_cache_data(mut data: serde_json::Value) -> ScriptMetaKitResult<CatalogCacheData> {
    let fields = data
        .as_object_mut()
        .ok_or_else(|| ScriptMetaKitError::Cache("catalog data is not an object".into()))?;
    let update_check_result = fields
        .remove("update_check_result")
        .filter(|value| !value.is_null())
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?;
    let mut snapshot = fields.remove("catalog_snapshot").unwrap_or(data);
    if let Some(fields) = snapshot.as_object_mut() {
        // Older schemas included these derived lists. Drop them before decoding
        // candidate records so their strings never become duplicate Arc values.
        fields.remove("all_items");
        fields.remove("file_items");
    }
    let CatalogCacheSnapshotData {
        source_revision,
        roots,
        candidate_cache,
    } = serde_json::from_value(snapshot)
        .map_err(|error| ScriptMetaKitError::Cache(error.to_string()))?;
    Ok(CatalogCacheData {
        catalog_snapshot: ScriptMetaCatalogSnapshot {
            source_revision,
            roots,
            candidate_cache,
            all_items: Vec::new(),
            file_items: Vec::new(),
        },
        update_check_result,
    })
}

#[cfg(test)]
mod tests {
    use super::decode_all_cache_data;
    #[test]
    fn decodes_all_cache_with_file_list_snapshots_only() {
        let data = serde_json::json!({
            "file_list_snapshots": {}
        });

        let cache = decode_all_cache_data(data).expect("decode all cache");

        assert!(cache.catalog.is_none());
        assert!(cache.file_list_snapshots.is_empty());
    }
}
