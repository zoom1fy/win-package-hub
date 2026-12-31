//! COM session that owns the `PackageManager` object and runs on the COM MTA thread.

use super::bindings::{
    CatalogPackage, CompositeSearchBehavior, ConnectResultStatus,
    CreateCompositePackageCatalogOptions, FindPackagesOptions, FindPackagesResult,
    FindPackagesResultStatus, IConnectResult2, IFindPackagesResult2, IPackageCatalogInfo2,
    IPackageCatalogInfo3, IPackageCatalogReference3, IPackageManager7, IPackageVersionInfo3,
    LocalPackageCatalog, PackageCatalog, PackageCatalogReference, PackageCatalogTrustLevel,
    PackageFieldMatchOption, PackageManager, PackageMatchField, PackageMatchFilter,
    PackageVersionInfo,
};
use super::classes::{
    activate, CLSID_CREATE_COMPOSITE_PACKAGE_CATALOG_OPTIONS, CLSID_FIND_PACKAGES_OPTIONS,
    CLSID_PACKAGE_MANAGER, CLSID_PACKAGE_MATCH_FILTER,
};
use super::util::{
    check, connect_status_name, find_status_name, non_empty, nullable, vector_items,
};
use crate::dto::{
    InstalledHit, ListResult, PackageHit, SourceAgreement, SourceInfo, SourceOrigin, UpgradeHit,
};
use crate::error::WingetError;
use std::collections::HashMap;
use windows_core::Interface;

/// A configured source reference together with its parsed description.
struct SourceEntry {
    reference: PackageCatalogReference,
    info: SourceInfo,
}

/// All COM state used by the client. Lives on the dedicated MTA worker thread only.
pub(crate) struct ComSession {
    manager: PackageManager,
    sources: Option<Vec<SourceEntry>>,
    /// Composite catalog used by `search` (remote packages correlated with installed info).
    search_catalog: Option<PackageCatalog>,
    /// Composite catalog used by `installed`/`upgrades` (installed packages correlated with
    /// remote packages); falls back to the raw installed catalog when no remote source is usable.
    local_catalog: Option<PackageCatalog>,
    /// Connected single-source catalogs used by mutations with an explicit source.
    source_catalogs: HashMap<String, PackageCatalog>,
    /// Composite `LocalCatalogs` built from a single remote source (for `uninstall`/`upgrade`
    /// with an explicit source).
    local_catalogs_by_source: HashMap<String, PackageCatalog>,
}

impl ComSession {
    /// Activates `PackageManager` through `CoCreateInstance`.
    ///
    /// The calling thread must already be initialized as MTA and
    /// `Microsoft.Management.Deployment.winmd` must be next to the executable.
    pub(crate) fn new() -> Result<Self, WingetError> {
        let manager =
            activate::<PackageManager>(&CLSID_PACKAGE_MANAGER, "CoCreateInstance(PackageManager)")?;
        Ok(Self {
            manager,
            sources: None,
            search_catalog: None,
            local_catalog: None,
            source_catalogs: HashMap::new(),
            local_catalogs_by_source: HashMap::new(),
        })
    }

    /// Returns the `PackageManager` used by this session (for mutation calls).
    pub(super) fn manager(&self) -> &PackageManager {
        &self.manager
    }

    /// Drops the cached composite local catalog so the next lookup reconnects.
    pub(super) fn reset_local_catalog(&mut self) {
        self.local_catalog = None;
    }

    /// Returns the connected catalog for an explicit source (matched by id or name,
    /// case-insensitively), caching it for the lifetime of the session.
    pub(super) fn ensure_source_catalog(
        &mut self,
        source: &str,
    ) -> Result<(PackageCatalog, SourceInfo), WingetError> {
        let (reference, info) = self.find_source_entry(source)?;
        if let Some(catalog) = self.source_catalogs.get(&info.id) {
            return Ok((catalog.clone(), info));
        }
        let catalog = connect_catalog(&reference)?;
        self.source_catalogs
            .insert(info.id.clone(), catalog.clone());
        Ok((catalog, info))
    }

    /// Builds/caches a composite `LocalCatalogs` catalog for installed packages correlated
    /// with a single explicit remote source.
    pub(super) fn ensure_local_catalog_for_source(
        &mut self,
        source: &str,
    ) -> Result<(PackageCatalog, SourceInfo), WingetError> {
        let (reference, info) = self.find_source_entry(source)?;
        if let Some(catalog) = self.local_catalogs_by_source.get(&info.id) {
            return Ok((catalog.clone(), info));
        }
        let catalog =
            self.connect_composite(&[reference], CompositeSearchBehavior::LocalCatalogs)?;
        self.local_catalogs_by_source
            .insert(info.id.clone(), catalog.clone());
        Ok((catalog, info))
    }

    fn find_source_entry(
        &mut self,
        source: &str,
    ) -> Result<(PackageCatalogReference, SourceInfo), WingetError> {
        if self.sources.is_none() {
            self.sources = Some(self.fetch_sources()?);
        }
        let entries = match self.sources.as_ref() {
            Some(entries) => entries,
            None => {
                return Err(WingetError::WorkerUnavailable(
                    "source list was not initialized".to_owned(),
                ))
            }
        };
        let matched = entries
            .iter()
            .find(|entry| {
                entry.info.id.eq_ignore_ascii_case(source)
                    || entry.info.name.eq_ignore_ascii_case(source)
            })
            .ok_or_else(|| WingetError::SourceNotFound(source.to_owned()))?;
        Ok((matched.reference.clone(), matched.info.clone()))
    }

    /// Returns `PackageManager.Version` (winget version reported by the COM server).
    pub(crate) fn version(&self) -> Result<String, WingetError> {
        let v7 = check(
            "QueryInterface(IPackageManager7)",
            self.manager.cast::<IPackageManager7>(),
        )?;
        check("IPackageManager7.Version", v7.Version())
    }

    /// Returns all configured sources (`PackageManager.GetPackageCatalogs`).
    pub(crate) fn list_sources(&mut self) -> Result<Vec<SourceInfo>, WingetError> {
        let entries = self.fetch_sources()?;
        let infos = entries.iter().map(|entry| entry.info.clone()).collect();
        self.sources = Some(entries);
        Ok(infos)
    }

    /// Searches available packages across usable default remote sources.
    ///
    /// Uses a composite catalog with `RemotePackagesFromAllCatalogs`, so matches carry
    /// installed information (`installed_version`, `update_available`). `limit == 0` means
    /// unlimited (`ResultLimit = 0`).
    pub(crate) fn search(
        &mut self,
        query: &str,
        limit: u32,
    ) -> Result<ListResult<PackageHit>, WingetError> {
        if query.trim().is_empty() {
            return Err(WingetError::InvalidArgument(
                "search query must not be empty",
            ));
        }

        let options = create_find_options(limit)?;
        let filter = create_filter(
            PackageMatchField::CatalogDefault,
            PackageFieldMatchOption::ContainsCaseInsensitive,
            query,
        )?;
        let selectors = check("FindPackagesOptions.Selectors", options.Selectors())?;
        check("Selectors.Append", selectors.Append(&filter))?;

        let catalog = self.ensure_search_catalog()?;
        let result = run_find(catalog, &options)?;
        let (limit_exceeded, packages) = collect_matches(&result)?;
        let mut items = Vec::with_capacity(packages.len());
        for package in &packages {
            items.push(map_package_hit(package)?);
        }
        Ok(ListResult {
            items,
            limit_exceeded,
        })
    }

    /// Lists installed packages with correlation to available remote packages.
    ///
    /// Uses a composite catalog with `LocalCatalogs`, so `available_version`,
    /// `source_name`, and `update_available` are populated when the package is known to a
    /// remote source. `limit == 0` means unlimited (`ResultLimit = 0`).
    pub(crate) fn installed(
        &mut self,
        limit: u32,
    ) -> Result<ListResult<InstalledHit>, WingetError> {
        let options = create_find_options(limit)?;
        let catalog = self.ensure_local_catalog()?;
        let result = run_find(catalog, &options)?;
        let (limit_exceeded, packages) = collect_matches(&result)?;
        let mut items = Vec::with_capacity(packages.len());
        for package in &packages {
            items.push(map_installed_hit(package)?);
        }
        Ok(ListResult {
            items,
            limit_exceeded,
        })
    }

    /// Lists installed packages for which `IsUpdateAvailable` is true.
    ///
    /// Runs an unlimited `LocalCatalogs` composite search and filters matches locally.
    pub(crate) fn upgrades(&mut self) -> Result<ListResult<UpgradeHit>, WingetError> {
        let options = create_find_options(0)?;
        let catalog = self.ensure_local_catalog()?;
        let result = run_find(catalog, &options)?;
        let (limit_exceeded, packages) = collect_matches(&result)?;
        let mut items = Vec::new();
        for package in &packages {
            if check(
                "CatalogPackage.IsUpdateAvailable",
                package.IsUpdateAvailable(),
            )? {
                items.push(map_upgrade_hit(package)?);
            }
        }
        Ok(ListResult {
            items,
            limit_exceeded,
        })
    }

    fn fetch_sources(&self) -> Result<Vec<SourceEntry>, WingetError> {
        let catalogs = check(
            "IPackageManager.GetPackageCatalogs",
            self.manager.GetPackageCatalogs(),
        )?;
        let count = check("GetPackageCatalogs.Size", catalogs.Size())?;
        let mut entries = Vec::with_capacity(count as usize);
        for index in 0..count {
            let reference = check("GetPackageCatalogs.GetAt", catalogs.GetAt(index))?;
            let info = fetch_source_info(&reference)?;
            entries.push(SourceEntry { reference, info });
        }
        Ok(entries)
    }

    fn usable_remote_refs(&mut self) -> Result<Vec<PackageCatalogReference>, WingetError> {
        if self.sources.is_none() {
            self.sources = Some(self.fetch_sources()?);
        }
        let refs = match self.sources.as_ref() {
            Some(entries) => entries
                .iter()
                .filter(|entry| entry.info.is_default_usable())
                .map(|entry| entry.reference.clone())
                .collect(),
            None => Vec::new(),
        };
        Ok(refs)
    }

    fn connect_composite(
        &self,
        refs: &[PackageCatalogReference],
        behavior: CompositeSearchBehavior,
    ) -> Result<PackageCatalog, WingetError> {
        let options = activate::<CreateCompositePackageCatalogOptions>(
            &CLSID_CREATE_COMPOSITE_PACKAGE_CATALOG_OPTIONS,
            "CoCreateInstance(CreateCompositePackageCatalogOptions)",
        )?;
        let catalogs = check(
            "CreateCompositePackageCatalogOptions.Catalogs",
            options.Catalogs(),
        )?;
        for reference in refs {
            check("Catalogs.Append", catalogs.Append(reference))?;
        }
        check(
            "CreateCompositePackageCatalogOptions.SetCompositeSearchBehavior",
            options.SetCompositeSearchBehavior(behavior),
        )?;
        let composite_ref = check(
            "IPackageManager.CreateCompositePackageCatalog",
            self.manager.CreateCompositePackageCatalog(&options),
        )?;
        connect_catalog(&composite_ref)
    }

    pub(super) fn ensure_search_catalog(&mut self) -> Result<&PackageCatalog, WingetError> {
        if self.search_catalog.is_none() {
            let refs = self.usable_remote_refs()?;
            if refs.is_empty() {
                return Err(WingetError::NoUsableSources);
            }
            let catalog = self.connect_composite(
                &refs,
                CompositeSearchBehavior::RemotePackagesFromAllCatalogs,
            )?;
            self.search_catalog = Some(catalog);
        }
        match self.search_catalog.as_ref() {
            Some(catalog) => Ok(catalog),
            None => Err(WingetError::WorkerUnavailable(
                "search catalog was not initialized".to_owned(),
            )),
        }
    }

    pub(super) fn ensure_local_catalog(&mut self) -> Result<&PackageCatalog, WingetError> {
        if self.local_catalog.is_none() {
            let refs = self.usable_remote_refs()?;
            let catalog = if refs.is_empty() {
                let installed_ref = check(
                    "IPackageManager.GetLocalPackageCatalog",
                    self.manager
                        .GetLocalPackageCatalog(LocalPackageCatalog::InstalledPackages),
                )?;
                connect_catalog(&installed_ref)?
            } else {
                self.connect_composite(&refs, CompositeSearchBehavior::LocalCatalogs)?
            };
            self.local_catalog = Some(catalog);
        }
        match self.local_catalog.as_ref() {
            Some(catalog) => Ok(catalog),
            None => Err(WingetError::WorkerUnavailable(
                "local catalog was not initialized".to_owned(),
            )),
        }
    }
}

fn fetch_source_info(reference: &PackageCatalogReference) -> Result<SourceInfo, WingetError> {
    let info = check("PackageCatalogReference.Info", reference.Info())?;
    let id = check("PackageCatalogInfo.Id", info.Id())?;
    let name = check("PackageCatalogInfo.Name", info.Name())?;
    let kind = check("PackageCatalogInfo.Type", info.Type())?;
    let argument = check("PackageCatalogInfo.Argument", info.Argument())?;
    let origin = SourceOrigin::from_raw(check("PackageCatalogInfo.Origin", info.Origin())?.0);
    let trusted = check("PackageCatalogInfo.TrustLevel", info.TrustLevel())?.0
        == PackageCatalogTrustLevel::Trusted.0;
    let explicit = info
        .cast::<IPackageCatalogInfo2>()
        .ok()
        .and_then(|info2| info2.Explicit().ok())
        .unwrap_or(false);
    let priority = info
        .cast::<IPackageCatalogInfo3>()
        .ok()
        .and_then(|info3| info3.Priority().ok())
        .unwrap_or(0);
    let is_composite = check(
        "PackageCatalogReference.IsComposite",
        reference.IsComposite(),
    )?;

    let (agreements, agreements_accepted) = match reference.cast::<IPackageCatalogReference3>() {
        Ok(reference3) => {
            let accepted = check(
                "PackageCatalogReference.AcceptSourceAgreements",
                reference3.AcceptSourceAgreements(),
            )?;
            let vector = check(
                "PackageCatalogReference.SourceAgreements",
                reference3.SourceAgreements(),
            )?;
            let raw_agreements = vector_items(&vector, "SourceAgreements")?;
            let mut agreements = Vec::with_capacity(raw_agreements.len());
            for agreement in &raw_agreements {
                agreements.push(SourceAgreement {
                    label: check("SourceAgreement.Label", agreement.Label())?,
                    text: check("SourceAgreement.Text", agreement.Text())?,
                    url: check("SourceAgreement.Url", agreement.Url())?,
                });
            }
            (agreements, accepted)
        }
        // Very old winget builds without IPackageCatalogReference3 have no agreements API.
        Err(_) => (Vec::new(), true),
    };

    Ok(SourceInfo {
        id,
        name,
        kind,
        argument,
        origin,
        trusted,
        explicit,
        priority,
        is_composite,
        agreements,
        agreements_accepted,
    })
}

pub(super) fn create_find_options(limit: u32) -> Result<FindPackagesOptions, WingetError> {
    let options = activate::<FindPackagesOptions>(
        &CLSID_FIND_PACKAGES_OPTIONS,
        "CoCreateInstance(FindPackagesOptions)",
    )?;
    check(
        "FindPackagesOptions.SetResultLimit",
        options.SetResultLimit(limit),
    )?;
    Ok(options)
}

pub(super) fn create_filter(
    field: PackageMatchField,
    option: PackageFieldMatchOption,
    value: &str,
) -> Result<PackageMatchFilter, WingetError> {
    let filter = activate::<PackageMatchFilter>(
        &CLSID_PACKAGE_MATCH_FILTER,
        "CoCreateInstance(PackageMatchFilter)",
    )?;
    check("PackageMatchFilter.SetField", filter.SetField(field))?;
    check("PackageMatchFilter.SetOption", filter.SetOption(option))?;
    check("PackageMatchFilter.SetValue", filter.SetValue(value))?;
    Ok(filter)
}

pub(super) fn connect_catalog(
    reference: &PackageCatalogReference,
) -> Result<PackageCatalog, WingetError> {
    let result = check("PackageCatalogReference.Connect", reference.Connect())?;
    let status = check("ConnectResult.Status", result.Status())?;
    if status.0 != ConnectResultStatus::Ok.0 {
        let extended_code = result
            .cast::<IConnectResult2>()
            .ok()
            .and_then(|result2| result2.ExtendedErrorCode().ok())
            .map(|code| code.0);
        return Err(WingetError::CatalogConnect {
            status: status.0,
            status_name: connect_status_name(status.0),
            extended_code,
        });
    }
    check("ConnectResult.PackageCatalog", result.PackageCatalog())
}

pub(super) fn run_find(
    catalog: &PackageCatalog,
    options: &FindPackagesOptions,
) -> Result<FindPackagesResult, WingetError> {
    let result = check("PackageCatalog.FindPackages", catalog.FindPackages(options))?;
    let status = check("FindPackagesResult.Status", result.Status())?;
    if status.0 != FindPackagesResultStatus::Ok.0 {
        let extended_code = result
            .cast::<IFindPackagesResult2>()
            .ok()
            .and_then(|result2| result2.ExtendedErrorCode().ok())
            .map(|code| code.0);
        return Err(WingetError::FindPackages {
            status: status.0,
            status_name: find_status_name(status.0),
            extended_code,
        });
    }
    Ok(result)
}

pub(super) fn collect_matches(
    result: &FindPackagesResult,
) -> Result<(bool, Vec<CatalogPackage>), WingetError> {
    let limit_exceeded = check(
        "FindPackagesResult.WasLimitExceeded",
        result.WasLimitExceeded(),
    )?;
    let matches = check("FindPackagesResult.Matches", result.Matches())?;
    let raw_matches = vector_items(&matches, "Matches")?;
    let mut packages = Vec::with_capacity(raw_matches.len());
    for raw_match in &raw_matches {
        packages.push(check(
            "MatchResult.CatalogPackage",
            raw_match.CatalogPackage(),
        )?);
    }
    Ok((limit_exceeded, packages))
}

/// Returns `(source_id, source_name)` of the catalog that owns a package version.
fn version_catalog(version: &PackageVersionInfo) -> Option<(String, String)> {
    let catalog = version.PackageCatalog().ok()?;
    let info = catalog.Info().ok()?;
    let id = info.Id().ok()?;
    let name = info.Name().ok()?;
    Some((id, name))
}

fn version_publisher(version: &PackageVersionInfo) -> Option<String> {
    version
        .cast::<IPackageVersionInfo3>()
        .ok()
        .and_then(|version3| version3.Publisher().ok())
        .and_then(non_empty)
}

fn map_package_hit(package: &CatalogPackage) -> Result<PackageHit, WingetError> {
    let id = check("CatalogPackage.Id", package.Id())?;
    let name = check("CatalogPackage.Name", package.Name())?;
    let installed_version = nullable(
        "CatalogPackage.InstalledVersion",
        package.InstalledVersion(),
    )?
    .and_then(|version| version.Version().ok())
    .and_then(non_empty);
    let default_version = nullable(
        "CatalogPackage.DefaultInstallVersion",
        package.DefaultInstallVersion(),
    )?;
    let update_available = check(
        "CatalogPackage.IsUpdateAvailable",
        package.IsUpdateAvailable(),
    )?;

    let (version, publisher, source_id, source_name) = match default_version.as_ref() {
        Some(default) => {
            let version = default.Version().ok().and_then(non_empty);
            let publisher = version_publisher(default);
            let (source_id, source_name) = version_catalog(default).unwrap_or_default();
            (version, publisher, source_id, source_name)
        }
        None => (None, None, String::new(), String::new()),
    };

    Ok(PackageHit {
        id,
        name,
        source_id,
        source_name,
        version,
        publisher,
        installed_version,
        update_available,
    })
}

fn map_installed_hit(package: &CatalogPackage) -> Result<InstalledHit, WingetError> {
    let id = check("CatalogPackage.Id", package.Id())?;
    let name = check("CatalogPackage.Name", package.Name())?;
    let installed = nullable(
        "CatalogPackage.InstalledVersion",
        package.InstalledVersion(),
    )?;
    let available = nullable(
        "CatalogPackage.DefaultInstallVersion",
        package.DefaultInstallVersion(),
    )?;
    let update_available = check(
        "CatalogPackage.IsUpdateAvailable",
        package.IsUpdateAvailable(),
    )?;

    let installed_version = installed
        .as_ref()
        .and_then(|version| version.Version().ok())
        .and_then(non_empty);
    let installed_publisher = installed.as_ref().and_then(version_publisher);
    let available_version = available
        .as_ref()
        .and_then(|version| version.Version().ok())
        .and_then(non_empty);
    let available_publisher = available.as_ref().and_then(version_publisher);
    let (source_id, source_name) = match available.as_ref().and_then(version_catalog) {
        Some((source_id, source_name)) if !source_name.is_empty() => {
            (Some(source_id), Some(source_name))
        }
        _ => (None, None),
    };

    Ok(InstalledHit {
        id,
        name,
        installed_version,
        available_version,
        publisher: installed_publisher.or(available_publisher),
        source_id,
        source_name,
        update_available,
    })
}

fn map_upgrade_hit(package: &CatalogPackage) -> Result<UpgradeHit, WingetError> {
    let id = check("CatalogPackage.Id", package.Id())?;
    let name = check("CatalogPackage.Name", package.Name())?;
    let installed = nullable(
        "CatalogPackage.InstalledVersion",
        package.InstalledVersion(),
    )?;
    let available = nullable(
        "CatalogPackage.DefaultInstallVersion",
        package.DefaultInstallVersion(),
    )?;

    let installed_version = installed
        .as_ref()
        .and_then(|version| version.Version().ok())
        .and_then(non_empty);
    let installed_publisher = installed.as_ref().and_then(version_publisher);
    let available_version = available
        .as_ref()
        .and_then(|version| version.Version().ok())
        .and_then(non_empty);
    let available_publisher = available.as_ref().and_then(version_publisher);
    let (source_id, source_name) = available
        .as_ref()
        .and_then(version_catalog)
        .unwrap_or_default();

    Ok(UpgradeHit {
        id,
        name,
        installed_version,
        available_version,
        publisher: installed_publisher.or(available_publisher),
        source_id,
        source_name,
    })
}
