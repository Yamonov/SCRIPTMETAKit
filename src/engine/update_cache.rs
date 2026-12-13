//! An update can only be reused for one unambiguous distribution identity.
//! Public item IDs are paths; two registered roots can expose the same path.
use super::*;

// Paths remain the external keys. Only the resolved path and the three
// inputs used by the resolver determine whether work or results can be shared.
#[derive(Eq, PartialEq, Hash)]
pub(super) struct DistributionIdentity<'a> {
    path: &'a Path,
    script: &'a str,
    version: Option<&'a str>,
    meta_url: Option<&'a str>,
}

impl<'a> From<&'a ScriptMetaItem> for DistributionIdentity<'a> {
    fn from(item: &'a ScriptMetaItem) -> Self {
        Self {
            path: &item.identity_path,
            script: &item.script_id,
            version: item.version.as_deref(),
            meta_url: item.meta_url.as_ref().map(|url| url.as_str()),
        }
    }
}

fn same_distribution(a: &ScriptMetaItem, b: &ScriptMetaItem) -> bool {
    DistributionIdentity::from(a) == DistributionIdentity::from(b)
}

fn sources(items: &[ScriptMetaItemRef]) -> BTreeMap<String, Option<&ScriptMetaItem>> {
    let mut by_path = BTreeMap::<String, Option<&ScriptMetaItem>>::new();
    for item in items {
        by_path
            .entry(item.item_id())
            .and_modify(|stored| {
                if stored.is_some_and(|prior| !same_distribution(prior, item)) {
                    *stored = None;
                }
            })
            .or_insert(Some(item));
    }
    by_path
}

impl UpdateCheckResult {
    fn forget(&mut self, id: &str) {
        self.resolutions_by_item_id.remove(id);
        self.failures_by_item_id.remove(id);
        self.errors_by_item_id.remove(id);
        self.statuses_by_item_id.remove(id);
    }

    fn recount(&mut self) {
        let total = self.statuses_by_item_id.len();
        let mut failed = 0;
        let mut cancelled = false;
        for status in self.statuses_by_item_id.values() {
            if matches!(status, UpdateStatus::Failed | UpdateStatus::Cancelled) {
                failed += 1
            }
            cancelled |= *status == UpdateStatus::Cancelled;
        }
        self.operation = if cancelled {
            OperationSummary::cancelled(total, total, failed)
        } else {
            OperationSummary::finished(total, total, failed)
        };
        if let Some(latest) = self
            .resolutions_by_item_id
            .values()
            .map(|r| r.checked_at)
            .chain(self.failures_by_item_id.values().map(|f| f.checked_at))
            .max()
        {
            self.checked_at = latest;
        }
    }

    fn selected(&self, keep: impl Fn(&String) -> bool) -> Option<Arc<Self>> {
        fn copy_matches<V: Clone>(
            source: &BTreeMap<String, V>,
            keep: &impl Fn(&String) -> bool,
        ) -> BTreeMap<String, V> {
            source
                .iter()
                .filter(|(id, _)| keep(id))
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect()
        }
        let mut out = Self {
            checked_at: self.checked_at,
            operation: OperationSummary::default(),
            statuses_by_item_id: copy_matches(&self.statuses_by_item_id, &keep),
            errors_by_item_id: copy_matches(&self.errors_by_item_id, &keep),
            resolutions_by_item_id: copy_matches(&self.resolutions_by_item_id, &keep),
            failures_by_item_id: copy_matches(&self.failures_by_item_id, &keep),
        };
        out.recount();
        (!out.is_empty()).then(|| Arc::new(out))
    }

    fn is_empty(&self) -> bool {
        self.statuses_by_item_id.is_empty()
            && self.resolutions_by_item_id.is_empty()
            && self.failures_by_item_id.is_empty()
            && self.errors_by_item_id.is_empty()
    }

    fn overlay(&mut self, source: &Self) {
        for id in source.statuses_by_item_id.keys() {
            self.forget(id);
        }
        self.checked_at = self.checked_at.max(source.checked_at);
        self.statuses_by_item_id
            .extend(source.statuses_by_item_id.clone());
        self.resolutions_by_item_id
            .extend(source.resolutions_by_item_id.clone());
        self.errors_by_item_id
            .extend(source.errors_by_item_id.clone());
        self.failures_by_item_id
            .extend(source.failures_by_item_id.clone());
        self.recount();
    }
}

pub(super) fn filter_update_result_to_items(
    result: &UpdateCheckResult,
    items: &[ScriptMetaItemRef],
) -> Option<Arc<UpdateCheckResult>> {
    let available = sources(items);
    result.selected(|id| matches!(available.get(id), Some(Some(_))))
}

pub(super) fn merge_update_check_result(
    target: &mut Option<UpdateCheckResult>,
    source: &UpdateCheckResult,
) {
    if let Some(target) = target {
        target.overlay(source)
    } else {
        *target = Some(source.clone())
    }
}

pub(super) fn forget_records(target: &mut Option<UpdateCheckResult>, records: &[CandidateRecord]) {
    if let Some(target) = target {
        for item in records.iter().filter_map(|rec| rec.item.as_ref()) {
            target.forget(&item.item_id());
        }
    }
}

impl ScriptMetaKitEngine {
    pub(super) fn preserved_update_result(
        &self,
        previous: Option<&ScriptMetaCatalogSnapshot>,
        previous_result: Option<&UpdateCheckResult>,
        current_items: &[ScriptMetaItemRef],
    ) -> Option<Arc<UpdateCheckResult>> {
        if !self.memory_cache_enabled() || !self.config.cache.preserve_update_results {
            return None;
        }
        let result = previous_result?;
        let before = sources(&previous?.file_items);
        let after = sources(current_items);
        result.selected(|id| {
            let (Some(Some(old)), Some(Some(new))) = (before.get(id), after.get(id)) else {
                return false;
            };
            same_distribution(old, new)
        })
    }

    pub(super) fn store_update_check_result(
        &mut self,
        checked_items: &[ScriptMetaItemRef],
        result: Arc<UpdateCheckResult>,
        mode: UpdateCheckCacheMode,
    ) {
        let checked = sources(checked_items);
        let merge = |prior: Option<Arc<UpdateCheckResult>>,
                     catalog: Option<&ScriptMetaCatalogSnapshot>| {
            let current = catalog.map(|c| sources(&c.file_items));
            let valid = |id: &String| {
                let Some(Some(input)) = checked.get(id) else {
                    return false;
                };
                match current.as_ref().and_then(|m| m.get(id)) {
                    Some(Some(item)) => same_distribution(input, item),
                    Some(None) => false,
                    None => true,
                }
            };
            let scoped = if checked.keys().all(&valid) {
                Some(result.clone())
            } else {
                result.selected(valid)
            };
            let Some(mut base) = prior.filter(|_| mode == UpdateCheckCacheMode::Merge) else {
                return scoped;
            };
            let next = Arc::make_mut(&mut base);
            for id in checked.keys() {
                next.forget(id);
            }
            if let Some(ref update) = scoped {
                next.overlay(update)
            } else {
                next.recount()
            }
            (!next.is_empty()).then_some(base)
        };
        self.update_check_result = merge(
            self.update_check_result.take(),
            self.catalog_snapshot.as_deref(),
        );
        if let Some(pending) = self.pending_catalog_persistence.as_deref() {
            self.pending_update_check_persistence =
                merge(self.pending_update_check_persistence.take(), Some(pending));
        }
        self.catalog_persistence_is_current = false;
    }
}
