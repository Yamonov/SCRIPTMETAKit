//! Shared projections for explicit cache reads and watcher reconciliation.
use super::*;

#[derive(Clone, Debug, Default)]
pub(super) struct DirtyRootState {
    pub(super) dirty_directories: BTreeSet<PathBuf>,
    pub(super) requires_full_rescan: bool,
    // Only set when one of two required views has been refreshed.
    pub(super) completed: Option<ScanMode>,
}

impl DirtyRootState {
    pub(super) fn full() -> Self {
        Self {
            requires_full_rescan: true,
            ..Self::default()
        }
    }
    fn pending(&self, mode: ScanMode) -> bool {
        self.completed != Some(mode)
    }
}

impl ScriptMetaKitEngine {
    pub(super) fn updates_for_catalog(
        &self,
        snapshot: Option<&ScriptMetaCatalogSnapshot>,
        partial: bool,
    ) -> Option<Arc<UpdateCheckResult>> {
        let updates = self.update_check_result.as_ref()?;
        if partial {
            filter_update_result_to_items(updates, &snapshot?.file_items)
        } else {
            Some(Arc::clone(updates))
        }
    }

    pub(super) fn metadata_root_count(&self) -> usize {
        self.roots
            .iter()
            .filter(|root| root.purpose.includes_metadata())
            .count()
    }

    /// Project cached results without mutating the complete catalog. Filtering
    /// just the list of roots would leak items, issues and update statuses
    /// belonging to other registrations into the requested view.
    #[must_use]
    pub fn cached_scan_result(&mut self, request: ScanRequest) -> ScanResult {
        self.expire_idle_memory_cache();
        let selected = self.selected_root_indices(&request.root_ids);
        self.projected_result(&selected, request.mode)
    }

    // An empty selection here really means no roots. Only the explicit scan
    // API uses an empty input as shorthand for all registered roots.
    fn projected_result(&mut self, selected_root_indices: &[usize], mode: ScanMode) -> ScanResult {
        let root_ids: Vec<_> = selected_root_indices
            .iter()
            .map(|index| self.roots[*index].root_id.clone())
            .collect();
        let mut roots = self.snapshots_for_roots(&root_ids, mode);
        let file_list_snapshots = if mode.includes_file_list() {
            self.file_list_snapshots_for_roots(&root_ids)
        } else {
            Vec::new()
        };
        let includes_metadata = mode.includes_metadata();
        let partial = includes_metadata
            && selected_root_indices
                .iter()
                .filter(|&&i| self.roots[i].purpose.includes_metadata())
                .count()
                < self.metadata_root_count();
        let catalog_snapshot = if !includes_metadata {
            None
        } else if partial {
            let requested: BTreeSet<&str> = root_ids.iter().map(|id| id.as_ref()).collect();
            self.catalog_snapshot.as_ref().map(|snapshot| {
                Arc::new(self.catalog_snapshot_for_policy(snapshot, |root| {
                    root.purpose.includes_metadata() && requested.contains(root.root_id.as_ref())
                }))
            })
        } else {
            self.catalog_snapshot.clone()
        };
        let update_check_result = if includes_metadata {
            self.updates_for_catalog(catalog_snapshot.as_deref(), partial)
        } else {
            None
        };
        for root in &mut roots {
            let purpose = self
                .root_by_id(&root.root_id)
                .map_or(RootPurpose::FileListAndMetadata, |root| root.purpose);
            let expects_file_list = mode.includes_file_list() && purpose.includes_file_list();
            let expects_catalog = mode.includes_metadata() && purpose.includes_metadata();
            let has_file_list = !expects_file_list
                || file_list_snapshots
                    .iter()
                    .any(|snapshot| snapshot.root.root_id == root.root_id);
            let has_catalog = !expects_catalog
                || catalog_snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot
                        .roots
                        .iter()
                        .any(|catalog_root| catalog_root.root_id == root.root_id)
                });
            if root.status == RootStatus::Ready && (!has_file_list || !has_catalog) {
                root.status = RootStatus::NotLoaded;
                root.is_dirty = true;
                root.item_count = 0;
                root.error = None;
                root.state_revision = self.ensure_cache_unavailable_revision(&root.root_id);
            }
        }
        self.touch_memory_cache_if_needed();
        let operation = scan_operation_summary(&roots);
        let file_issues =
            collect_scan_file_issues(&roots, &file_list_snapshots, catalog_snapshot.as_deref());

        ScanResult {
            preferred_languages: self.config.parser.preferred_languages.clone(),
            roots,
            file_list_snapshots,
            catalog_snapshot,
            operation,
            file_issues,
            update_check_result,
            change_summary: None,
            watch_change_batch: None,
            watch_reconciliation: false,
            watch_covers_all_roots: false,
        }
    }

    pub fn mark_changed_paths(
        &mut self,
        batch: RawChangeBatch,
    ) -> ScriptMetaKitResult<Vec<ScriptMetaKitEvent>> {
        self.mark_changed_paths_excluding(batch, &BTreeSet::new())
    }

    /// Native watcher reconciliation can omit sources already read since arming.
    /// Real filesystem events must use `mark_changed_paths` without exclusions.
    #[doc(hidden)]
    pub fn mark_changed_paths_excluding(
        &mut self,
        batch: RawChangeBatch,
        excluded: &BTreeSet<RootId>,
    ) -> ScriptMetaKitResult<Vec<ScriptMetaKitEvent>> {
        self.expire_idle_memory_cache();
        let known_directory_paths = self.known_directory_paths();
        let known_file_paths = self.known_file_paths();
        let mut change_batch = route_change_batch(
            self.roots.iter().filter(|root| {
                !self.paused_watch_root_ids.contains(&root.root_id)
                    && !excluded.contains(&root.root_id)
            }),
            batch,
            ChangeRoutingOptions {
                extensions: &self.config.supported_extensions,
                skip_hidden_paths: self.config.scanner.skip_hidden,
                skip_package_paths: self.config.scanner.skip_packages,
                known_directory_paths,
                known_file_paths,
                resolved_targets_by_root: &self.resolved_watch_targets,
                resolved_sources_by_root: &self.resolved_watch_sources,
                scanner_options: &self.config.scanner,
                overflow_policy: self.config.watcher.overflow_policy,
                max_deferred_dirty_directories: self.config.cache.max_deferred_dirty_directories,
            },
        );
        let visible_root_id = self.visible_root_id.as_ref();
        change_batch.affected_roots.retain(|change| {
            self.root_by_id(&change.root_id)
                .is_some_and(|root| should_mark_dirty_for_file_event(root, visible_root_id))
        });
        if change_batch.affected_roots.is_empty() {
            if !change_batch.events.is_empty()
                || !change_batch.ignored_paths.is_empty()
                || !change_batch.rename_candidates.is_empty()
            {
                return Ok(vec![ScriptMetaKitEvent::ChangeDetected {
                    batch: change_batch,
                }]);
            }
            return Ok(Vec::new());
        }

        let now = now_timestamp_millis();
        let mut root_events = Vec::with_capacity(change_batch.affected_roots.len() + 1);

        for change in &change_batch.affected_roots {
            let root_path = self
                .root_by_id(&change.root_id)
                .map(|root| normalize_path(&root.path));
            let dirty_state = self.dirty_roots.entry(change.root_id.clone()).or_default();
            dirty_state.completed = None;
            if change.requires_full_rescan {
                dirty_state.requires_full_rescan = true;
                dirty_state.dirty_directories.clear();
            }
            if dirty_state.requires_full_rescan {
                if let Some(root_path) = root_path {
                    dirty_state.dirty_directories.insert(root_path);
                }
            } else {
                dirty_state.dirty_directories.extend(
                    change
                        .dirty_directories
                        .iter()
                        .map(|path| normalize_path(path)),
                );
            }
            let revision = self.issue_revision();
            if let Some(snapshot) = self.root_snapshots.get_mut(&change.root_id) {
                snapshot.is_dirty = true;
                snapshot.last_event_at = Some(now);
                snapshot.status = if change.requires_full_rescan {
                    RootStatus::Overflowed
                } else {
                    RootStatus::Dirty
                };
                snapshot.state_revision = revision;
            }
            root_events.push(ScriptMetaKitEvent::RootMarkedDirty {
                root_id: change.root_id.clone(),
            });
        }

        if change_batch.overflowed {
            root_events.push(ScriptMetaKitEvent::WatchOverflowed {
                affected_roots: change_batch
                    .affected_roots
                    .iter()
                    .map(|change| change.root_id.clone())
                    .collect(),
            });
        }

        let mut events = Vec::with_capacity(root_events.len() + 1);
        events.push(ScriptMetaKitEvent::ChangeDetected {
            batch: change_batch,
        });
        events.extend(root_events);
        Ok(events)
    }

    pub(super) fn snapshots_for_roots(&self, ids: &[RootId], mode: ScanMode) -> Vec<RootSnapshot> {
        ids.iter()
            .filter_map(|id| {
                let mut root = self.root_snapshots.get(id)?.clone();
                if self
                    .dirty_roots
                    .get(id)
                    .is_some_and(|state| state.pending(mode))
                {
                    root.is_dirty = true;
                    if root.status == RootStatus::Ready {
                        root.status = RootStatus::Dirty;
                    }
                }
                Some(root)
            })
            .collect()
    }

    pub(super) fn finish_refresh(&mut self, selected: &[usize], mode: ScanMode) {
        for &index in selected {
            let root = &self.roots[index];
            let id = &root.root_id;
            let Some(state) = self.dirty_roots.get_mut(id) else {
                continue;
            };
            let Some(snapshot) = self.root_snapshots.get_mut(id) else {
                continue;
            };
            if !matches!(snapshot.status, RootStatus::Ready | RootStatus::Missing) {
                snapshot.is_dirty = true;
                continue;
            }
            let files_done = !root.purpose.includes_file_list()
                || mode.includes_file_list()
                || state.completed == Some(ScanMode::FileListOnly);
            let catalog_done = !root.purpose.includes_metadata()
                || mode.includes_metadata()
                || state.completed == Some(ScanMode::MetadataOnly);
            if files_done && catalog_done {
                self.dirty_roots.remove(id);
            } else if root.purpose.includes_file_list() && root.purpose.includes_metadata() {
                state.completed = Some(mode);
            }
        }
    }

    pub fn refresh_dirty_roots(
        &mut self,
        request: RefreshRequest,
    ) -> ScriptMetaKitResult<ScanResult> {
        self.expire_idle_memory_cache();
        let _scope = self.cancellation.begin_scope();
        let active: Vec<_> = self
            .roots
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (!self.paused_watch_root_ids.contains(&r.root_id)).then_some(i))
            .collect();
        let scopes: BTreeMap<_, _> = active
            .iter()
            .filter_map(|&i| {
                let root = &self.roots[i];
                let state = self.dirty_roots.get(&root.root_id)?;
                let selected = (request.mode.includes_file_list()
                    && root.purpose.includes_file_list())
                    || (request.mode.includes_metadata() && root.purpose.includes_metadata());
                (selected && state.pending(request.mode))
                    .then(|| (root.root_id.clone(), state.clone()))
            })
            .collect();
        let summary = if scopes.is_empty() {
            None
        } else {
            self.scan_roots_inner(
                ScanRequest {
                    root_ids: scopes.keys().cloned().collect(),
                    mode: request.mode,
                },
                Some(&scopes),
            )?
            .change_summary
        };
        let mut result = self.projected_result(&active, request.mode);
        result.change_summary = summary;
        Ok(result)
    }
}
