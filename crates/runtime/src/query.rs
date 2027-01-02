//! Cached read queries (`installed`, `upgrades`) with single-flight refresh and a
//! trailing-edge debounced refresh after successful mutations.
//!
//! # Caching model
//!
//! `installed` and `upgrades` are cached per provider (`RwLock<HashMap<ProviderId, Cached<T>>>`).
//! Each cache entry records when it was fetched; an entry is fresh while its age is below
//! [`QueryConfig::stale_after`] (default 10 minutes).
//!
//! [`QueryService::installed`] / [`QueryService::upgrades`] aggregate across all
//! registered providers. With `force = false` a fresh cache entry is returned as is;
//! otherwise the provider is refreshed. Concurrent refreshes of the same provider and
//! dataset are single-flight: they share one `tokio::sync::Mutex` gate and everyone who
//! asked before the winning refresh finished receives its result instead of calling the
//! provider again.
//!
//! Explicit `installed()` / `upgrades()` calls never emit [`DataScope`] events (the caller
//! already receives the data; emitting would let a UI that refetches on `DataChanged`
//! loop forever). [`DataScope::Installed`] / [`DataScope::Upgrades`] events are emitted
//! only by the post-mutation refresh task, which is debounced: after each successful job
//! the queue calls [`QueryService::schedule_refresh`], and the task refreshes both lists
//! once the mutations have been quiet for [`QueryConfig::debounce`] (default 500 ms).
//! Refresh failures are logged with `tracing` and never crash the worker; `DataChanged`
//! is emitted only for successful refreshes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use wingui_core::{InstalledPackage, ProviderId, UpgradeCandidate};

use crate::error::AppError;
use crate::events::{AppEvent, DataScope, EventBus};
use crate::registry::ProviderRegistry;

/// Default cache lifetime for `installed` / `upgrades`.
pub const DEFAULT_STALE_AFTER: Duration = Duration::from_secs(10 * 60);
/// Default quiet period before the post-mutation refresh runs.
pub const DEFAULT_REFRESH_DEBOUNCE: Duration = Duration::from_millis(500);

/// Tunables of [`QueryService`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryConfig {
    /// How long a cached `installed`/`upgrades` list stays fresh.
    pub stale_after: Duration,
    /// Quiet period after the last successful mutation before the refresh fires.
    pub debounce: Duration,
}

impl Default for QueryConfig {
    fn default() -> Self {
        Self {
            stale_after: DEFAULT_STALE_AFTER,
            debounce: DEFAULT_REFRESH_DEBOUNCE,
        }
    }
}

#[derive(Debug, Clone)]
struct Cached<T> {
    value: T,
    fetched_at: Instant,
}

/// Cache of `installed`/`upgrades` with single-flight refresh and a debounced
/// post-mutation refresh task.
pub struct QueryService {
    registry: Arc<ProviderRegistry>,
    bus: Arc<EventBus>,
    stale_after: Duration,
    debounce: Duration,
    installed: RwLock<HashMap<ProviderId, Cached<Vec<InstalledPackage>>>>,
    upgrades: RwLock<HashMap<ProviderId, Cached<Vec<UpgradeCandidate>>>>,
    installed_gates: Mutex<HashMap<ProviderId, Arc<tokio::sync::Mutex<()>>>>,
    upgrades_gates: Mutex<HashMap<ProviderId, Arc<tokio::sync::Mutex<()>>>>,
    refresh_notify: Notify,
}

impl QueryService {
    /// Creates a query service for `registry`; data-change events are published on `bus`.
    pub fn new(registry: Arc<ProviderRegistry>, bus: Arc<EventBus>, config: QueryConfig) -> Self {
        Self {
            registry,
            bus,
            stale_after: config.stale_after,
            debounce: config.debounce,
            installed: RwLock::new(HashMap::new()),
            upgrades: RwLock::new(HashMap::new()),
            installed_gates: Mutex::new(HashMap::new()),
            upgrades_gates: Mutex::new(HashMap::new()),
            refresh_notify: Notify::new(),
        }
    }

    /// Configured cache lifetime.
    pub fn stale_after(&self) -> Duration {
        self.stale_after
    }

    /// Configured debounce period of the post-mutation refresh.
    pub fn debounce(&self) -> Duration {
        self.debounce
    }

    /// Installed packages of every registered provider (aggregated in registration
    /// order). See the module docs for cache and single-flight semantics.
    pub async fn installed(&self, force: bool) -> Result<Vec<InstalledPackage>, AppError> {
        let mut all = Vec::new();
        for provider_id in self.registry.provider_ids() {
            all.extend(self.installed_for(&provider_id, force).await?);
        }
        Ok(all)
    }

    /// Available upgrades of every registered provider (aggregated in registration
    /// order).
    pub async fn upgrades(&self, force: bool) -> Result<Vec<UpgradeCandidate>, AppError> {
        let mut all = Vec::new();
        for provider_id in self.registry.provider_ids() {
            all.extend(self.upgrades_for(&provider_id, force).await?);
        }
        Ok(all)
    }

    /// Installed packages of one provider, using its cache unless `force` or stale.
    pub async fn installed_for(
        &self,
        provider_id: &ProviderId,
        force: bool,
    ) -> Result<Vec<InstalledPackage>, AppError> {
        let requested_at = Instant::now();
        if !force {
            if let Some(value) = self.cached_installed(provider_id, requested_at) {
                return Ok(value);
            }
        }
        let gate = self.gate(&self.installed_gates, provider_id);
        let _guard = gate.lock().await;

        if let Some(cached) = self
            .installed
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(provider_id)
        {
            if self.reusable(&cached.fetched_at, requested_at, force) {
                return Ok(cached.value.clone());
            }
        }

        let provider = self.registry.get(provider_id)?;
        let value = provider.installed().await?;
        let fetched_at = Instant::now();
        self.installed
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                provider_id.clone(),
                Cached {
                    value: value.clone(),
                    fetched_at,
                },
            );
        Ok(value)
    }

    /// Progressive installed preview for one provider (or all providers when `None`):
    /// returns at most `limit` raw entries per provider without using/updating caches.
    /// Callers ramp `limit` up and finish with the cached full [`Self::installed`] list.
    pub async fn installed_limited(
        &self,
        provider_id: Option<&ProviderId>,
        limit: u32,
    ) -> Result<Vec<InstalledPackage>, AppError> {
        let providers = match provider_id {
            Some(provider_id) => vec![self.registry.get(provider_id)?],
            None => self.registry.providers(),
        };
        let mut all = Vec::new();
        for provider in providers {
            all.extend(provider.installed_limited(limit).await?);
        }
        Ok(all)
    }

    /// Upgrades of one provider, using its cache unless `force` or stale.
    pub async fn upgrades_for(
        &self,
        provider_id: &ProviderId,
        force: bool,
    ) -> Result<Vec<UpgradeCandidate>, AppError> {
        let requested_at = Instant::now();
        if !force {
            if let Some(value) = self.cached_upgrades(provider_id, requested_at) {
                return Ok(value);
            }
        }
        let gate = self.gate(&self.upgrades_gates, provider_id);
        let _guard = gate.lock().await;

        if let Some(cached) = self
            .upgrades
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(provider_id)
        {
            if self.reusable(&cached.fetched_at, requested_at, force) {
                return Ok(cached.value.clone());
            }
        }

        let provider = self.registry.get(provider_id)?;
        let value = provider.upgrades().await?;
        let fetched_at = Instant::now();
        self.upgrades
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                provider_id.clone(),
                Cached {
                    value: value.clone(),
                    fetched_at,
                },
            );
        Ok(value)
    }

    /// Drops all cached `installed` lists.
    pub fn invalidate_installed(&self) {
        self.installed
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Drops all cached `upgrades` lists.
    pub fn invalidate_upgrades(&self) {
        self.upgrades
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Drops both caches.
    pub fn invalidate_all(&self) {
        self.invalidate_installed();
        self.invalidate_upgrades();
    }

    /// Drops cached `installed` and `upgrades` of one provider.
    pub fn invalidate_provider(&self, provider_id: &ProviderId) {
        self.installed
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(provider_id);
        self.upgrades
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(provider_id);
    }

    /// Signals that data changed: the debounced refresh task will refresh
    /// `installed` and `upgrades` for all providers after the quiet period.
    ///
    /// The call itself does not emit anything; the task emits
    /// [`DataScope::Installed`] / [`DataScope::Upgrades`] on successful refreshes.
    pub fn schedule_refresh(&self) {
        self.refresh_notify.notify_one();
    }

    /// Runs the debounced refresh loop until `cancel` is cancelled.
    ///
    /// Spawned by `AppService::start`; can also be driven manually in tests.
    pub async fn run_refresh_task(self: Arc<Self>, cancel: CancellationToken) {
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = self.refresh_notify.notified() => {}
            }
            // Trailing-edge debounce: every new notification restarts the quiet timer.
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return,
                    () = self.refresh_notify.notified() => continue,
                    () = tokio::time::sleep(self.debounce) => break,
                }
            }
            self.refresh_and_notify().await;
        }
    }

    /// Force-refreshes `installed` and `upgrades` of every registered provider in
    /// parallel per provider, emitting [`DataScope::Installed`] / [`DataScope::Upgrades`]
    /// for each successful refresh. Failures are logged and do not emit anything.
    pub async fn refresh_and_notify(&self) {
        for provider_id in self.registry.provider_ids() {
            let (installed, upgrades) = tokio::join!(
                self.installed_for(&provider_id, true),
                self.upgrades_for(&provider_id, true)
            );
            match installed {
                Ok(_) => {
                    self.bus.emit(AppEvent::DataChanged {
                        scope: DataScope::Installed,
                    });
                }
                Err(error) => {
                    tracing::warn!(
                        provider = %provider_id,
                        error = %error,
                        "failed to refresh installed packages"
                    );
                }
            }
            match upgrades {
                Ok(_) => {
                    self.bus.emit(AppEvent::DataChanged {
                        scope: DataScope::Upgrades,
                    });
                }
                Err(error) => {
                    tracing::warn!(
                        provider = %provider_id,
                        error = %error,
                        "failed to refresh upgrades"
                    );
                }
            }
        }
    }

    fn reusable(&self, fetched_at: &Instant, requested_at: Instant, force: bool) -> bool {
        // Either the entry was fetched after this caller started waiting (someone else
        // already performed the refresh we wanted, so concurrent forced refreshes share
        // one provider call), or — for non-forced reads only — it is still fresh.
        *fetched_at >= requested_at
            || (!force && requested_at.saturating_duration_since(*fetched_at) < self.stale_after)
    }

    fn cached_installed(
        &self,
        provider_id: &ProviderId,
        now: Instant,
    ) -> Option<Vec<InstalledPackage>> {
        let guard = self
            .installed
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cached = guard.get(provider_id)?;
        if now.saturating_duration_since(cached.fetched_at) < self.stale_after {
            Some(cached.value.clone())
        } else {
            None
        }
    }

    fn cached_upgrades(
        &self,
        provider_id: &ProviderId,
        now: Instant,
    ) -> Option<Vec<UpgradeCandidate>> {
        let guard = self
            .upgrades
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cached = guard.get(provider_id)?;
        if now.saturating_duration_since(cached.fetched_at) < self.stale_after {
            Some(cached.value.clone())
        } else {
            None
        }
    }

    fn gate(
        &self,
        gates: &Mutex<HashMap<ProviderId, Arc<tokio::sync::Mutex<()>>>>,
        provider_id: &ProviderId,
    ) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = gates
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            guard
                .entry(provider_id.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }
}
