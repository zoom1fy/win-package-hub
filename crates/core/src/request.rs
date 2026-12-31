//! Validated request and query types.
//!
//! Every type in this module validates itself in `validate()`, and deserialization goes
//! through the same validation, so invalid requests cannot silently enter the runtime
//! from persisted JSON or the helper protocol. Validation failures are always
//! [`ProviderError::InvalidRequest`].

use serde::{Deserialize, Serialize};

use crate::error::ProviderError;
use crate::ids::{PackageRef, Version};
use crate::model::{InstallMode, InstallScope, PinPolicy};
use crate::validate;

/// Request to install a package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "InstallRequestDef")]
pub struct InstallRequest {
    /// Package to install (id is validated; `source` pins the source when present).
    pub package: PackageRef,
    /// Target version; `None` means the provider's latest/default version.
    pub version: Option<Version>,
    /// Requested install scope.
    pub scope: InstallScope,
    /// Requested install mode.
    pub mode: InstallMode,
    /// Optional absolute Windows install directory.
    pub install_location: Option<String>,
    /// Whether the user accepted package agreements.
    pub accept_package_agreements: bool,
    /// Skip dependency installation when the provider supports it.
    pub skip_dependencies: bool,
}

#[derive(Deserialize)]
struct InstallRequestDef {
    package: PackageRef,
    version: Option<Version>,
    scope: InstallScope,
    mode: InstallMode,
    install_location: Option<String>,
    accept_package_agreements: bool,
    skip_dependencies: bool,
}

impl TryFrom<InstallRequestDef> for InstallRequest {
    type Error = ProviderError;

    fn try_from(def: InstallRequestDef) -> Result<Self, Self::Error> {
        let request = Self {
            package: def.package,
            version: def.version,
            scope: def.scope,
            mode: def.mode,
            install_location: def.install_location,
            accept_package_agreements: def.accept_package_agreements,
            skip_dependencies: def.skip_dependencies,
        };
        request.validate()?;
        Ok(request)
    }
}

impl InstallRequest {
    /// Creates a request with conservative defaults: latest version, scope `Any`, mode
    /// `Default`, no custom location, agreements not accepted, dependencies installed.
    pub fn new(package: PackageRef) -> Self {
        Self {
            package,
            version: None,
            scope: InstallScope::Any,
            mode: InstallMode::Default,
            install_location: None,
            accept_package_agreements: false,
            skip_dependencies: false,
        }
    }

    /// Validates the package reference, the optional version and the optional install location.
    pub fn validate(&self) -> Result<(), ProviderError> {
        self.package.validate()?;
        if let Some(version) = &self.version {
            version.validate()?;
        }
        if let Some(location) = &self.install_location {
            validate::validate_install_location("install_location", location)?;
        }
        Ok(())
    }
}

/// Request to uninstall an installed package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "UninstallRequestDef")]
pub struct UninstallRequest {
    /// Package to uninstall.
    pub package: PackageRef,
    /// Scope of the installed package (`Any` lets the provider detect it).
    pub scope: InstallScope,
    /// Requested uninstall mode.
    pub mode: InstallMode,
}

#[derive(Deserialize)]
struct UninstallRequestDef {
    package: PackageRef,
    scope: InstallScope,
    mode: InstallMode,
}

impl TryFrom<UninstallRequestDef> for UninstallRequest {
    type Error = ProviderError;

    fn try_from(def: UninstallRequestDef) -> Result<Self, Self::Error> {
        let request = Self {
            package: def.package,
            scope: def.scope,
            mode: def.mode,
        };
        request.validate()?;
        Ok(request)
    }
}

impl UninstallRequest {
    /// Creates a request with defaults: scope `Any`, mode `Default`.
    pub fn new(package: PackageRef) -> Self {
        Self {
            package,
            scope: InstallScope::Any,
            mode: InstallMode::Default,
        }
    }

    /// Validates the package reference.
    pub fn validate(&self) -> Result<(), ProviderError> {
        self.package.validate()
    }
}

/// Request to upgrade an installed package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "UpgradeRequestDef")]
pub struct UpgradeRequest {
    /// Package to upgrade.
    pub package: PackageRef,
    /// Target version; `None` means the latest available version.
    pub version: Option<Version>,
    /// Scope of the installed package (`Any` lets the provider detect it).
    pub scope: InstallScope,
    /// Requested install mode for the upgraded package.
    pub mode: InstallMode,
    /// Whether the user accepted package agreements for the new version.
    pub accept_package_agreements: bool,
    /// Skip dependency installation when the provider supports it.
    pub skip_dependencies: bool,
}

#[derive(Deserialize)]
struct UpgradeRequestDef {
    package: PackageRef,
    version: Option<Version>,
    scope: InstallScope,
    mode: InstallMode,
    accept_package_agreements: bool,
    skip_dependencies: bool,
}

impl TryFrom<UpgradeRequestDef> for UpgradeRequest {
    type Error = ProviderError;

    fn try_from(def: UpgradeRequestDef) -> Result<Self, Self::Error> {
        let request = Self {
            package: def.package,
            version: def.version,
            scope: def.scope,
            mode: def.mode,
            accept_package_agreements: def.accept_package_agreements,
            skip_dependencies: def.skip_dependencies,
        };
        request.validate()?;
        Ok(request)
    }
}

impl UpgradeRequest {
    /// Creates a request with defaults: latest available version, scope `Any`, mode
    /// `Default`, agreements not accepted, dependencies installed.
    pub fn new(package: PackageRef) -> Self {
        Self {
            package,
            version: None,
            scope: InstallScope::Any,
            mode: InstallMode::Default,
            accept_package_agreements: false,
            skip_dependencies: false,
        }
    }

    /// Validates the package reference and the optional target version.
    pub fn validate(&self) -> Result<(), ProviderError> {
        self.package.validate()?;
        if let Some(version) = &self.version {
            version.validate()?;
        }
        Ok(())
    }
}

/// Request to change the pin of an installed package (`PackageProvider::set_pin`).
///
/// `version` must be `Some` exactly when `policy` is [`PinPolicy::PinningToVersion`].
/// [`PinPolicy::Blocked`] is a reported state, not a requestable action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SetPinRequestDef")]
pub struct SetPinRequest {
    /// Installed package to pin or unpin.
    pub package: PackageRef,
    /// Requested pin action.
    pub policy: PinPolicy,
    /// Target version, required for [`PinPolicy::PinningToVersion`] and forbidden otherwise.
    pub version: Option<Version>,
}

#[derive(Deserialize)]
struct SetPinRequestDef {
    package: PackageRef,
    policy: PinPolicy,
    version: Option<Version>,
}

impl TryFrom<SetPinRequestDef> for SetPinRequest {
    type Error = ProviderError;

    fn try_from(def: SetPinRequestDef) -> Result<Self, Self::Error> {
        let request = Self {
            package: def.package,
            policy: def.policy,
            version: def.version,
        };
        request.validate()?;
        Ok(request)
    }
}

impl SetPinRequest {
    /// Creates a request without a target version.
    pub fn new(package: PackageRef, policy: PinPolicy) -> Self {
        Self {
            package,
            policy,
            version: None,
        }
    }

    /// Sets the target version (builder style); only valid with [`PinPolicy::PinningToVersion`].
    pub fn with_version(mut self, version: Version) -> Self {
        self.version = Some(version);
        self
    }

    /// Validates the package and the `policy`/`version` combination.
    pub fn validate(&self) -> Result<(), ProviderError> {
        self.package.validate()?;
        match self.policy {
            PinPolicy::PinningToVersion => {
                let Some(version) = &self.version else {
                    return Err(ProviderError::invalid_request(
                        "version is required for pin policy `pinning_to_version`",
                    ));
                };
                version.validate()?;
            }
            PinPolicy::Blocked => {
                return Err(ProviderError::invalid_request(
                    "pin policy `blocked` is a reported state and cannot be requested",
                ));
            }
            PinPolicy::Pinning | PinPolicy::Unpinning => {
                if self.version.is_some() {
                    return Err(ProviderError::invalid_request(
                        "version is only allowed for pin policy `pinning_to_version`",
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Search query.
///
/// `text` must be non-empty after trimming, at most 200 characters, without control
/// characters. `limit` must be in `1..=500` ([`crate::MIN_SEARCH_LIMIT`] ..
/// [`crate::MAX_SEARCH_LIMIT`]). `sources = None` searches default sources;
/// `Some(list)` restricts the search to a non-empty list of valid source ids.
/// `exact_id = true` asks the provider to match the package id exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SearchQueryDef")]
pub struct SearchQuery {
    /// Search text (free-form, or a package id when `exact_id` is set).
    pub text: String,
    /// Optional non-empty list of source ids to search in.
    pub sources: Option<Vec<String>>,
    /// Maximum number of hits to return, `1..=500`.
    pub limit: u32,
    /// Treat `text` as an exact package id instead of a substring query.
    pub exact_id: bool,
}

#[derive(Deserialize)]
struct SearchQueryDef {
    text: String,
    sources: Option<Vec<String>>,
    limit: u32,
    exact_id: bool,
}

impl TryFrom<SearchQueryDef> for SearchQuery {
    type Error = ProviderError;

    fn try_from(def: SearchQueryDef) -> Result<Self, Self::Error> {
        let query = Self {
            text: def.text,
            sources: def.sources,
            limit: def.limit,
            exact_id: def.exact_id,
        };
        query.validate()?;
        Ok(query)
    }
}

impl SearchQuery {
    /// Creates a query over all sources with [`crate::DEFAULT_SEARCH_LIMIT`] hits.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            sources: None,
            limit: validate::DEFAULT_SEARCH_LIMIT,
            exact_id: false,
        }
    }

    /// Restricts the query to an explicit list of source ids (builder style).
    pub fn with_sources<I, S>(mut self, sources: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.sources = Some(sources.into_iter().map(Into::into).collect());
        self
    }

    /// Sets the hit limit (builder style); validated by [`SearchQuery::validate`].
    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = limit;
        self
    }

    /// Sets the exact-id flag (builder style).
    pub fn with_exact_id(mut self, exact_id: bool) -> Self {
        self.exact_id = exact_id;
        self
    }

    /// Validates the text, limit and source list.
    pub fn validate(&self) -> Result<(), ProviderError> {
        validate::validate_search_text("search text", &self.text)?;
        if !(validate::MIN_SEARCH_LIMIT..=validate::MAX_SEARCH_LIMIT).contains(&self.limit) {
            return Err(ProviderError::invalid_request(format!(
                "search limit must be between {} and {}, got {}",
                validate::MIN_SEARCH_LIMIT,
                validate::MAX_SEARCH_LIMIT,
                self.limit
            )));
        }
        if let Some(sources) = &self.sources {
            if sources.is_empty() {
                return Err(ProviderError::invalid_request(
                    "search sources, when present, must not be empty (use null for default sources)",
                ));
            }
            for source in sources {
                validate::validate_source("search source", source)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ProviderId;

    fn package() -> PackageRef {
        PackageRef::new(ProviderId::new("winget").unwrap(), "Git.Git").with_source("winget")
    }

    #[test]
    fn install_request_defaults_and_roundtrip() {
        let request = InstallRequest::new(package());
        assert_eq!(request.version, None);
        assert_eq!(request.scope, InstallScope::Any);
        assert_eq!(request.mode, InstallMode::Default);
        assert_eq!(request.install_location, None);
        assert!(!request.accept_package_agreements);
        assert!(!request.skip_dependencies);
        assert!(request.validate().is_ok());

        let full = InstallRequest {
            package: package(),
            version: Some(Version::new("2.47.1")),
            scope: InstallScope::Machine,
            mode: InstallMode::Silent,
            install_location: Some(r"C:\Program Files\Git".into()),
            accept_package_agreements: true,
            skip_dependencies: false,
        };
        assert!(full.validate().is_ok());
        let json = serde_json::to_string(&full).unwrap();
        let back: InstallRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, full);
    }

    #[test]
    fn install_request_validation_rejects_bad_input() {
        let mut request = InstallRequest::new(PackageRef::new(
            ProviderId::new("winget").unwrap(),
            "bad\nid",
        ));
        assert!(matches!(
            request.validate(),
            Err(ProviderError::InvalidRequest(_))
        ));

        request.package = package();
        request.version = Some(Version::new(""));
        assert!(request.validate().is_err());

        request.version = Some(Version::new("1.0\n"));
        assert!(request.validate().is_err());

        request.version = Some(Version::new("1.0.0"));
        request.install_location = Some(String::new());
        assert!(request.validate().is_err());

        let bad_locations = [
            "   ",
            "relative\\dir",
            "C:relative",
            "C:\\Apps\\..\\Windows",
            "C:/Apps/../Windows",
            "/unix/abs/path",
            "\\rooted\\path",
            "C:\\bad\0path",
            "C:\\bad\tpath",
            "C:\\trailing ",
            "\\\\server",
            "\\\\.\\pipe\\x",
            "\\\\\\triple",
        ];
        for location in bad_locations {
            request.install_location = Some(location.to_owned());
            let err = request.validate().unwrap_err();
            assert!(
                matches!(err, ProviderError::InvalidRequest(_)),
                "{location:?}"
            );
        }

        let too_long = format!("C:\\{}", "a".repeat(validate::MAX_INSTALL_LOCATION_LEN + 1));
        request.install_location = Some(too_long);
        assert!(request.validate().is_err());
    }

    #[test]
    fn install_request_accepts_valid_locations() {
        let mut request = InstallRequest::new(package());
        let good_locations = [
            r"C:\Apps\Tool",
            r"D:/Apps/Tool/",
            r"\\server\share\Apps\Tool",
            r"\\?\C:\Long\Path\Tool",
            r"C:\Apps\My Tool (x64)",
            r"C:\Apps\..hidden",
            r"C:\Apps\Tool..",
        ];
        for location in good_locations {
            request.install_location = Some(location.to_owned());
            assert!(request.validate().is_ok(), "{location:?}");
        }
    }

    #[test]
    fn install_request_deserialization_validates() {
        let mut value = serde_json::to_value(InstallRequest::new(package())).unwrap();
        value["install_location"] = serde_json::json!(r"C:\Apps\..\Evil");
        assert!(serde_json::from_value::<InstallRequest>(value).is_err());

        let mut value = serde_json::to_value(InstallRequest::new(package())).unwrap();
        value["package"]["id"] = serde_json::json!("bad\nid");
        assert!(serde_json::from_value::<InstallRequest>(value).is_err());
    }

    #[test]
    fn uninstall_and_upgrade_requests() {
        let uninstall = UninstallRequest::new(package());
        assert_eq!(uninstall.scope, InstallScope::Any);
        assert_eq!(uninstall.mode, InstallMode::Default);
        assert!(uninstall.validate().is_ok());
        let json = serde_json::to_string(&uninstall).unwrap();
        let back: UninstallRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, uninstall);

        let mut bad_uninstall =
            UninstallRequest::new(PackageRef::new(ProviderId::new("winget").unwrap(), ""));
        assert!(bad_uninstall.validate().is_err());
        bad_uninstall.package = package();
        assert!(bad_uninstall.validate().is_ok());

        let upgrade = UpgradeRequest {
            package: package(),
            version: Some(Version::new("2.47.1")),
            scope: InstallScope::User,
            mode: InstallMode::Interactive,
            accept_package_agreements: true,
            skip_dependencies: true,
        };
        assert!(upgrade.validate().is_ok());
        let json = serde_json::to_string(&upgrade).unwrap();
        let back: UpgradeRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, upgrade);

        let mut bad_upgrade = UpgradeRequest::new(package());
        bad_upgrade.version = Some(Version::new(" 2.0"));
        assert!(bad_upgrade.validate().is_err());
        let mut bad_deser = serde_json::to_value(UpgradeRequest::new(package())).unwrap();
        bad_deser["version"] = serde_json::json!("2.0\0");
        assert!(serde_json::from_value::<UpgradeRequest>(bad_deser).is_err());

        let defaults = UpgradeRequest::new(package());
        assert_eq!(defaults.version, None);
        assert_eq!(defaults.scope, InstallScope::Any);
        assert_eq!(defaults.mode, InstallMode::Default);
        assert!(!defaults.accept_package_agreements);
        assert!(!defaults.skip_dependencies);
    }

    #[test]
    fn set_pin_request_validation() {
        let pin = SetPinRequest::new(package(), PinPolicy::Pinning);
        assert!(pin.validate().is_ok());
        let json = serde_json::to_string(&pin).unwrap();
        let back: SetPinRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, pin);

        let unpin = SetPinRequest::new(package(), PinPolicy::Unpinning);
        assert!(unpin.validate().is_ok());

        // PinningToVersion requires a valid version.
        let missing = SetPinRequest::new(package(), PinPolicy::PinningToVersion);
        assert!(matches!(
            missing.validate(),
            Err(ProviderError::InvalidRequest(_))
        ));
        let pinned = SetPinRequest::new(package(), PinPolicy::PinningToVersion)
            .with_version(Version::new("2.47.1"));
        assert!(pinned.validate().is_ok());
        let json = serde_json::to_string(&pinned).unwrap();
        let back: SetPinRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, pinned);
        let bad_version = SetPinRequest::new(package(), PinPolicy::PinningToVersion)
            .with_version(Version::new(""));
        assert!(bad_version.validate().is_err());

        // A version is forbidden for other policies.
        for policy in [PinPolicy::Pinning, PinPolicy::Unpinning] {
            let request = SetPinRequest::new(package(), policy).with_version(Version::new("1.0"));
            assert!(matches!(
                request.validate(),
                Err(ProviderError::InvalidRequest(_))
            ));
        }

        // Blocked is a reported state, not a requestable action.
        let blocked = SetPinRequest::new(package(), PinPolicy::Blocked);
        assert!(matches!(
            blocked.validate(),
            Err(ProviderError::InvalidRequest(_))
        ));
        let mut value = serde_json::to_value(&pin).unwrap();
        value["policy"] = serde_json::json!("blocked");
        assert!(serde_json::from_value::<SetPinRequest>(value).is_err());

        // Invalid package is rejected.
        let bad_package = SetPinRequest::new(
            PackageRef::new(ProviderId::new("winget").unwrap(), ""),
            PinPolicy::Pinning,
        );
        assert!(bad_package.validate().is_err());
    }

    #[test]
    fn search_query_defaults_and_validation() {
        let query = SearchQuery::new("git");
        assert_eq!(query.text, "git");
        assert_eq!(query.sources, None);
        assert_eq!(query.limit, validate::DEFAULT_SEARCH_LIMIT);
        assert!(!query.exact_id);
        assert!(query.validate().is_ok());

        // Limit boundaries.
        assert!(SearchQuery::new("git").with_limit(0).validate().is_err());
        assert!(SearchQuery::new("git").with_limit(1).validate().is_ok());
        assert!(SearchQuery::new("git").with_limit(500).validate().is_ok());
        assert!(SearchQuery::new("git").with_limit(501).validate().is_err());

        // Text rules.
        for bad_text in [
            "",
            "   ",
            "\t\n",
            "git\0",
            "git\nrm",
            "q".repeat(201).as_str(),
        ] {
            let err = SearchQuery::new(bad_text).validate().unwrap_err();
            assert!(
                matches!(err, ProviderError::InvalidRequest(_)),
                "{bad_text:?}"
            );
        }
        assert!(SearchQuery::new("q".repeat(200)).validate().is_ok());
        assert!(SearchQuery::new("  git  ").validate().is_ok());

        // Sources rules.
        assert!(SearchQuery::new("git")
            .with_sources(Vec::<String>::new())
            .validate()
            .is_err());
        assert!(SearchQuery::new("git")
            .with_sources(["winget", "msstore"])
            .validate()
            .is_ok());
        assert!(SearchQuery::new("git")
            .with_sources(["bad source"])
            .validate()
            .is_err());
        assert!(SearchQuery::new("git")
            .with_sources(["src+plus"])
            .validate()
            .is_err());
        assert!(SearchQuery::new("git")
            .with_sources([""])
            .validate()
            .is_err());

        let query = SearchQuery::new("Git.Git")
            .with_sources(["winget"])
            .with_limit(10)
            .with_exact_id(true);
        assert!(query.validate().is_ok());
        let json = serde_json::to_string(&query).unwrap();
        let back: SearchQuery = serde_json::from_str(&json).unwrap();
        assert_eq!(back, query);

        let mut value = serde_json::to_value(SearchQuery::new("git")).unwrap();
        value["limit"] = serde_json::json!(0);
        assert!(serde_json::from_value::<SearchQuery>(value).is_err());
        let mut value = serde_json::to_value(SearchQuery::new("git")).unwrap();
        value["text"] = serde_json::json!("   ");
        assert!(serde_json::from_value::<SearchQuery>(value).is_err());
    }
}
