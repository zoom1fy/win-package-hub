//! Public plain-data types returned by the winget COM client.
//!
//! None of these types expose COM interfaces or generated bindings.

/// Origin of a winget source (`PackageCatalogOrigin`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceOrigin {
    /// Built-in source.
    Predefined,
    /// User-added source.
    User,
    /// Value unknown to this version of the client.
    Unknown(i32),
}

impl SourceOrigin {
    pub(crate) fn from_raw(value: i32) -> Self {
        match value {
            0 => Self::Predefined,
            1 => Self::User,
            other => Self::Unknown(other),
        }
    }
}

impl std::fmt::Display for SourceOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Predefined => f.write_str("Predefined"),
            Self::User => f.write_str("User"),
            Self::Unknown(value) => write!(f, "Unknown({value})"),
        }
    }
}

/// A source agreement that the user may have to accept before a source can be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceAgreement {
    /// Short label of the agreement.
    pub label: String,
    /// Agreement text.
    pub text: String,
    /// URL with the full agreement text.
    pub url: String,
}

/// Description of a configured winget source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInfo {
    /// Source identifier (for example `Microsoft.Winget.Source_8wekyb3d8bbwe`).
    pub id: String,
    /// Display name (for example `winget`).
    pub name: String,
    /// Source type string as reported by winget (for example `Microsoft.PreIndexed.Package`).
    pub kind: String,
    /// Source argument (URL, path, or package family).
    pub argument: String,
    /// Whether the source is predefined or user-added.
    pub origin: SourceOrigin,
    /// Whether winget trusts the source.
    pub trusted: bool,
    /// Whether the source was added explicitly (excluded from default operations).
    pub explicit: bool,
    /// Source priority.
    pub priority: i32,
    /// Whether this catalog reference is a composite catalog.
    pub is_composite: bool,
    /// Agreements attached to the source.
    pub agreements: Vec<SourceAgreement>,
    /// Whether the source agreements are currently accepted.
    pub agreements_accepted: bool,
}

impl SourceInfo {
    /// Whether this source takes part in default composite searches.
    pub fn is_default_usable(&self) -> bool {
        !self.explicit && (self.agreements.is_empty() || self.agreements_accepted)
    }
}

/// A package found by [`crate::WingetClient::search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageHit {
    /// Package identifier (for example `Git.Git`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Source identifier of the catalog that provided the package.
    pub source_id: String,
    /// Source display name (for example `winget` or `msstore`).
    pub source_name: String,
    /// Latest applicable version (`DefaultInstallVersion`).
    pub version: Option<String>,
    /// Publisher of the available version.
    pub publisher: Option<String>,
    /// Installed version, when the package is installed.
    pub installed_version: Option<String>,
    /// Whether an installed version is older than the available version.
    pub update_available: bool,
}

/// An installed package returned by [`crate::WingetClient::installed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledHit {
    /// Package identifier (winget id when correlated with a remote source, otherwise an ARP/MSIX id).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Installed version string.
    pub installed_version: Option<String>,
    /// Latest applicable version available from the correlated remote source.
    pub available_version: Option<String>,
    /// Publisher of the installed package.
    pub publisher: Option<String>,
    /// Source identifier of the correlated remote package, if any.
    pub source_id: Option<String>,
    /// Source display name of the correlated remote package, if any.
    pub source_name: Option<String>,
    /// Whether an update is available.
    pub update_available: bool,
}

/// A package with an available upgrade, returned by [`crate::WingetClient::upgrades`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeHit {
    /// Package identifier used for the upgrade.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Currently installed version.
    pub installed_version: Option<String>,
    /// Available version that will be installed by an upgrade.
    pub available_version: Option<String>,
    /// Publisher of the package.
    pub publisher: Option<String>,
    /// Source identifier that provides the upgrade.
    pub source_id: String,
    /// Source display name (for example `winget`).
    pub source_name: String,
}

/// A limited list of results together with the winget "limit was exceeded" flag.
///
/// winget does not support pagination: when `limit_exceeded` is `true`, the query must be
/// narrowed instead of requesting the next page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListResult<T> {
    /// Returned items.
    pub items: Vec<T>,
    /// `FindPackagesResult.WasLimitExceeded`.
    pub limit_exceeded: bool,
}

/// Options for [`crate::WingetClient::search_with_options`].
///
/// The default value (no sources, `exact_id == false`) reproduces
/// [`crate::WingetClient::search`]: a case-insensitive substring search over the default
/// usable remote sources.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchOptions {
    /// Optional non-empty list of source identifiers or display names, matched
    /// case-insensitively against configured winget sources (the same resolution rule as
    /// `install`/`uninstall`/`upgrade`). When `None`, the composite catalog of all default
    /// usable sources is searched. An unknown source produces
    /// [`crate::WingetError::SourceNotFound`]; an empty list produces
    /// [`crate::WingetError::InvalidArgument`].
    pub sources: Option<Vec<String>>,
    /// When `true`, matches `PackageMatchField::Id` exactly
    /// (`PackageFieldMatchOption::Equals`) instead of the case-insensitive substring
    /// match over the catalog default field.
    pub exact_id: bool,
}

/// Detailed package information returned by [`crate::WingetClient::details`].
///
/// Metadata fields are best-effort: winget servers or manifests without
/// `IPackageVersionInfo4` metadata leave them empty (`None` / empty vectors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDetailsHit {
    /// Package identifier (for example `Git.Git`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Source identifier of the catalog that owns the package
    /// (for example `Microsoft.Winget.Source_8wekyb3d8bbwe`).
    pub source_id: String,
    /// Source display name (for example `winget` or `msstore`).
    pub source_name: String,
    /// Publisher name, when known.
    pub publisher: Option<String>,
    /// Full description (or the short description when no full one exists).
    pub description: Option<String>,
    /// Project homepage URL (`PackageUrl`), when known.
    pub homepage: Option<String>,
    /// License name, when known.
    pub license: Option<String>,
    /// License URL, when known.
    pub license_url: Option<String>,
    /// Default install version (`DefaultInstallVersion`), when known.
    pub latest_version: Option<String>,
    /// Versions from `CatalogPackage.AvailableVersions` in provider order (not deduplicated).
    pub versions: Vec<String>,
    /// Applicable installer kinds (for example `exe`, `msi`) for this machine, when known.
    pub installer_types: Vec<String>,
    /// Manifest tags, when known.
    pub tags: Vec<String>,
    /// First HTTPS icon URL from the manifest metadata, when known.
    pub icon_url: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_maps_known_and_unknown_values() {
        assert_eq!(SourceOrigin::from_raw(0), SourceOrigin::Predefined);
        assert_eq!(SourceOrigin::from_raw(1), SourceOrigin::User);
        assert_eq!(SourceOrigin::from_raw(7), SourceOrigin::Unknown(7));
        assert_eq!(SourceOrigin::Unknown(7).to_string(), "Unknown(7)");
    }

    #[test]
    fn default_usable_requires_non_explicit_and_accepted_agreements() {
        let mut source = SourceInfo {
            id: "id".into(),
            name: "winget".into(),
            kind: "type".into(),
            argument: "url".into(),
            origin: SourceOrigin::Predefined,
            trusted: true,
            explicit: false,
            priority: 0,
            is_composite: false,
            agreements: Vec::new(),
            agreements_accepted: true,
        };
        assert!(source.is_default_usable());

        source.explicit = true;
        assert!(!source.is_default_usable());

        source.explicit = false;
        source.agreements_accepted = false;
        assert!(source.is_default_usable());

        source.agreements.push(SourceAgreement {
            label: "Terms".into(),
            text: "text".into(),
            url: "https://example.invalid".into(),
        });
        assert!(!source.is_default_usable());

        source.agreements_accepted = true;
        assert!(source.is_default_usable());
    }
}
