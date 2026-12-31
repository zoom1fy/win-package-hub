//! In-memory [`PackageProvider`] fake with scripted behaviours, call recording and
//! concurrency tracking.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use wingui_core::{
    Capabilities, InstallRequest, InstallScope, InstallScopeInfo, InstalledPackage, JobId,
    LogStream, OpCtx, OpOutcome, PackageDetails, PackageProvider, PackageRef, PackageSummary,
    Phase, ProgressEvent, ProviderError, ProviderId, ProviderInfo, ProviderStatus, SearchQuery,
    SearchResult, SourceInfo, UninstallRequest, UpgradeCandidate, UpgradeRequest, Version,
};

/// One step of a scripted fake mutation.
///
/// A script is a queue of steps executed in order when the next mutation (`install`,
/// `uninstall` or `upgrade`) arrives. If the script ends without returning an error, the
/// mutation is applied normally (installed state updated, outcome returned) and one
/// summary line is written to the job log.
#[derive(Debug, Clone)]
pub enum FakeStep {
    /// Sleeps for the given duration, returning [`ProviderError::Cancelled`] immediately
    /// if the operation is cancelled while waiting.
    Sleep(Duration),
    /// Sleeps without observing cancellation (simulates a provider that finishes its work
    /// before noticing the cancel request).
    SleepUncancellable(Duration),
    /// Emits a raw progress event (unless already cancelled).
    Progress(ProgressEvent),
    /// Writes one log line.
    Log(LogStream, String),
    /// Returns [`ProviderError::Cancelled`] if cancellation was requested.
    CancelCheck,
    /// Waits until cancellation is requested, then returns [`ProviderError::Cancelled`].
    HangUntilCancelled,
    /// Fails immediately with the given error (does not apply the mutation).
    Fail(ProviderError),
}

/// Recorded provider call (in invocation order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCall {
    /// `status()` was called.
    Status,
    /// `search()` was called.
    Search {
        /// Search text that was queried.
        text: String,
    },
    /// `details()` was called.
    Details {
        /// Package that was requested.
        package: PackageRef,
    },
    /// `installed()` was called.
    Installed,
    /// `upgrades()` was called.
    Upgrades,
    /// `install()` was called.
    Install {
        /// Job that owns the operation.
        job_id: JobId,
        /// Package that was requested.
        package: PackageRef,
        /// Explicit version from the request, if any.
        version: Option<Version>,
    },
    /// `uninstall()` was called.
    Uninstall {
        /// Job that owns the operation.
        job_id: JobId,
        /// Package that was requested.
        package: PackageRef,
    },
    /// `upgrade()` was called.
    Upgrade {
        /// Job that owns the operation.
        job_id: JobId,
        /// Package that was requested.
        package: PackageRef,
        /// Explicit version from the request, if any.
        version: Option<Version>,
    },
}

impl FakeCall {
    /// `true` for `Install`, `Uninstall` and `Upgrade` calls.
    pub fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::Install { .. } | Self::Uninstall { .. } | Self::Upgrade { .. }
        )
    }

    /// Package id of a mutation call, if this is one.
    pub fn package_id(&self) -> Option<&str> {
        match self {
            Self::Install { package, .. }
            | Self::Uninstall { package, .. }
            | Self::Upgrade { package, .. } => Some(package.id.as_str()),
            _ => None,
        }
    }
}

/// Catalog entry of the fake provider.
#[derive(Debug, Clone)]
pub struct FakePackage {
    /// Package id (for example `Git.Git`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Publisher, when known.
    pub publisher: Option<String>,
    /// One-line summary.
    pub summary: Option<String>,
    /// Full description.
    pub description: Option<String>,
    /// Homepage URL.
    pub homepage: Option<String>,
    /// License name.
    pub license: Option<String>,
    /// Icon URL.
    pub icon_url: Option<String>,
    /// Latest version (what `install`/`upgrade` install by default).
    pub latest_version: Version,
    /// All versions available in the fake catalog (should include `latest_version`).
    pub versions: Vec<Version>,
    /// Installer kinds (informational).
    pub installer_types: Vec<String>,
    /// Manifest tags (searchable).
    pub tags: Vec<String>,
    /// Optional source name; `None` means the provider's default source.
    pub source: Option<String>,
}

impl FakePackage {
    /// Creates a minimal package with one version.
    pub fn new(id: impl Into<String>, name: impl Into<String>, version: impl Into<String>) -> Self {
        let version = Version::new(version.into());
        Self {
            id: id.into(),
            name: name.into(),
            publisher: None,
            summary: None,
            description: None,
            homepage: None,
            license: None,
            icon_url: None,
            latest_version: version.clone(),
            versions: vec![version],
            installer_types: Vec::new(),
            tags: Vec::new(),
            source: None,
        }
    }

    /// Sets the publisher.
    pub fn with_publisher(mut self, publisher: impl Into<String>) -> Self {
        self.publisher = Some(publisher.into());
        self
    }

    /// Sets the one-line summary.
    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    /// Sets the full description.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Sets the homepage URL.
    pub fn with_homepage(mut self, homepage: impl Into<String>) -> Self {
        self.homepage = Some(homepage.into());
        self
    }

    /// Sets the license name.
    pub fn with_license(mut self, license: impl Into<String>) -> Self {
        self.license = Some(license.into());
        self
    }

    /// Sets the icon URL.
    pub fn with_icon_url(mut self, icon_url: impl Into<String>) -> Self {
        self.icon_url = Some(icon_url.into());
        self
    }

    /// Sets the installer kinds.
    pub fn with_installer_types<I, S>(mut self, types: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.installer_types = types.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the tags.
    pub fn with_tags<I, S>(mut self, tags: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tags = tags.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the source name.
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Sets the version list and the latest version (the last element of `versions`).
    ///
    /// # Panics
    ///
    /// Panics if `versions` is empty (use [`FakePackage::new`] for single-version packages).
    pub fn with_versions<I, S>(mut self, versions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let versions: Vec<Version> = versions
            .into_iter()
            .map(|v| Version::new(v.into()))
            .collect();
        assert!(
            !versions.is_empty(),
            "FakePackage::with_versions requires at least one version"
        );
        self.latest_version = versions
            .last()
            .cloned()
            .unwrap_or_else(|| self.latest_version.clone());
        self.versions = versions;
        self
    }
}

#[derive(Debug, Clone)]
struct InstalledInfo {
    version: Version,
    scope: InstallScopeInfo,
}

#[derive(Debug, Clone)]
enum Mutation {
    Install(InstallRequest),
    Uninstall(UninstallRequest),
    Upgrade(UpgradeRequest),
}

impl Mutation {
    fn action(&self) -> &'static str {
        match self {
            Self::Install(_) => "install",
            Self::Uninstall(_) => "uninstall",
            Self::Upgrade(_) => "upgrade",
        }
    }

    fn package(&self) -> &PackageRef {
        match self {
            Self::Install(request) => &request.package,
            Self::Uninstall(request) => &request.package,
            Self::Upgrade(request) => &request.package,
        }
    }

    fn call(&self, job_id: JobId) -> FakeCall {
        match self {
            Self::Install(request) => FakeCall::Install {
                job_id,
                package: request.package.clone(),
                version: request.version.clone(),
            },
            Self::Uninstall(request) => FakeCall::Uninstall {
                job_id,
                package: request.package.clone(),
            },
            Self::Upgrade(request) => FakeCall::Upgrade {
                job_id,
                package: request.package.clone(),
                version: request.version.clone(),
            },
        }
    }
}

struct FakeState {
    packages: Vec<FakePackage>,
    installed: HashMap<String, InstalledInfo>,
    calls: Vec<FakeCall>,
    upgrade_requests: Vec<UpgradeRequest>,
    scripts: VecDeque<Vec<FakeStep>>,
    delay: Duration,
    step_delay: Duration,
    read_delay: Duration,
    status: ProviderStatus,
    capabilities: Capabilities,
    installed_failure: Option<ProviderError>,
    upgrades_failure: Option<ProviderError>,
}

/// In-memory fake [`PackageProvider`] for tests, demos and the fake desktop mode.
///
/// * **Catalog** — a list of [`FakePackage`]s (see [`FakeProvider::demo`]); `search`,
///   `details`, `installed`, `upgrades` and `sources` are computed from it.
/// * **Mutations** — `install`/`uninstall`/`upgrade` validate the request, run the next
///   queued script (or the default behaviour: optional delay, a fixed set of progress
///   events, log lines, then the state change), honour cancellation and update the
///   installed state. Default results: install installs the requested/latest version,
///   uninstall removes the package, upgrade moves the installed version to the
///   requested/latest version.
/// * **Scripts** — [`FakeProvider::push_script`] queues a list of [`FakeStep`]s for the
///   next mutation; [`FakeProvider::fail_next`], [`FakeProvider::hang_next`],
///   [`FakeProvider::delay_next`] and [`FakeProvider::push_progress_script`] are
///   convenience wrappers. Scripts are consumed in FIFO order regardless of action.
/// * **Observation** — [`FakeProvider::calls`] records every call in invocation order and
///   [`FakeProvider::upgrade_requests`] keeps the full `UpgradeRequest`s (scope, mode,
///   agreement and dependency flags); [`FakeProvider::max_concurrent_mutations`] tracks how
///   many mutations ran at the same time (useful to assert per-provider serialization).
pub struct FakeProvider {
    id: ProviderId,
    state: Mutex<FakeState>,
    active_mutations: AtomicUsize,
    max_concurrent_mutations: AtomicUsize,
}

impl std::fmt::Debug for FakeProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeProvider")
            .field("id", &self.id)
            .finish()
    }
}

impl FakeProvider {
    /// Creates an empty fake provider with the given id, status `Ready` and default
    /// capabilities (`search`, `details`, `install`, `uninstall`, `upgrade`,
    /// `rich_progress`).
    pub fn new(id: ProviderId) -> Self {
        let status = ProviderStatus::Ready(ProviderInfo {
            id: id.clone(),
            name: "Fake Provider".to_owned(),
            version: Some("1.0.0-fake".to_owned()),
            cli_available: None,
        });
        Self {
            id,
            state: Mutex::new(FakeState {
                packages: Vec::new(),
                installed: HashMap::new(),
                calls: Vec::new(),
                upgrade_requests: Vec::new(),
                scripts: VecDeque::new(),
                delay: Duration::ZERO,
                step_delay: Duration::ZERO,
                read_delay: Duration::ZERO,
                status,
                capabilities: Capabilities {
                    search: true,
                    details: true,
                    install: true,
                    uninstall: true,
                    upgrade: true,
                    pinning: false,
                    export_import: false,
                    source_management: false,
                    rich_progress: true,
                },
                installed_failure: None,
                upgrades_failure: None,
            }),
            active_mutations: AtomicUsize::new(0),
            max_concurrent_mutations: AtomicUsize::new(0),
        }
    }

    /// Creates the provider `fake` pre-populated with a demo catalog:
    ///
    /// * `Git.Git` — installed `2.46.0`, latest `2.47.1` (upgrade available);
    /// * `Mozilla.Firefox` — installed `133.0` (machine scope), latest `134.0` (upgrade);
    /// * `Microsoft.VisualStudioCode` — installed `1.96.0` = latest (no upgrade);
    /// * `7zip.7zip` — not installed, latest `24.09`;
    /// * `Notepad++.Notepad++` — not installed, latest `8.7.5`.
    ///
    /// The demo provider has no artificial delay; use [`FakeProvider::with_delay`] or
    /// scripts to animate jobs.
    pub fn demo() -> Self {
        let id = ProviderId::new("fake").unwrap_or_else(|_| unreachable!("`fake` is a valid id"));
        let provider = Self::new(id);
        {
            let mut state = provider.lock();
            state.packages = demo_catalog();
            state.installed.insert(
                "Git.Git".to_owned(),
                InstalledInfo {
                    version: Version::new("2.46.0"),
                    scope: InstallScopeInfo::User,
                },
            );
            state.installed.insert(
                "Mozilla.Firefox".to_owned(),
                InstalledInfo {
                    version: Version::new("133.0"),
                    scope: InstallScopeInfo::Machine,
                },
            );
            state.installed.insert(
                "Microsoft.VisualStudioCode".to_owned(),
                InstalledInfo {
                    version: Version::new("1.96.0"),
                    scope: InstallScopeInfo::User,
                },
            );
        }
        provider
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // ----- catalog / state management -------------------------------------------------

    /// Provider id.
    pub fn provider_id(&self) -> &ProviderId {
        &self.id
    }

    /// Adds a package to the catalog (replaces an existing entry with the same id,
    /// compared case-insensitively).
    pub fn add_package(&self, package: FakePackage) {
        let mut state = self.lock();
        state
            .packages
            .retain(|existing| !existing.id.eq_ignore_ascii_case(&package.id));
        state.packages.push(package);
    }

    /// Builder-style [`FakeProvider::add_package`].
    pub fn with_package(self, package: FakePackage) -> Self {
        self.add_package(package);
        self
    }

    /// Marks a package as installed at `version` (adds an installed entry even if the
    /// package is not in the catalog yet, keyed by the given id).
    pub fn mark_installed(&self, package_id: &str, version: impl Into<String>) {
        let mut state = self.lock();
        let canonical = state
            .packages
            .iter()
            .find(|package| package.id.eq_ignore_ascii_case(package_id))
            .map(|package| package.id.clone())
            .unwrap_or_else(|| package_id.to_owned());
        let scope = state
            .installed
            .get(&canonical)
            .map(|info| info.scope)
            .unwrap_or(InstallScopeInfo::Unknown);
        state.installed.insert(
            canonical,
            InstalledInfo {
                version: Version::new(version.into()),
                scope,
            },
        );
    }

    /// Builder-style [`FakeProvider::mark_installed`].
    pub fn with_installed(self, package_id: &str, version: impl Into<String>) -> Self {
        self.mark_installed(package_id, version);
        self
    }

    /// Removes the installed entry of a package (if any).
    pub fn mark_not_installed(&self, package_id: &str) {
        let mut state = self.lock();
        let key = state
            .packages
            .iter()
            .find(|package| package.id.eq_ignore_ascii_case(package_id))
            .map(|package| package.id.clone())
            .unwrap_or_else(|| package_id.to_owned());
        state.installed.remove(&key);
    }

    /// Installed version of a package, if installed.
    pub fn installed_version(&self, package_id: &str) -> Option<Version> {
        let state = self.lock();
        state
            .installed
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(package_id))
            .map(|(_, info)| info.version.clone())
    }

    /// Replaces the provider status returned by [`PackageProvider::status`].
    pub fn set_status(&self, status: ProviderStatus) {
        self.lock().status = status;
    }

    /// Replaces the capabilities advertised by [`PackageProvider::capabilities`].
    pub fn set_capabilities(&self, capabilities: Capabilities) {
        self.lock().capabilities = capabilities;
    }

    /// Makes `installed()` fail with `error` (or restores success with `None`).
    pub fn set_installed_failure(&self, error: Option<ProviderError>) {
        self.lock().installed_failure = error;
    }

    /// Makes `upgrades()` fail with `error` (or restores success with `None`).
    pub fn set_upgrades_failure(&self, error: Option<ProviderError>) {
        self.lock().upgrades_failure = error;
    }

    // ----- behaviour scripts ----------------------------------------------------------

    /// Sets the delay applied at the start of the default (non-scripted) mutation
    /// behaviour.
    pub fn set_delay(&self, delay: Duration) {
        self.lock().delay = delay;
    }

    /// Builder-style [`FakeProvider::set_delay`].
    pub fn with_delay(self, delay: Duration) -> Self {
        self.set_delay(delay);
        self
    }

    /// Sets the pause between consecutive default progress events (default: zero).
    pub fn set_step_delay(&self, step_delay: Duration) {
        self.lock().step_delay = step_delay;
    }

    /// Sets an artificial delay applied to `installed()` and `upgrades()` reads (useful to
    /// test cache single-flight behaviour); default: zero.
    pub fn set_read_delay(&self, read_delay: Duration) {
        self.lock().read_delay = read_delay;
    }

    /// Queues a script for the next mutation (`install`, `uninstall` or `upgrade`).
    pub fn push_script(&self, steps: Vec<FakeStep>) {
        self.lock().scripts.push_back(steps);
    }

    /// Queues a failure for the next mutation.
    pub fn fail_next(&self, error: ProviderError) {
        self.push_script(vec![FakeStep::Fail(error)]);
    }

    /// Queues "hang until cancelled" for the next mutation.
    pub fn hang_next(&self) {
        self.push_script(vec![FakeStep::HangUntilCancelled]);
    }

    /// Queues a cancellable sleep (then normal success) for the next mutation.
    pub fn delay_next(&self, delay: Duration) {
        self.push_script(vec![FakeStep::Sleep(delay)]);
    }

    /// Queues a script that emits `steps` download progress events spaced by
    /// `step_delay` (plus phase events), then succeeds normally.
    pub fn push_progress_script(&self, steps: usize, step_delay: Duration) {
        let total = 1_000u64;
        let mut script = Vec::with_capacity(steps + 5);
        script.push(FakeStep::Progress(ProgressEvent::Phase(Phase::Preparing)));
        script.push(FakeStep::Progress(ProgressEvent::Phase(Phase::Downloading)));
        for index in 0..steps {
            let done = if steps == 0 {
                total
            } else {
                total * (index as u64 + 1) / steps as u64
            };
            script.push(FakeStep::Progress(ProgressEvent::download(
                done,
                Some(total),
            )));
            if !step_delay.is_zero() {
                script.push(FakeStep::Sleep(step_delay));
            }
        }
        script.push(FakeStep::Progress(ProgressEvent::Phase(Phase::Installing)));
        script.push(FakeStep::Progress(ProgressEvent::install(Some(1.0))));
        script.push(FakeStep::Progress(ProgressEvent::Phase(Phase::Finalizing)));
        self.push_script(script);
    }

    /// Scripts still waiting to be consumed by mutations.
    pub fn queued_scripts(&self) -> usize {
        self.lock().scripts.len()
    }

    // ----- observation ----------------------------------------------------------------

    /// All recorded calls in invocation order (including `status`/`search`/reads).
    pub fn calls(&self) -> Vec<FakeCall> {
        self.lock().calls.clone()
    }

    /// Only mutation calls (`install`, `uninstall`, `upgrade`) in invocation order.
    pub fn mutation_calls(&self) -> Vec<FakeCall> {
        self.lock()
            .calls
            .iter()
            .filter(|call| call.is_mutation())
            .cloned()
            .collect()
    }

    /// Full `UpgradeRequest`s received by `upgrade()` in invocation order (including
    /// scope, mode, agreement and dependency fields, which [`FakeCall::Upgrade`] does not
    /// carry).
    pub fn upgrade_requests(&self) -> Vec<UpgradeRequest> {
        self.lock().upgrade_requests.clone()
    }

    /// Clears the recorded call log (including the recorded upgrade requests).
    pub fn clear_calls(&self) {
        let mut state = self.lock();
        state.calls.clear();
        state.upgrade_requests.clear();
    }

    /// Number of mutations currently executing.
    pub fn active_mutations(&self) -> usize {
        self.active_mutations.load(Ordering::SeqCst)
    }

    /// Highest number of mutations that were executing at the same time since creation.
    pub fn max_concurrent_mutations(&self) -> usize {
        self.max_concurrent_mutations.load(Ordering::SeqCst)
    }

    // ----- mutation execution ---------------------------------------------------------

    fn package_ref(&self, package_id: &str) -> PackageRef {
        PackageRef::new(self.id.clone(), package_id)
    }

    async fn run_mutation(
        &self,
        ctx: OpCtx,
        mutation: Mutation,
    ) -> Result<OpOutcome, ProviderError> {
        let _active = ActiveMutationGuard::enter(self);
        let (script, delay, step_delay) = {
            let mut state = self.lock();
            state.calls.push(mutation.call(ctx.job_id));
            if let Mutation::Upgrade(request) = &mutation {
                state.upgrade_requests.push(request.clone());
            }
            (state.scripts.pop_front(), state.delay, state.step_delay)
        };
        let action = mutation.action();
        let package_label = mutation.package().to_string();

        match script {
            Some(steps) => {
                for step in steps {
                    match step {
                        FakeStep::Sleep(duration) => cancellable_sleep(&ctx, duration).await?,
                        FakeStep::SleepUncancellable(duration) => {
                            if !duration.is_zero() {
                                tokio::time::sleep(duration).await;
                            }
                        }
                        FakeStep::Progress(event) => {
                            if ctx.is_cancelled() {
                                return Err(ProviderError::Cancelled);
                            }
                            let _ = ctx.emit(event).await;
                        }
                        FakeStep::Log(stream, text) => ctx.log.line(stream, &text),
                        FakeStep::CancelCheck => {
                            if ctx.is_cancelled() {
                                return Err(ProviderError::Cancelled);
                            }
                        }
                        FakeStep::HangUntilCancelled => {
                            ctx.cancel.cancelled().await;
                            return Err(ProviderError::Cancelled);
                        }
                        FakeStep::Fail(error) => return Err(error),
                    }
                }
                // Cancellation is observed at the cancellation-aware steps above (Sleep,
                // Progress, CancelCheck, HangUntilCancelled). A script whose steps all
                // completed (for example only `SleepUncancellable`) applies its mutation
                // and succeeds even if a cancel request arrived in the meantime.
                let outcome = self.apply_mutation(&mutation)?;
                ctx.log.line(
                    LogStream::System,
                    &format!(
                        "fake: {action} {package_label} -> {}",
                        describe_outcome(&outcome)
                    ),
                );
                Ok(outcome)
            }
            None => {
                if !delay.is_zero() {
                    cancellable_sleep(&ctx, delay).await?;
                }
                if ctx.is_cancelled() {
                    return Err(ProviderError::Cancelled);
                }
                ctx.log.line(
                    LogStream::System,
                    &format!("fake: {action} {package_label}: resolving"),
                );
                for event in default_progress_events() {
                    if ctx.is_cancelled() {
                        return Err(ProviderError::Cancelled);
                    }
                    let is_download_done = matches!(
                        &event,
                        ProgressEvent::Download { fraction: Some(fraction), .. } if *fraction >= 1.0
                    );
                    let is_install_start =
                        matches!(&event, ProgressEvent::Phase(Phase::Installing));
                    let _ = ctx.emit(event).await;
                    if is_download_done {
                        ctx.log.line(
                            LogStream::Stdout,
                            &format!("fake: {action} {package_label}: download 100%"),
                        );
                    }
                    if is_install_start {
                        ctx.log.line(
                            LogStream::Stdout,
                            &format!("fake: {action} {package_label}: applying"),
                        );
                    }
                    if !step_delay.is_zero() {
                        cancellable_sleep(&ctx, step_delay).await?;
                    }
                }
                if ctx.is_cancelled() {
                    return Err(ProviderError::Cancelled);
                }
                let outcome = self.apply_mutation(&mutation)?;
                ctx.log.line(
                    LogStream::System,
                    &format!(
                        "fake: {action} {package_label} succeeded: {}",
                        describe_outcome(&outcome)
                    ),
                );
                Ok(outcome)
            }
        }
    }

    fn apply_mutation(&self, mutation: &Mutation) -> Result<OpOutcome, ProviderError> {
        let mut state = self.lock();
        match mutation {
            Mutation::Install(request) => {
                let (canonical_id, latest_version, version_available) = {
                    let package =
                        find_package(&state.packages, &request.package.id).ok_or_else(|| {
                            ProviderError::NotFound {
                                package: request.package.clone(),
                            }
                        })?;
                    let available = match &request.version {
                        None => true,
                        Some(version) => {
                            *version == package.latest_version || package.versions.contains(version)
                        }
                    };
                    (
                        package.id.clone(),
                        package.latest_version.clone(),
                        available,
                    )
                };
                let target = request
                    .version
                    .clone()
                    .unwrap_or_else(|| latest_version.clone());
                if !version_available {
                    return Err(ProviderError::NoApplicableInstaller {
                        package: request.package.clone(),
                        details: Some(format!(
                            "version {target} is not available in the fake catalog"
                        )),
                    });
                }
                if let Some(info) = state.installed.get(&canonical_id) {
                    if info.version == target {
                        return Ok(OpOutcome::already_satisfied().with_installed_version(target));
                    }
                }
                state.installed.insert(
                    canonical_id,
                    InstalledInfo {
                        version: target.clone(),
                        scope: scope_from_request(request.scope),
                    },
                );
                Ok(OpOutcome::installed(target))
            }
            Mutation::Uninstall(request) => {
                let canonical_id =
                    {
                        let package = find_package(&state.packages, &request.package.id)
                            .ok_or_else(|| ProviderError::NotFound {
                                package: request.package.clone(),
                            })?;
                        package.id.clone()
                    };
                match state.installed.remove(&canonical_id) {
                    Some(_) => Ok(OpOutcome::success()),
                    None => Ok(
                        OpOutcome::already_satisfied().with_message("package was not installed")
                    ),
                }
            }
            Mutation::Upgrade(request) => {
                let (canonical_id, latest_version, version_available) = {
                    let package =
                        find_package(&state.packages, &request.package.id).ok_or_else(|| {
                            ProviderError::NotFound {
                                package: request.package.clone(),
                            }
                        })?;
                    let available = match &request.version {
                        None => true,
                        Some(version) => {
                            *version == package.latest_version || package.versions.contains(version)
                        }
                    };
                    (
                        package.id.clone(),
                        package.latest_version.clone(),
                        available,
                    )
                };
                let target = request
                    .version
                    .clone()
                    .unwrap_or_else(|| latest_version.clone());
                if !version_available {
                    return Err(ProviderError::NoApplicableUpgrade {
                        package: request.package.clone(),
                        details: Some(format!(
                            "version {target} is not available in the fake catalog"
                        )),
                    });
                }
                let Some(info) = state.installed.get(&canonical_id).cloned() else {
                    return Err(ProviderError::NoApplicableUpgrade {
                        package: request.package.clone(),
                        details: Some("package is not installed".to_owned()),
                    });
                };
                if info.version == target {
                    return Ok(OpOutcome::already_satisfied().with_installed_version(target));
                }
                state.installed.insert(
                    canonical_id,
                    InstalledInfo {
                        version: target.clone(),
                        scope: info.scope,
                    },
                );
                Ok(OpOutcome::installed(target))
            }
        }
    }
}

struct ActiveMutationGuard<'a>(&'a FakeProvider);

impl<'a> ActiveMutationGuard<'a> {
    fn enter(provider: &'a FakeProvider) -> Self {
        let active = provider.active_mutations.fetch_add(1, Ordering::SeqCst) + 1;
        provider
            .max_concurrent_mutations
            .fetch_max(active, Ordering::SeqCst);
        Self(provider)
    }
}

impl Drop for ActiveMutationGuard<'_> {
    fn drop(&mut self) {
        self.0.active_mutations.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn cancellable_sleep(ctx: &OpCtx, duration: Duration) -> Result<(), ProviderError> {
    if ctx.is_cancelled() {
        return Err(ProviderError::Cancelled);
    }
    if duration.is_zero() {
        return Ok(());
    }
    tokio::select! {
        biased;
        () = ctx.cancel.cancelled() => Err(ProviderError::Cancelled),
        () = tokio::time::sleep(duration) => {
            if ctx.is_cancelled() {
                Err(ProviderError::Cancelled)
            } else {
                Ok(())
            }
        }
    }
}

fn find_package<'a>(packages: &'a [FakePackage], id: &str) -> Option<&'a FakePackage> {
    packages
        .iter()
        .find(|package| package.id.eq_ignore_ascii_case(id))
}

fn scope_from_request(scope: InstallScope) -> InstallScopeInfo {
    match scope {
        InstallScope::User => InstallScopeInfo::User,
        InstallScope::Machine => InstallScopeInfo::Machine,
        InstallScope::Any => InstallScopeInfo::Unknown,
    }
}

fn describe_outcome(outcome: &OpOutcome) -> String {
    let mut parts = Vec::new();
    if let Some(version) = &outcome.installed_version {
        parts.push(format!("installed_version={version}"));
    }
    if outcome.already_satisfied {
        parts.push("already_satisfied".to_owned());
    }
    if outcome.reboot_required {
        parts.push("reboot_required".to_owned());
    }
    if let Some(message) = &outcome.message {
        parts.push(message.clone());
    }
    if parts.is_empty() {
        "done".to_owned()
    } else {
        parts.join(", ")
    }
}

fn default_progress_events() -> Vec<ProgressEvent> {
    vec![
        ProgressEvent::Phase(Phase::Preparing),
        ProgressEvent::Phase(Phase::Downloading),
        ProgressEvent::download(0, Some(1_000)),
        ProgressEvent::download(500, Some(1_000)),
        ProgressEvent::download(1_000, Some(1_000)),
        ProgressEvent::Phase(Phase::Installing),
        ProgressEvent::install(Some(0.5)),
        ProgressEvent::install(Some(1.0)),
        ProgressEvent::Phase(Phase::Finalizing),
    ]
}

fn demo_catalog() -> Vec<FakePackage> {
    vec![
        FakePackage::new("Git.Git", "Git", "2.47.1")
            .with_versions(["2.45.0", "2.46.0", "2.47.0", "2.47.1"])
            .with_publisher("The Git Development Community")
            .with_summary("Distributed version control system")
            .with_description(
                "Git is a free and open source distributed version control system designed to handle everything from small to very large projects with speed and efficiency.",
            )
            .with_homepage("https://git-scm.com")
            .with_license("GPL-2.0")
            .with_installer_types(["exe"])
            .with_tags(["git", "vcs", "cli", "scm"]),
        FakePackage::new("Mozilla.Firefox", "Mozilla Firefox", "134.0")
            .with_versions(["132.0", "133.0", "134.0"])
            .with_publisher("Mozilla")
            .with_summary("Fast, private web browser")
            .with_description(
                "Mozilla Firefox is a free and open source web browser developed by the Mozilla Foundation.",
            )
            .with_homepage("https://www.mozilla.org/firefox/")
            .with_license("MPL-2.0")
            .with_installer_types(["exe", "msi"])
            .with_tags(["browser", "web"]),
        FakePackage::new("Microsoft.VisualStudioCode", "Microsoft Visual Studio Code", "1.96.0")
            .with_versions(["1.95.3", "1.96.0"])
            .with_publisher("Microsoft Corporation")
            .with_summary("Code editing. Redefined.")
            .with_description(
                "Visual Studio Code is a lightweight but powerful source code editor which runs on your desktop.",
            )
            .with_homepage("https://code.visualstudio.com")
            .with_license("MIT")
            .with_installer_types(["exe", "msi"])
            .with_tags(["editor", "ide", "development"]),
        FakePackage::new("7zip.7zip", "7-Zip", "24.09")
            .with_versions(["24.08", "24.09"])
            .with_publisher("Igor Pavlov")
            .with_summary("File archiver with a high compression ratio")
            .with_description("7-Zip is a file archiver with a high compression ratio.")
            .with_homepage("https://www.7-zip.org")
            .with_license("LGPL-2.1")
            .with_installer_types(["exe", "msi"])
            .with_tags(["archive", "zip", "7z", "utility"]),
        FakePackage::new("Notepad++.Notepad++", "Notepad++", "8.7.5")
            .with_versions(["8.7.1", "8.7.5"])
            .with_publisher("Don Ho")
            .with_summary("Free source code editor")
            .with_description(
                "Notepad++ is a free source code editor and Notepad replacement that supports several languages.",
            )
            .with_homepage("https://notepad-plus-plus.org")
            .with_license("GPL-3.0")
            .with_installer_types(["exe"])
            .with_tags(["editor", "notepad", "text"]),
    ]
}

#[async_trait]
impl PackageProvider for FakeProvider {
    fn id(&self) -> &ProviderId {
        &self.id
    }

    fn capabilities(&self) -> Capabilities {
        self.lock().capabilities
    }

    async fn status(&self) -> ProviderStatus {
        let mut state = self.lock();
        state.calls.push(FakeCall::Status);
        state.status.clone()
    }

    async fn search(&self, query: SearchQuery) -> Result<SearchResult, ProviderError> {
        query.validate()?;
        let mut state = self.lock();
        state.calls.push(FakeCall::Search {
            text: query.text.clone(),
        });
        let needle = query.text.trim().to_lowercase();
        let default_source = self.id.as_str().to_owned();
        let mut hits: Vec<PackageSummary> = Vec::new();
        for package in &state.packages {
            if query.exact_id {
                if !package.id.eq_ignore_ascii_case(needle.as_str()) {
                    continue;
                }
            } else {
                let searchable = format!(
                    "{} {} {} {} {}",
                    package.id.to_lowercase(),
                    package.name.to_lowercase(),
                    package
                        .publisher
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase(),
                    package
                        .summary
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase(),
                    package.tags.join(" ").to_lowercase(),
                );
                if !searchable.contains(&needle) {
                    continue;
                }
            }
            if let Some(sources) = &query.sources {
                let source_name = package.source.as_deref().unwrap_or(&default_source);
                if !sources.iter().any(|source| source == source_name) {
                    continue;
                }
            }
            hits.push(PackageSummary {
                package: self.package_ref_with_source(package),
                name: package.name.clone(),
                publisher: package.publisher.clone(),
                latest_version: Some(package.latest_version.clone()),
                summary: package.summary.clone(),
                icon_url: package.icon_url.clone(),
            });
        }
        let truncated = hits.len() > query.limit as usize;
        hits.truncate(query.limit as usize);
        Ok(SearchResult { hits, truncated })
    }

    async fn details(&self, package: &PackageRef) -> Result<PackageDetails, ProviderError> {
        package.validate()?;
        let mut state = self.lock();
        state.calls.push(FakeCall::Details {
            package: package.clone(),
        });
        let found =
            find_package(&state.packages, &package.id).ok_or_else(|| ProviderError::NotFound {
                package: package.clone(),
            })?;
        Ok(PackageDetails {
            package: self.package_ref_with_source(found),
            name: found.name.clone(),
            publisher: found.publisher.clone(),
            description: found.description.clone(),
            homepage: found.homepage.clone(),
            license: found.license.clone(),
            license_url: None,
            latest_version: Some(found.latest_version.clone()),
            versions: found.versions.clone(),
            installer_types: found.installer_types.clone(),
            tags: found.tags.clone(),
            icon_url: found.icon_url.clone(),
        })
    }

    async fn installed(&self) -> Result<Vec<InstalledPackage>, ProviderError> {
        let (read_delay, packages) = {
            let mut state = self.lock();
            state.calls.push(FakeCall::Installed);
            if let Some(error) = &state.installed_failure {
                return Err(error.clone());
            }
            let mut packages = Vec::new();
            for package in &state.packages {
                if let Some(info) = state.installed.get(&package.id) {
                    packages.push(InstalledPackage {
                        package: self.package_ref_with_source(package),
                        name: package.name.clone(),
                        publisher: package.publisher.clone(),
                        installed_version: info.version.clone(),
                        scope: info.scope,
                    });
                }
            }
            (state.read_delay, packages)
        };
        if !read_delay.is_zero() {
            tokio::time::sleep(read_delay).await;
        }
        Ok(packages)
    }

    async fn upgrades(&self) -> Result<Vec<UpgradeCandidate>, ProviderError> {
        let (read_delay, candidates) = {
            let mut state = self.lock();
            state.calls.push(FakeCall::Upgrades);
            if let Some(error) = &state.upgrades_failure {
                return Err(error.clone());
            }
            let mut candidates = Vec::new();
            for package in &state.packages {
                if let Some(info) = state.installed.get(&package.id) {
                    if info.version != package.latest_version {
                        candidates.push(UpgradeCandidate {
                            package: self.package_ref_with_source(package),
                            name: package.name.clone(),
                            publisher: package.publisher.clone(),
                            installed_version: info.version.clone(),
                            available_version: package.latest_version.clone(),
                            scope: info.scope,
                        });
                    }
                }
            }
            (state.read_delay, candidates)
        };
        if !read_delay.is_zero() {
            tokio::time::sleep(read_delay).await;
        }
        Ok(candidates)
    }

    async fn sources(&self) -> Result<Vec<SourceInfo>, ProviderError> {
        // The fake catalog lives on the provider's default source (`fake` for the demo
        // provider); packages with an explicit `source` add their own source entry. Every
        // returned `name` is accepted by `search(SearchQuery::sources)`.
        let state = self.lock();
        let default_source = self.id.as_str().to_owned();
        let mut names: Vec<String> = Vec::new();
        for package in &state.packages {
            let name = package.source.as_deref().unwrap_or(&default_source);
            if !names.iter().any(|existing| existing == name) {
                names.push(name.to_owned());
            }
        }
        if names.is_empty() {
            // An empty catalog still has the provider's default source.
            names.push(default_source.clone());
        }
        // Default source first, remaining sources alphabetically for deterministic output.
        names.sort_by(|left, right| {
            let left_default = left == &default_source;
            let right_default = right == &default_source;
            right_default
                .cmp(&left_default)
                .then_with(|| left.cmp(right))
        });
        Ok(names
            .into_iter()
            .map(|name| SourceInfo {
                id: name.clone(),
                name,
                kind: "fake".to_owned(),
                argument: None,
                explicit: false,
            })
            .collect())
    }

    async fn install(
        &self,
        ctx: OpCtx,
        request: InstallRequest,
    ) -> Result<OpOutcome, ProviderError> {
        request.validate()?;
        self.run_mutation(ctx, Mutation::Install(request)).await
    }

    async fn uninstall(
        &self,
        ctx: OpCtx,
        request: UninstallRequest,
    ) -> Result<OpOutcome, ProviderError> {
        request.validate()?;
        self.run_mutation(ctx, Mutation::Uninstall(request)).await
    }

    async fn upgrade(
        &self,
        ctx: OpCtx,
        request: UpgradeRequest,
    ) -> Result<OpOutcome, ProviderError> {
        request.validate()?;
        self.run_mutation(ctx, Mutation::Upgrade(request)).await
    }
}

impl FakeProvider {
    fn package_ref_with_source(&self, package: &FakePackage) -> PackageRef {
        let reference = self.package_ref(&package.id);
        match &package.source {
            Some(source) => reference.with_source(source.clone()),
            None => reference,
        }
    }
}
