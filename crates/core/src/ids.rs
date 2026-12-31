//! Identifiers, package references and opaque version/timestamp newtypes.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::ProviderError;
use crate::validate;

/// UTC timestamp, serialized as an RFC 3339 string (for example `2026-12-31T10:15:30Z`).
pub type Timestamp = DateTime<Utc>;

/// Identifier of a package provider (for example `winget` or `fake`).
///
/// A newtype over `String` that is always valid: non-empty, at most 256 characters,
/// ASCII letters/digits and `. _ - +`. Validation runs on construction (`new`,
/// `FromStr`, `TryFrom`) and on deserialization.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProviderId(String);

impl ProviderId {
    /// Validates and wraps a provider identifier.
    pub fn new(id: impl Into<String>) -> Result<Self, ProviderError> {
        let id = id.into();
        validate::validate_provider_id("provider id", &id)?;
        Ok(Self(id))
    }

    /// Borrows the identifier as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ProviderId {
    type Err = ProviderError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for ProviderId {
    type Error = ProviderError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for ProviderId {
    type Error = ProviderError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ProviderId> for String {
    fn from(id: ProviderId) -> Self {
        id.0
    }
}

impl AsRef<str> for ProviderId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Reference to a package within a provider.
///
/// `id` is the provider-specific package identifier. Catalog ids look like
/// `Publisher.Package`, but winget's installed catalog also reports ARP/MSIX ids for
/// packages that are not correlated with a remote source (`ARP\Machine\X64\App Name_is1`,
/// `ARP\Machine\X64\{GUID}`, `MSIX\...`). Therefore `id` accepts any printable Unicode
/// scalar value, including inner spaces, `\`, braces and non-ASCII letters; it must be
/// non-empty, at most 256 characters, have no leading/trailing whitespace and contain no
/// control characters. Ids are opaque values passed verbatim to provider APIs (COM calls
/// or CLI argument vectors, never a shell or a file path), so no narrower charset is needed.
///
/// `provider` is a strict ASCII provider identifier (ASCII letters, digits and `. _ - +`),
/// and `source` optionally pins a source identifier (winget: `winget`, `msstore`, or a
/// custom source; ASCII letters, digits and `. _ -`). All rules are checked by
/// [`PackageRef::validate`] and on deserialization, so an invalid `PackageRef` cannot enter
/// the runtime from JSON.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "PackageRefDef")]
pub struct PackageRef {
    /// Provider that owns the package.
    pub provider: ProviderId,
    /// Provider-specific package identifier.
    pub id: String,
    /// Optional source identifier used to disambiguate the package.
    pub source: Option<String>,
}

#[derive(Deserialize)]
struct PackageRefDef {
    provider: ProviderId,
    id: String,
    source: Option<String>,
}

impl TryFrom<PackageRefDef> for PackageRef {
    type Error = ProviderError;

    fn try_from(def: PackageRefDef) -> Result<Self, Self::Error> {
        let package = Self {
            provider: def.provider,
            id: def.id,
            source: def.source,
        };
        package.validate()?;
        Ok(package)
    }
}

impl PackageRef {
    /// Creates a reference without an explicit source.
    ///
    /// The arguments are validated by [`PackageRef::validate`] (or automatically when the
    /// value is deserialized); call it before sending a request to a provider.
    pub fn new(provider: ProviderId, id: impl Into<String>) -> Self {
        Self {
            provider,
            id: id.into(),
            source: None,
        }
    }

    /// Sets the source identifier (builder style).
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Checks the package id and (if present) the source identifier.
    pub fn validate(&self) -> Result<(), ProviderError> {
        validate::validate_package_id("package id", &self.id)?;
        if let Some(source) = &self.source {
            validate::validate_source("package source", source)?;
        }
        Ok(())
    }
}

impl fmt::Display for PackageRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.source {
            Some(source) => write!(f, "{}:{}@{}", self.provider, self.id, source),
            None => write!(f, "{}:{}", self.provider, self.id),
        }
    }
}

/// Opaque version string. **Not semver.**
///
/// Versions are stored verbatim (no trimming, normalization or parsing) and compare only
/// for exact equality. Ordering (`Ord`/`PartialOrd`) is intentionally not implemented:
/// lexicographic order would be misleading (`"1.9" > "1.10"`), and only the provider can
/// tell which version is newer. `Hash` is implemented so versions can be used as map keys.
///
/// `Version` itself is permissive; user-supplied target versions in requests are checked
/// with [`Version::validate`] (non-empty, no control characters, no leading/trailing
/// whitespace, at most 128 characters).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Version(pub String);

impl Version {
    /// Wraps a version string without modification.
    pub fn new(version: impl Into<String>) -> Self {
        Self(version.into())
    }

    /// Borrows the version string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Validates a version intended as a request target.
    pub fn validate(&self) -> Result<(), ProviderError> {
        validate::validate_version("version", &self.0)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for Version {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for Version {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl AsRef<str> for Version {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Identifier of a job. Runtime creates UUID v7 values; serialized as a hyphenated UUID string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(pub Uuid);

impl JobId {
    /// Generates a new time-ordered UUID v7 job id.
    pub fn new_v7() -> Self {
        Self(Uuid::now_v7())
    }

    /// Wraps an existing UUID.
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Returns the underlying UUID.
    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl FromStr for JobId {
    type Err = uuid::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(Uuid::from_str(s)?))
    }
}

impl From<Uuid> for JobId {
    fn from(uuid: Uuid) -> Self {
        Self(uuid)
    }
}

impl From<JobId> for Uuid {
    fn from(id: JobId) -> Self {
        id.0
    }
}

/// Identifier of a batch of jobs (for example "upgrade all"). UUID v7 in runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BatchId(pub Uuid);

impl BatchId {
    /// Generates a new time-ordered UUID v7 batch id.
    pub fn new_v7() -> Self {
        Self(Uuid::now_v7())
    }

    /// Wraps an existing UUID.
    pub fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Returns the underlying UUID.
    pub fn as_uuid(&self) -> Uuid {
        self.0
    }
}

impl fmt::Display for BatchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl FromStr for BatchId {
    type Err = uuid::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self(Uuid::from_str(s)?))
    }
}

impl From<Uuid> for BatchId {
    fn from(uuid: Uuid) -> Self {
        Self(uuid)
    }
}

impl From<BatchId> for Uuid {
    fn from(id: BatchId) -> Self {
        id.0
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn provider() -> ProviderId {
        ProviderId::new("winget").unwrap()
    }

    #[test]
    fn provider_id_accepts_valid_values() {
        for raw in ["winget", "fake", "winget-cli_2.0+x", "a"] {
            let id = ProviderId::new(raw).unwrap();
            assert_eq!(id.as_str(), raw);
            assert_eq!(id.to_string(), raw);
            assert_eq!(raw.parse::<ProviderId>().unwrap(), id);
            assert_eq!(ProviderId::try_from(raw.to_owned()).unwrap(), id);
            let json = serde_json::to_string(&id).unwrap();
            assert_eq!(json, format!("\"{raw}\""));
            let back: ProviderId = serde_json::from_str(&json).unwrap();
            assert_eq!(back, id);
        }
    }

    #[test]
    fn provider_id_rejects_invalid_values() {
        let too_long = "a".repeat(validate::MAX_ID_LEN + 1);
        for raw in [
            "",
            "has space",
            "slash/id",
            "colon:id",
            "ünicode",
            too_long.as_str(),
        ] {
            let err = ProviderId::new(raw).unwrap_err();
            assert!(matches!(err, ProviderError::InvalidRequest(_)), "{raw:?}");
            assert_eq!(err.code(), "invalid_request");
            // Deserialization enforces the same invariant.
            let json = serde_json::to_string(raw).unwrap();
            assert!(
                serde_json::from_str::<ProviderId>(&json).is_err(),
                "{raw:?}"
            );
        }
        // Exactly at the limit is allowed.
        let max = "a".repeat(validate::MAX_ID_LEN);
        assert!(ProviderId::new(max).is_ok());
    }

    #[test]
    fn package_ref_validation() {
        let ok = PackageRef::new(provider(), "Git.Git").with_source("winget");
        assert!(ok.validate().is_ok());
        assert!(PackageRef::new(provider(), "Microsoft.VisualStudioCode")
            .validate()
            .is_ok());
        assert!(PackageRef::new(provider(), "Vendor.App+Plugin_1-x.y")
            .validate()
            .is_ok());

        // ARP/MSIX-style ids reported by winget's installed catalog (spaces, backslashes,
        // braces, inner punctuation, non-ASCII letters) are valid package ids.
        let arp_ids = [
            r"ARP\Machine\X64\FabFilter Micro_is1",
            r"ARP\Machine\X64\{0761FE6F-51D5-4FD8-8962-0B6FBAE5E5F8}",
            r"ARP\Machine\X64\{22221111-1111-1111-1111-111111111111}.sdb",
            r"ARP\Machine\X64\Программа «Ёлка» 2_is1",
            r#"ARP\Machine\X64\App "Quoted" (x64) & Co_is1"#,
            r"MSIX\Microsoft.WinAppRuntime.DDLM.7000.785.2325.0-x6_7000.785.2325.0_x64__8wekyb3d8bbwe",
            "bad id",
            "📦 package",
        ];
        for id in arp_ids {
            let package = PackageRef::new(provider(), id);
            assert!(package.validate().is_ok(), "{id:?}");
            assert_eq!(package.id, id, "id must be stored verbatim");
        }
        // Exactly at the limit is allowed.
        let max = PackageRef::new(provider(), "я".repeat(validate::MAX_ID_LEN));
        assert!(max.validate().is_ok());

        let bad_ids = [
            "",
            " ",
            "   ",
            " leading",
            "trailing ",
            " leading and trailing ",
            "bad\nid",
            "bad\rid",
            "bad\tid",
            "bad\0id",
            "bad\u{1f}id",
            "bad\u{7f}id",
            "bad\u{85}id",
        ];
        for id in bad_ids {
            let package = PackageRef::new(provider(), id);
            let err = package.validate().unwrap_err();
            assert!(matches!(err, ProviderError::InvalidRequest(_)), "{id:?}");
        }
        let too_long = PackageRef::new(provider(), "a".repeat(validate::MAX_ID_LEN + 1));
        assert!(too_long.validate().is_err());
        let too_long_unicode = PackageRef::new(provider(), "я".repeat(validate::MAX_ID_LEN + 1));
        assert!(too_long_unicode.validate().is_err());

        // The provider is strict ASCII; a valid ARP id does not relax it.
        assert!(ProviderId::new("bad provider").is_err());
        assert!(ProviderId::new(r"ARP\Machine").is_err());

        // Source identifiers keep the strict ASCII rule even for ARP-style package ids.
        let bad_sources = [
            "",
            " ",
            "bad source",
            " leading",
            "trailing ",
            "src+plus",
            "src/slash",
            r"src\backslash",
            "src{brace}",
            "источник",
            "src\nid",
        ];
        for source in bad_sources {
            let package =
                PackageRef::new(provider(), r"ARP\Machine\X64\App Name_is1").with_source(source);
            let err = package.validate().unwrap_err();
            assert!(
                matches!(err, ProviderError::InvalidRequest(_)),
                "{source:?}"
            );
        }
        let long_source = PackageRef::new(provider(), "Git.Git")
            .with_source("s".repeat(validate::MAX_SOURCE_LEN + 1));
        assert!(long_source.validate().is_err());
    }

    #[test]
    fn package_ref_serde_roundtrip_and_validation() {
        let package = PackageRef::new(provider(), "Git.Git").with_source("winget");
        let json = serde_json::to_value(&package).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"provider": "winget", "id": "Git.Git", "source": "winget"})
        );
        let back: PackageRef = serde_json::from_value(json).unwrap();
        assert_eq!(back, package);

        let without_source = PackageRef::new(provider(), "Git.Git");
        let json = serde_json::to_value(&without_source).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"provider": "winget", "id": "Git.Git", "source": null})
        );
        let back: PackageRef = serde_json::from_value(json).unwrap();
        assert_eq!(back, without_source);

        // ARP-style ids with spaces, backslashes, braces and Cyrillic survive serde.
        let arp = PackageRef::new(provider(), r"ARP\Machine\X64\Приложение 2_is1");
        let json = serde_json::to_value(&arp).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "provider": "winget",
                "id": r"ARP\Machine\X64\Приложение 2_is1",
                "source": null
            })
        );
        let back: PackageRef = serde_json::from_value(json).unwrap();
        assert_eq!(back, arp);
        let guid_arp = PackageRef::new(
            provider(),
            r"ARP\Machine\X64\{0761FE6F-51D5-4FD8-8962-0B6FBAE5E5F8}",
        );
        let back: PackageRef =
            serde_json::from_value(serde_json::to_value(&guid_arp).unwrap()).unwrap();
        assert_eq!(back, guid_arp);

        // Invalid ids/sources are rejected at deserialization time.
        let invalid = serde_json::json!({"provider": "winget", "id": "bad\nid", "source": null});
        assert!(serde_json::from_value::<PackageRef>(invalid).is_err());
        let invalid_leading =
            serde_json::json!({"provider": "winget", "id": " leading", "source": null});
        assert!(serde_json::from_value::<PackageRef>(invalid_leading).is_err());
        let invalid_control =
            serde_json::json!({"provider": "winget", "id": "bad\u{0}id", "source": null});
        assert!(serde_json::from_value::<PackageRef>(invalid_control).is_err());
        let invalid_source =
            serde_json::json!({"provider": "winget", "id": "Git.Git", "source": "bad source"});
        assert!(serde_json::from_value::<PackageRef>(invalid_source).is_err());
        let invalid_arp_source = serde_json::json!({
            "provider": "winget",
            "id": r"ARP\Machine\X64\App Name_is1",
            "source": "bad source"
        });
        assert!(serde_json::from_value::<PackageRef>(invalid_arp_source).is_err());
    }

    #[test]
    fn package_ref_hash_and_eq() {
        let a = PackageRef::new(provider(), "Git.Git").with_source("winget");
        let b = PackageRef::new(provider(), "Git.Git").with_source("winget");
        let c = PackageRef::new(provider(), "Git.Git");
        let mut set = HashSet::new();
        set.insert(a.clone());
        set.insert(b);
        set.insert(c);
        assert_eq!(set.len(), 2);
        assert_eq!(a.to_string(), "winget:Git.Git@winget");
        assert_eq!(
            PackageRef::new(provider(), "Git.Git").to_string(),
            "winget:Git.Git"
        );
    }

    #[test]
    fn version_is_an_opaque_string() {
        let a = Version::from("1.10");
        let b = Version::new(String::from("1.9"));
        let c = Version::new("1.10.0");
        // Exact equality only; no normalization and no ordering.
        assert_eq!(a, Version::from("1.10"));
        assert_ne!(a, c);
        assert_eq!(a.to_string(), "1.10");
        assert_eq!(b.as_str(), "1.9");
        assert_eq!(a.as_ref(), "1.10");

        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(json, "\"1.10\"");
        let back: Version = serde_json::from_str(&json).unwrap();
        assert_eq!(back, a);

        // Version validation (used for requested target versions).
        assert!(Version::new("1.2.3-beta+build.5").validate().is_ok());
        for bad in ["", " 1.2", "1.2 ", "1.2\n", "1.2\0", "1.2\u{7f}"] {
            let err = Version::new(bad).validate().unwrap_err();
            assert!(matches!(err, ProviderError::InvalidRequest(_)), "{bad:?}");
        }
        assert!(Version::new("1".repeat(validate::MAX_VERSION_LEN + 1))
            .validate()
            .is_err());
        assert!(Version::new("1".repeat(validate::MAX_VERSION_LEN))
            .validate()
            .is_ok());
    }

    #[test]
    fn job_and_batch_ids_are_uuid_v7_and_serde_transparent() {
        let job = JobId::new_v7();
        assert_eq!(job.as_uuid().get_version_num(), 7);
        assert_eq!(job.0.get_version_num(), 7);
        let json = serde_json::to_string(&job).unwrap();
        assert_eq!(json, format!("\"{job}\""));
        let back: JobId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, job);
        let parsed: JobId = job.to_string().parse().unwrap();
        assert_eq!(parsed, job);
        assert_eq!(Uuid::from(job), job.0);

        let batch = BatchId::new_v7();
        assert_eq!(batch.as_uuid().get_version_num(), 7);
        let json = serde_json::to_string(&batch).unwrap();
        let back: BatchId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, batch);
        let parsed: BatchId = batch.to_string().parse().unwrap();
        assert_eq!(parsed, batch);
        assert_eq!(BatchId::from(batch.as_uuid()), batch);
        assert_eq!(Uuid::from(batch), batch.0);

        // Distinct calls produce distinct ids.
        let first = JobId::new_v7();
        let second = JobId::new_v7();
        assert_ne!(first, second);
    }

    #[test]
    fn timestamp_serializes_as_utc_rfc3339() {
        use chrono::TimeZone;

        let ts: Timestamp = Utc.with_ymd_and_hms(2026, 12, 31, 10, 15, 30).unwrap();
        let json = serde_json::to_string(&ts).unwrap();
        assert_eq!(json, "\"2026-12-31T10:15:30Z\"");
        let back: Timestamp = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ts);
    }
}
