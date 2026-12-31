//! Provider registry: registered [`PackageProvider`]s and their cached health status.

use std::sync::{Arc, RwLock};

use wingui_core::{PackageProvider, ProviderId, ProviderStatus};

use crate::error::AppError;
use crate::events::{AppEvent, EventBus, ProviderSnapshot};

struct RegistryEntry {
    provider: Arc<dyn PackageProvider>,
    status: ProviderStatus,
}

/// Holds the providers known to the runtime together with their last known status.
///
/// Registration order is preserved (it is the order used in snapshots). Status changes
/// are cached and published as [`AppEvent::ProviderStatusChanged`] through the shared
/// [`EventBus`] whenever the value actually changes.
pub struct ProviderRegistry {
    bus: Arc<EventBus>,
    entries: RwLock<Vec<RegistryEntry>>,
}

impl ProviderRegistry {
    /// Creates an empty registry that publishes status changes on `bus`.
    pub fn new(bus: Arc<EventBus>) -> Self {
        Self {
            bus,
            entries: RwLock::new(Vec::new()),
        }
    }

    fn read_entries(&self) -> std::sync::RwLockReadGuard<'_, Vec<RegistryEntry>> {
        self.entries
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write_entries(&self) -> std::sync::RwLockWriteGuard<'_, Vec<RegistryEntry>> {
        self.entries
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Registers a provider with initial status [`ProviderStatus::Checking`].
    ///
    /// Returns [`AppError::Conflict`] if a provider with the same id is already
    /// registered.
    pub fn register(&self, provider: Arc<dyn PackageProvider>) -> Result<(), AppError> {
        let id = provider.id().clone();
        let mut entries = self.write_entries();
        if entries.iter().any(|entry| entry.provider.id() == &id) {
            return Err(AppError::Conflict(format!(
                "provider `{id}` is already registered"
            )));
        }
        entries.push(RegistryEntry {
            provider,
            status: ProviderStatus::Checking,
        });
        Ok(())
    }

    /// Returns the provider with the given id, or [`AppError::ProviderNotFound`].
    pub fn get(&self, provider_id: &ProviderId) -> Result<Arc<dyn PackageProvider>, AppError> {
        self.read_entries()
            .iter()
            .find(|entry| entry.provider.id() == provider_id)
            .map(|entry| Arc::clone(&entry.provider))
            .ok_or_else(|| AppError::ProviderNotFound(provider_id.clone()))
    }

    /// `true` when a provider with the given id is registered.
    pub fn contains(&self, provider_id: &ProviderId) -> bool {
        self.read_entries()
            .iter()
            .any(|entry| entry.provider.id() == provider_id)
    }

    /// Registered provider ids in registration order.
    pub fn provider_ids(&self) -> Vec<ProviderId> {
        self.read_entries()
            .iter()
            .map(|entry| entry.provider.id().clone())
            .collect()
    }

    /// Registered providers in registration order.
    pub fn providers(&self) -> Vec<Arc<dyn PackageProvider>> {
        self.read_entries()
            .iter()
            .map(|entry| Arc::clone(&entry.provider))
            .collect()
    }

    /// Number of registered providers.
    pub fn len(&self) -> usize {
        self.read_entries().len()
    }

    /// `true` when no provider is registered.
    pub fn is_empty(&self) -> bool {
        self.read_entries().is_empty()
    }

    /// Snapshots (id, cached status, capabilities) of all providers in registration order.
    pub fn snapshots(&self) -> Vec<ProviderSnapshot> {
        self.read_entries()
            .iter()
            .map(|entry| ProviderSnapshot {
                id: entry.provider.id().clone(),
                status: entry.status.clone(),
                capabilities: entry.provider.capabilities(),
            })
            .collect()
    }

    /// Cached status of one provider (`None` if it is not registered).
    pub fn cached_status(&self, provider_id: &ProviderId) -> Option<ProviderStatus> {
        self.read_entries()
            .iter()
            .find(|entry| entry.provider.id() == provider_id)
            .map(|entry| entry.status.clone())
    }

    /// Stores a status for a registered provider and publishes
    /// [`AppEvent::ProviderStatusChanged`] when the value changed.
    ///
    /// Returns `true` when the status changed, `false` when it was identical.
    pub fn set_status(
        &self,
        provider_id: &ProviderId,
        status: ProviderStatus,
    ) -> Result<bool, AppError> {
        let changed = {
            let mut entries = self.write_entries();
            let entry = entries
                .iter_mut()
                .find(|entry| entry.provider.id() == provider_id)
                .ok_or_else(|| AppError::ProviderNotFound(provider_id.clone()))?;
            if entry.status == status {
                false
            } else {
                entry.status = status.clone();
                true
            }
        };
        if changed {
            let (state, version, reason) = match &status {
                ProviderStatus::Checking => ("checking", None, None),
                ProviderStatus::Ready(info) => ("ready", info.version.as_deref(), None),
                ProviderStatus::Degraded { reason, .. } => {
                    ("degraded", None, Some(reason.as_str()))
                }
                ProviderStatus::Unavailable { reason, .. } => {
                    ("unavailable", None, Some(reason.as_str()))
                }
            };
            if matches!(
                &status,
                ProviderStatus::Degraded { .. } | ProviderStatus::Unavailable { .. }
            ) {
                tracing::warn!(
                    provider = %provider_id,
                    status = state,
                    version = version.unwrap_or(""),
                    reason = reason.unwrap_or(""),
                    "provider status changed"
                );
            } else {
                tracing::info!(
                    provider = %provider_id,
                    status = state,
                    version = version.unwrap_or(""),
                    reason = reason.unwrap_or(""),
                    "provider status changed"
                );
            }
            self.bus.emit(AppEvent::ProviderStatusChanged(status));
        }
        Ok(changed)
    }

    /// Runs `provider.status()`, caches the result and publishes
    /// [`AppEvent::ProviderStatusChanged`] if the status differs from the cached one.
    ///
    /// `status()` never fails by contract, so the only error is an unknown provider id.
    pub async fn refresh_status(
        &self,
        provider_id: &ProviderId,
    ) -> Result<ProviderStatus, AppError> {
        let provider = self.get(provider_id)?;
        let status = provider.status().await;
        self.set_status(provider_id, status.clone())?;
        Ok(status)
    }

    /// Refreshes the status of every registered provider sequentially, returning the
    /// fresh statuses. Used by the background health check started by `AppService::start`.
    pub async fn refresh_all_statuses(&self) -> Vec<(ProviderId, ProviderStatus)> {
        let mut results = Vec::new();
        for provider_id in self.provider_ids() {
            match self.refresh_status(&provider_id).await {
                Ok(status) => results.push((provider_id, status)),
                Err(error) => {
                    tracing::warn!(
                        provider = %provider_id,
                        error = %error,
                        "failed to refresh provider status"
                    );
                }
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_provider_errors() {
        let bus = Arc::new(EventBus::default());
        let registry = ProviderRegistry::new(bus);
        let id = ProviderId::new("missing").unwrap();
        assert!(registry.is_empty());
        assert!(matches!(
            registry.get(&id),
            Err(AppError::ProviderNotFound(_))
        ));
        assert!(matches!(
            registry.set_status(&id, ProviderStatus::Checking),
            Err(AppError::ProviderNotFound(_))
        ));
        assert!(registry.cached_status(&id).is_none());
        assert!(registry.snapshots().is_empty());
    }
}
