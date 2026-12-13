//! Distribution checks, progress callbacks and retry policy.
use super::update_cache::DistributionIdentity;
use super::*;
use std::collections::{HashMap, hash_map::Entry};

impl ScriptMetaKitEngine {
    /// Report one progress sequence per resolved distribution. The default is
    /// one per input path. Result keys and operation counts always remain path-based.
    pub fn set_group_update_progress(&mut self, enabled: bool) {
        self.group_update_progress = enabled;
    }

    pub async fn check_updates(
        &mut self,
        request: UpdateCheckRequest,
    ) -> ScriptMetaKitResult<Arc<UpdateCheckResult>> {
        let _operation_scope = self.cancellation.begin_scope();
        self.check_updates_items(&request.items, None, UpdateCheckCacheMode::Replace)
    }

    pub async fn check_updates_with_progress(
        &mut self,
        request: UpdateCheckRequest,
        mut progress: impl FnMut(UpdateCheckProgress),
    ) -> ScriptMetaKitResult<Arc<UpdateCheckResult>> {
        let _operation_scope = self.cancellation.begin_scope();
        self.check_updates_items(
            &request.items,
            Some(&mut progress),
            UpdateCheckCacheMode::Replace,
        )
    }

    pub async fn check_updates_for_items(
        &mut self,
        items: &[ScriptMetaItemRef],
    ) -> ScriptMetaKitResult<Arc<UpdateCheckResult>> {
        let _operation_scope = self.cancellation.begin_scope();
        self.check_updates_items(items, None, UpdateCheckCacheMode::Replace)
    }

    pub async fn check_updates_for_items_with_progress(
        &mut self,
        items: &[ScriptMetaItemRef],
        mut progress: impl FnMut(UpdateCheckProgress),
    ) -> ScriptMetaKitResult<Arc<UpdateCheckResult>> {
        let _operation_scope = self.cancellation.begin_scope();
        self.check_updates_items(items, Some(&mut progress), UpdateCheckCacheMode::Replace)
    }

    pub async fn check_update_for_item(
        &mut self,
        item: ScriptMetaItemRef,
    ) -> ScriptMetaKitResult<Arc<UpdateCheckResult>> {
        let _operation_scope = self.cancellation.begin_scope();
        self.check_updates_items(&[item], None, UpdateCheckCacheMode::Merge)
    }

    pub async fn check_update_for_item_with_progress(
        &mut self,
        item: ScriptMetaItemRef,
        mut progress: impl FnMut(UpdateCheckProgress),
    ) -> ScriptMetaKitResult<Arc<UpdateCheckResult>> {
        let _operation_scope = self.cancellation.begin_scope();
        self.check_updates_items(&[item], Some(&mut progress), UpdateCheckCacheMode::Merge)
    }

    pub(super) fn check_updates_items(
        &mut self,
        items: &[ScriptMetaItemRef],
        mut progress: Option<&mut dyn FnMut(UpdateCheckProgress)>,
        cache_mode: UpdateCheckCacheMode,
    ) -> ScriptMetaKitResult<Arc<UpdateCheckResult>> {
        self.expire_idle_memory_cache();
        if !self.config.update_check.enabled {
            return Err(ScriptMetaKitError::InvalidConfig(
                "update checking is disabled".to_string(),
            ));
        }
        let checked_at = now_timestamp_millis();
        let mut result = UpdateCheckResult {
            checked_at,
            operation: OperationSummary::default(),
            resolutions_by_item_id: BTreeMap::new(),
            failures_by_item_id: BTreeMap::new(),
            errors_by_item_id: BTreeMap::new(),
            statuses_by_item_id: BTreeMap::new(),
        };
        let plan = update_work_groups(items);
        let groups = &plan.groups;
        let grouped = self.group_update_progress;
        let total_items = if grouped {
            plan.work_count
        } else {
            items.len()
        };

        let retry_attempts = self.config.update_check.retry_attempts;
        let retry_initial_delay_millis = self.config.update_check.retry_initial_delay_millis;
        let retry_backoff_multiplier = self.config.update_check.retry_backoff_multiplier;
        let max_retry_delay_millis = self.config.update_check.max_retry_delay_millis;
        let retry_policy = UpdateRetryPolicy {
            attempts: retry_attempts,
            initial_delay_millis: retry_initial_delay_millis,
            backoff_multiplier: retry_backoff_multiplier,
            max_delay_millis: max_retry_delay_millis,
        };
        let update_resolver = UpdateResolver::new_with_cancellation_retry_and_http_cache(
            DistributionResolverOptions {
                request_timeout_millis: self
                    .config
                    .update_check
                    .request_timeout_millis
                    .or(self.config.update_check.resource_timeout_millis),
                resource_timeout_millis: self.config.update_check.resource_timeout_millis,
                // Parsed/source singleflight state is operation-local. HTTP
                // validators and their bounded response bodies are supplied
                // separately by the engine for conditional revalidation.
                cache_enabled: true,
                ..DistributionResolverOptions::default()
            },
            self.cancellation.clone(),
            retry_attempts,
            if self.memory_cache_enabled() && self.config.update_check.cache_network_responses {
                self.http_validation_cache.clone()
            } else {
                HttpValidationCache::default()
            },
        )?;

        emit_update_progress(
            &mut progress,
            0,
            total_items,
            None,
            None,
            UpdateCheckProgressPhase::Started,
            || format!("Starting update check for {total_items} item(s)"),
        );

        let group_parallelism = self
            .config
            .update_check
            .max_concurrent_meta_url_checks
            .max(1)
            .min(groups.len().max(1));
        let mut completed_items = 0usize;

        let next_group_index = AtomicUsize::new(0);
        let (sender, receiver) = mpsc::channel();
        let report_progress = progress.is_some();
        thread::scope(|scope| {
            for _ in 0..group_parallelism {
                let next_group_index = &next_group_index;
                let sender = sender.clone();
                let update_resolver = update_resolver.clone();
                let cancellation = self.cancellation.clone();
                scope.spawn(move || {
                    loop {
                        if cancellation.is_cancelled() {
                            break;
                        }
                        let group_index = next_group_index.fetch_add(1, Ordering::Relaxed);
                        let Some(group) = groups.get(group_index) else {
                            break;
                        };
                        for &item_index in group {
                            if cancellation.is_cancelled() {
                                break;
                            }
                            let item = &items[item_index];
                            if report_progress {
                                let _ = sender.send(UpdateWorkEvent::Checking(item_index));
                            }
                            let resolved_result = resolve_update_item_with_retry(
                                &update_resolver,
                                item,
                                retry_policy,
                                &cancellation,
                                |error| {
                                    if report_progress {
                                        let _ = sender.send(UpdateWorkEvent::Retrying(
                                            item_index,
                                            error.to_string(),
                                        ));
                                    }
                                },
                            );
                            if cancellation.is_cancelled() {
                                break;
                            }
                            let _ = sender.send(UpdateWorkEvent::Finished(
                                item_index,
                                Box::new(resolved_result),
                            ));
                        }
                    }
                });
            }
            drop(sender);

            for event in receiver {
                let index = event.index();
                let others = plan.aliases.get(&index).map_or(&[][..], Vec::as_slice);
                let notification = event.apply(&mut result, items, others, checked_at);
                if progress.is_none() {
                    continue;
                }
                let visible = if grouped { &[][..] } else { others };
                for entry in std::iter::once(index).chain(visible.iter().copied()) {
                    if matches!(notification, ItemNotification::Finished(_)) {
                        completed_items += 1;
                    }
                    let item = &items[entry];
                    let id = &item.script_id;
                    emit_update_progress(
                        &mut progress,
                        completed_items,
                        total_items,
                        Some(&item.item_id()),
                        Some(id),
                        notification.phase(),
                        || notification.message(id, completed_items, total_items),
                    );
                }
            }
        });

        let was_cancelled = self.cancellation.is_cancelled();
        if was_cancelled {
            mark_unchecked_update_items_cancelled(&mut result, items, checked_at);
            // Cancellation closes every pending path. Keep the legacy final count
            // for path callbacks and never exceed the opted-in group count.
            completed_items = if grouped {
                total_items
            } else {
                result.statuses_by_item_id.len()
            };
        }
        let completed_paths = if was_cancelled {
            result.statuses_by_item_id.len()
        } else {
            items.len()
        };
        let failed_items = result
            .statuses_by_item_id
            .values()
            .filter(|status| matches!(status, UpdateStatus::Failed | UpdateStatus::Cancelled))
            .count();
        result.operation = if was_cancelled {
            OperationSummary::cancelled(items.len(), completed_paths, failed_items)
        } else {
            OperationSummary::finished(items.len(), completed_paths, failed_items)
        };

        emit_update_progress(
            &mut progress,
            completed_items,
            total_items,
            None,
            None,
            if was_cancelled {
                UpdateCheckProgressPhase::Cancelled
            } else {
                UpdateCheckProgressPhase::Finished
            },
            || {
                if was_cancelled {
                    format!("Cancelled update check after {completed_items}/{total_items} item(s)")
                } else {
                    format!("Finished update check for {total_items} item(s)")
                }
            },
        );

        let result = Arc::new(result);
        if self.memory_cache_enabled() {
            self.store_update_check_result(items, Arc::clone(&result), cache_mode);
            self.touch_memory_cache_if_needed();
        }

        Ok(result)
    }
}

fn emit_update_progress(
    progress: &mut Option<&mut dyn FnMut(UpdateCheckProgress)>,
    completed_items: usize,
    total_items: usize,
    item_id: Option<&str>,
    script_id: Option<&str>,
    phase: UpdateCheckProgressPhase,
    message: impl FnOnce() -> String,
) {
    let Some(progress) = progress.as_deref_mut() else {
        return;
    };
    progress(UpdateCheckProgress {
        completed_items,
        total_items,
        item_id: item_id.map(str::to_owned),
        script_id: script_id.map(str::to_owned),
        phase,
        message: message(),
    });
}

enum UpdateWorkEvent {
    Checking(usize),
    Retrying(usize, String),
    Finished(usize, Box<ScriptMetaKitResult<ResolvedItemUpdate>>),
}

impl UpdateWorkEvent {
    fn index(&self) -> usize {
        match self {
            Self::Checking(index) | Self::Retrying(index, _) | Self::Finished(index, _) => *index,
        }
    }
    fn apply(
        self,
        result: &mut UpdateCheckResult,
        items: &[ScriptMetaItemRef],
        others: &[usize],
        checked_at: crate::TimestampMillis,
    ) -> ItemNotification {
        match self {
            Self::Checking(_) => ItemNotification::Checking,
            Self::Retrying(_, reason) => ItemNotification::Retrying(reason),
            Self::Finished(index, outcome) => {
                // Failures contain the original path and must be rebuilt per entry.
                for &other in others {
                    let item = &items[other];
                    apply_update_item_result(
                        result,
                        item,
                        item.item_id(),
                        checked_at,
                        (*outcome).clone(),
                    );
                }
                let item = &items[index];
                ItemNotification::Finished(apply_update_item_result(
                    result,
                    item,
                    item.item_id(),
                    checked_at,
                    *outcome,
                ))
            }
        }
    }
}

enum ItemNotification {
    Checking,
    Retrying(String),
    Finished(UpdateStatus),
}

impl ItemNotification {
    fn phase(&self) -> UpdateCheckProgressPhase {
        match self {
            Self::Checking => UpdateCheckProgressPhase::Checking,
            Self::Retrying(_) => UpdateCheckProgressPhase::Retrying,
            Self::Finished(UpdateStatus::Failed) => UpdateCheckProgressPhase::FailedItem,
            Self::Finished(_) => UpdateCheckProgressPhase::FinishedItem,
        }
    }

    fn message(&self, id: &str, completed: usize, total: usize) -> String {
        match self {
            Self::Checking => format!("checking {id}"),
            Self::Retrying(reason) => format!("retrying {id} after failure: {reason}"),
            Self::Finished(UpdateStatus::Failed) => format!("{completed}/{total} failed {id}"),
            Self::Finished(_) => format!("{completed}/{total} finished {id}"),
        }
    }
}

#[derive(Default)]
pub(super) struct UpdateWorkPlan {
    pub(super) groups: Vec<Vec<usize>>,
    pub(super) aliases: HashMap<usize, Vec<usize>>,
    pub(super) work_count: usize,
}

pub(super) fn update_work_groups(items: &[ScriptMetaItemRef]) -> UpdateWorkPlan {
    let mut plan = UpdateWorkPlan::default();
    let mut sources = HashMap::new();
    let mut first = HashMap::new();

    for (index, item) in items.iter().enumerate() {
        // Never resolve a path here. Missing or relative identities supplied
        // by external callers cannot prove two entries refer to one file.
        if item.identity_path.is_absolute() {
            match first.entry(DistributionIdentity::from(item.as_ref())) {
                Entry::Occupied(entry) => {
                    plan.aliases.entry(*entry.get()).or_default().push(index);
                    continue;
                }
                Entry::Vacant(entry) => {
                    entry.insert(index);
                }
            }
        }
        plan.work_count += 1;
        if item.is_update_checkable()
            && let Some(url) = &item.meta_url
        {
            let group = *sources.entry(url.as_str()).or_insert_with(|| {
                plan.groups.push(Vec::new());
                plan.groups.len() - 1
            });
            plan.groups[group].push(index);
        } else {
            plan.groups.push(vec![index]);
        }
    }
    plan
}

fn resolve_update_item_with_retry(
    update_resolver: &UpdateResolver,
    item: &ScriptMetaItem,
    policy: UpdateRetryPolicy,
    cancellation: &OperationCancellation,
    mut retry: impl FnMut(&ScriptMetaKitError),
) -> ScriptMetaKitResult<ResolvedItemUpdate> {
    let mut attempt = 0usize;
    loop {
        if cancellation.is_cancelled() {
            return Err(ScriptMetaKitError::Timeout(
                "update resolution was cancelled".to_string(),
            ));
        }
        if let Some(meta_url) = item.meta_url.as_ref()
            && let Some(error) = update_resolver.terminal_source_failure(meta_url)?
        {
            return Err(error.as_ref().clone());
        }
        match update_resolver.resolve_item(item) {
            Ok(resolved) => return Ok(resolved),
            Err(error) => {
                if attempt >= policy.attempts
                    || cancellation.is_cancelled()
                    || !is_retryable_update_error(&error)
                    || update_resolver.is_terminal_source_failure(&error)?
                {
                    return Err(error);
                }
                retry(&error);
                let delay = update_retry_delay(
                    policy.initial_delay_millis,
                    policy.backoff_multiplier,
                    attempt,
                );
                let server_delay = retry_after_hint_millis(&error)
                    .map(Duration::from_millis)
                    .unwrap_or_default();
                let delay = delay.max(server_delay);
                if delay > Duration::from_millis(policy.max_delay_millis) {
                    return Err(error);
                }
                attempt += 1;
                if cancellation.wait_for_cancellation(delay) {
                    return Err(ScriptMetaKitError::Timeout(
                        "update resolution was cancelled".to_string(),
                    ));
                }
            }
        }
    }
}

pub(super) fn update_retry_delay(
    initial_delay_millis: u64,
    backoff_multiplier: u32,
    retry_index: usize,
) -> Duration {
    let multiplier = u64::from(backoff_multiplier.max(1));
    let mut delay_millis = initial_delay_millis;
    for _ in 0..retry_index {
        delay_millis = delay_millis.saturating_mul(multiplier);
    }
    Duration::from_millis(delay_millis)
}

fn is_retryable_update_error(error: &ScriptMetaKitError) -> bool {
    matches!(
        error,
        ScriptMetaKitError::Url(_) | ScriptMetaKitError::Io { .. } | ScriptMetaKitError::Timeout(_)
    )
}

fn apply_update_item_result(
    result: &mut UpdateCheckResult,
    item: &ScriptMetaItem,
    item_id: String,
    checked_at: crate::TimestampMillis,
    resolved_result: ScriptMetaKitResult<ResolvedItemUpdate>,
) -> UpdateStatus {
    match resolved_result {
        Ok(resolved) => {
            let resolved_status = resolved.status;
            if let Some(resolution) = resolved.resolution {
                if resolved_status == UpdateStatus::Failed {
                    let failure = crate::catalog::UpdateFailure::unresolved_distribution(
                        item_id.clone(),
                        item,
                        &resolution,
                    );
                    result
                        .errors_by_item_id
                        .insert(item_id.clone(), failure.message.clone());
                    result.failures_by_item_id.insert(item_id.clone(), failure);
                }
                result
                    .resolutions_by_item_id
                    .insert(item_id.clone(), resolution);
            }
            if let Some(error) = resolved.error {
                let failure = crate::catalog::UpdateFailure::from_message(
                    item_id.clone(),
                    item,
                    resolved.checked_at,
                    "update_check_failed",
                    error,
                    None,
                );
                result
                    .errors_by_item_id
                    .insert(item_id.clone(), failure.message.clone());
                result.failures_by_item_id.insert(item_id.clone(), failure);
            }
            result.statuses_by_item_id.insert(item_id, resolved_status);
            resolved_status
        }
        Err(error) => {
            let message = error.to_string();
            let Some(meta_url) = item.meta_url.clone() else {
                result
                    .statuses_by_item_id
                    .insert(item_id, UpdateStatus::NotCheckable);
                return UpdateStatus::NotCheckable;
            };
            let failure = crate::catalog::UpdateFailure::from_error(
                item_id.clone(),
                item,
                checked_at,
                &error,
            );
            result.resolutions_by_item_id.insert(
                item_id.clone(),
                unresolved_distribution(meta_url, checked_at, failure.message.clone()),
            );
            result.errors_by_item_id.insert(item_id.clone(), message);
            result.failures_by_item_id.insert(item_id.clone(), failure);
            result
                .statuses_by_item_id
                .insert(item_id, UpdateStatus::Failed);
            UpdateStatus::Failed
        }
    }
}

fn mark_unchecked_update_items_cancelled(
    result: &mut UpdateCheckResult,
    items: &[ScriptMetaItemRef],
    checked_at: crate::TimestampMillis,
) {
    for item in items {
        let item_id = item.item_id();
        if result.statuses_by_item_id.contains_key(&item_id) {
            continue;
        }
        let failure = UpdateFailure::from_message(
            item_id.clone(),
            item,
            checked_at,
            "operation_cancelled",
            "update check was cancelled before this item was processed",
            item.meta_url.clone(),
        );
        result
            .errors_by_item_id
            .insert(item_id.clone(), failure.message.clone());
        result.failures_by_item_id.insert(item_id.clone(), failure);
        result
            .statuses_by_item_id
            .insert(item_id, UpdateStatus::Cancelled);
    }
}
