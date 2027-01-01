//! COM session that owns the `PackageManager` object and runs on the COM MTA thread.

use super::bindings::{
    CatalogPackage, CompositeSearchBehavior, ConnectResultStatus,
    CreateCompositePackageCatalogOptions, FindPackagesOptions, FindPackagesResult,
    FindPackagesResultStatus, IConnectResult2, IFindPackagesResult2, IPackageCatalogInfo2,
    IPackageCatalogInfo3, IPackageCatalogReference3, IPackageManager7, IPackageVersionInfo3,
    IPackageVersionInfo4, InstallOptions, LocalPackageCatalog, PackageCatalog,
    PackageCatalogReference, PackageCatalogTrustLevel, PackageFieldMatchOption,
    PackageInstallerType, PackageManager, PackageMatchField, PackageMatchFilter, PackageVersionId,
    PackageVersionInfo,
};
use super::classes::{
    activate, CLSID_CREATE_COMPOSITE_PACKAGE_CATALOG_OPTIONS, CLSID_FIND_PACKAGES_OPTIONS,
    CLSID_INSTALL_OPTIONS, CLSID_PACKAGE_MANAGER, CLSID_PACKAGE_MATCH_FILTER,
};
use super::mutate::find_exact_in_catalog;
use super::util::{
    check, connect_status_name, find_status_name, non_empty, nullable, vector_items,
};
use crate::dto::{
    InstalledHit, ListResult, PackageDetailsHit, PackageHit, SearchOptions, SourceAgreement,
    SourceInfo, SourceOrigin, UpgradeHit,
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
    /// Composite search catalogs restricted to an explicit set of sources, keyed by the
    /// sorted source ids joined with `\u{1f}`.
    scoped_search_catalogs: HashMap<String, PackageCatalog>,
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
            scoped_search_catalogs: HashMap::new(),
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
    /// With default [`SearchOptions`] uses a composite catalog with
    /// `RemotePackagesFromAllCatalogs`, so matches carry installed information
    /// (`installed_version`, `update_available`). `limit == 0` means unlimited
    /// (`ResultLimit = 0`).
    ///
    /// * `options.exact_id` switches the selector to `PackageMatchField::Id` +
    ///   `PackageFieldMatchOption::Equals` (case-sensitive at the winget server).
    /// * `options.sources` restricts the search to the listed sources (resolved by id or
    ///   display name, case-insensitively). A composite catalog is built from exactly
    ///   those sources, so results need no post-filtering; explicit sources and sources
    ///   whose agreements were not accepted can be searched when named explicitly (the
    ///   latter fails in `Connect` with `CatalogConnect`/`SourceAgreementsNotAccepted`).
    ///   Unknown sources fail with [`WingetError::SourceNotFound`]. The composite catalog
    ///   is cached per source set for the lifetime of the session.
    pub(crate) fn search_with_options(
        &mut self,
        query: &str,
        limit: u32,
        options: &SearchOptions,
    ) -> Result<ListResult<PackageHit>, WingetError> {
        if query.trim().is_empty() {
            return Err(WingetError::InvalidArgument(
                "search query must not be empty",
            ));
        }

        let find_options = create_find_options(limit)?;
        let (field, match_option) = if options.exact_id {
            (PackageMatchField::Id, PackageFieldMatchOption::Equals)
        } else {
            (
                PackageMatchField::CatalogDefault,
                PackageFieldMatchOption::ContainsCaseInsensitive,
            )
        };
        let filter = create_filter(field, match_option, query)?;
        let selectors = check("FindPackagesOptions.Selectors", find_options.Selectors())?;
        check("Selectors.Append", selectors.Append(&filter))?;

        let catalog = self.search_catalog_for(options.sources.as_deref())?;
        let result = run_find(&catalog, &find_options)?;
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

    /// Returns the catalog used by `search_with_options`: the cached default composite
    /// catalog, or a cached composite catalog restricted to the requested sources.
    fn search_catalog_for(
        &mut self,
        sources: Option<&[String]>,
    ) -> Result<PackageCatalog, WingetError> {
        let Some(sources) = sources else {
            return Ok(self.ensure_search_catalog()?.clone());
        };
        if sources.is_empty() {
            return Err(WingetError::InvalidArgument(
                "search sources must not be empty",
            ));
        }
        let mut refs = Vec::with_capacity(sources.len());
        let mut ids: Vec<String> = Vec::with_capacity(sources.len());
        for source in sources {
            let (reference, info) = self.find_source_entry(source)?;
            if !ids.contains(&info.id) {
                ids.push(info.id.clone());
                refs.push(reference);
            }
        }
        let key = ids.join("\u{1f}");
        if let Some(catalog) = self.scoped_search_catalogs.get(&key) {
            return Ok(catalog.clone());
        }
        let catalog = self.connect_composite(
            &refs,
            CompositeSearchBehavior::RemotePackagesFromAllCatalogs,
        )?;
        self.scoped_search_catalogs.insert(key, catalog.clone());
        Ok(catalog)
    }

    /// Returns detailed information about one package by exact id.
    ///
    /// * `source` — optional source id/display name (resolved like mutations); `None`
    ///   searches the composite catalog of default usable remote sources.
    /// * The package is resolved with [`find_exact_in_catalog`] (same rule as
    ///   `install`/`uninstall`/`upgrade`: case-sensitive first, then case-insensitive).
    /// * Metadata, tags, icons and installer kinds are best-effort: missing
    ///   `IPackageVersionInfo4` support or metadata errors leave those fields empty while
    ///   `id`, `name`, source and versions are still returned.
    pub(crate) fn details(
        &mut self,
        id: &str,
        source: Option<&str>,
    ) -> Result<PackageDetailsHit, WingetError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(WingetError::InvalidArgument("package id must not be empty"));
        }
        let (catalog, fallback_source) = match source {
            Some(source) => {
                let (catalog, info) = self.ensure_source_catalog(source)?;
                (catalog, Some(info))
            }
            None => (self.ensure_search_catalog()?.clone(), None),
        };
        let Some(package) = find_exact_in_catalog(&catalog, id)? else {
            return Err(WingetError::PackageNotFound {
                id: id.to_owned(),
                requested_source: source.map(str::to_owned),
            });
        };
        map_details_hit(&package, fallback_source.as_ref())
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

/// Metadata extracted from `ICatalogPackageMetadata` for a package version.
#[derive(Default)]
struct DetailsMetadata {
    publisher: Option<String>,
    description: Option<String>,
    homepage: Option<String>,
    license: Option<String>,
    license_url: Option<String>,
    tags: Vec<String>,
    icon_url: Option<String>,
}

fn map_details_hit(
    package: &CatalogPackage,
    fallback_source: Option<&SourceInfo>,
) -> Result<PackageDetailsHit, WingetError> {
    let id = check("CatalogPackage.Id", package.Id())?;
    let name = check("CatalogPackage.Name", package.Name())?;
    let default_version = nullable(
        "CatalogPackage.DefaultInstallVersion",
        package.DefaultInstallVersion(),
    )?;

    let version_vector = check(
        "CatalogPackage.AvailableVersions",
        package.AvailableVersions(),
    )?;
    let version_ids = vector_items(&version_vector, "AvailableVersions")?;
    let mut versions = Vec::with_capacity(version_ids.len());
    for version_id in &version_ids {
        if let Some(version) = non_empty(check("PackageVersionId.Version", version_id.Version())?) {
            versions.push(version);
        }
    }

    let latest_version = default_version
        .as_ref()
        .and_then(|version| version.Version().ok())
        .and_then(non_empty);

    let (source_id, source_name) = match default_version.as_ref().and_then(version_catalog) {
        Some((source_id, source_name)) if !source_name.is_empty() => (source_id, source_name),
        _ => match fallback_source {
            Some(info) => (info.id.clone(), info.name.clone()),
            None => (String::new(), String::new()),
        },
    };

    let metadata = fetch_details_metadata(default_version.as_ref(), package, &version_ids);
    let publisher = metadata
        .publisher
        .or_else(|| default_version.as_ref().and_then(version_publisher));
    let installer_types = collect_installer_types(default_version.as_ref(), package, &version_ids);

    Ok(PackageDetailsHit {
        id,
        name,
        source_id,
        source_name,
        publisher,
        description: metadata.description,
        homepage: metadata.homepage,
        license: metadata.license,
        license_url: metadata.license_url,
        latest_version,
        versions,
        installer_types,
        tags: metadata.tags,
        icon_url: metadata.icon_url,
    })
}

fn metadata_version(
    default_version: Option<&PackageVersionInfo>,
    package: &CatalogPackage,
    version_ids: &[PackageVersionId],
) -> Option<PackageVersionInfo> {
    if let Some(version) = default_version {
        return Some(version.clone());
    }
    let first = version_ids.first()?;
    package.GetPackageVersionInfo(first).ok()
}

fn fetch_details_metadata(
    default_version: Option<&PackageVersionInfo>,
    package: &CatalogPackage,
    version_ids: &[PackageVersionId],
) -> DetailsMetadata {
    // Metadata is best-effort enrichment: older servers without IPackageVersionInfo4 or a
    // failing metadata call must not fail the whole details lookup.
    let Some(version) = metadata_version(default_version, package, version_ids) else {
        return DetailsMetadata::default();
    };
    let Ok(version4) = version.cast::<IPackageVersionInfo4>() else {
        return DetailsMetadata::default();
    };
    let metadata = match version4.GetCatalogPackageMetadata() {
        Ok(metadata) => metadata,
        Err(_) => match version4.GetCatalogPackageMetadata2("en-US") {
            Ok(metadata) => metadata,
            Err(_) => return DetailsMetadata::default(),
        },
    };
    let mut out = DetailsMetadata {
        publisher: metadata.Publisher().ok().and_then(non_empty),
        description: metadata
            .Description()
            .ok()
            .and_then(non_empty)
            .or_else(|| metadata.ShortDescription().ok().and_then(non_empty)),
        homepage: metadata.PackageUrl().ok().and_then(non_empty),
        license: metadata.License().ok().and_then(non_empty),
        license_url: metadata.LicenseUrl().ok().and_then(non_empty),
        tags: Vec::new(),
        icon_url: None,
    };
    if let Ok(tags_vector) = metadata.Tags() {
        if let Ok(tags) = vector_items(&tags_vector, "Tags") {
            out.tags = tags
                .into_iter()
                .map(|tag| tag.to_string_lossy())
                .filter(|tag| !tag.is_empty())
                .collect();
        }
    }
    if let Ok(icons_vector) = metadata.Icons() {
        if let Ok(icons) = vector_items(&icons_vector, "Icons") {
            out.icon_url = icons
                .iter()
                .filter_map(|icon| icon.Url().ok())
                .find(|url| url.starts_with("https://"));
        }
    }
    out
}

fn collect_installer_types(
    default_version: Option<&PackageVersionInfo>,
    package: &CatalogPackage,
    version_ids: &[PackageVersionId],
) -> Vec<String> {
    // Only inspect the default (or first available) version: querying every version made
    // packages with 100+ versions (for example Firefox) spend tens of seconds fetching
    // per-version installer data just for a type chip.
    let version = match default_version {
        Some(version) => version.clone(),
        None => match version_ids
            .first()
            .and_then(|id| package.GetPackageVersionInfo(id).ok())
        {
            Some(version) => version,
            None => return Vec::new(),
        },
    };
    let Ok(install_options) =
        activate::<InstallOptions>(&CLSID_INSTALL_OPTIONS, "CoCreateInstance(InstallOptions)")
    else {
        return Vec::new();
    };
    applicable_installer_type(&version, &install_options)
        .map(str::to_owned)
        .into_iter()
        .collect()
}

fn applicable_installer_type(
    version: &PackageVersionInfo,
    install_options: &InstallOptions,
) -> Option<&'static str> {
    let version4 = version.cast::<IPackageVersionInfo4>().ok()?;
    let installer = version4.GetApplicableInstaller(install_options).ok()?;
    installer_type_name(installer.InstallerType().ok()?)
}

fn installer_type_name(kind: PackageInstallerType) -> Option<&'static str> {
    let value = kind.0;
    if value == PackageInstallerType::Inno.0 {
        Some("inno")
    } else if value == PackageInstallerType::Wix.0 {
        Some("wix")
    } else if value == PackageInstallerType::Msi.0 {
        Some("msi")
    } else if value == PackageInstallerType::Nullsoft.0 {
        Some("nullsoft")
    } else if value == PackageInstallerType::Zip.0 {
        Some("zip")
    } else if value == PackageInstallerType::Msix.0 {
        Some("msix")
    } else if value == PackageInstallerType::Exe.0 {
        Some("exe")
    } else if value == PackageInstallerType::Burn.0 {
        Some("burn")
    } else if value == PackageInstallerType::MSStore.0 {
        Some("msstore")
    } else if value == PackageInstallerType::Portable.0 {
        Some("portable")
    } else if value == PackageInstallerType::Font.0 {
        Some("font")
    } else {
        None
    }
}
