//! Pinned browser benchmark manifest types, validation, and environment probing.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::cgroup::discover_writable_cgroup_parent;

/// Errors raised when reading or validating a browser benchmark manifest.
#[derive(Debug)]
pub enum ManifestError {
    /// Failed to read manifest file from disk.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Failed to parse manifest JSON.
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    /// Structural or policy validation error.
    Validation(String),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "failed to read manifest {}: {source}", path.display())
            }
            Self::Json { path, source } => {
                write!(f, "failed to parse manifest {}: {source}", path.display())
            }
            Self::Validation(msg) => write!(f, "invalid browser manifest: {msg}"),
        }
    }
}

impl Error for ManifestError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            Self::Validation(_) => None,
        }
    }
}

/// Availability status for a baseline engine or agent binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BaselineStatus {
    /// Binary is present and usable on the benchmark host.
    Available,
    /// Binary is not installed or unavailable on the benchmark host.
    Missing,
}

/// Deterministic fixture specification inside a browser benchmark manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureSpec {
    /// Fixture identifier (for example `B01`-`B15`).
    pub id: String,
    /// Short human-readable name.
    pub name: String,
    /// HTTP path served by the local supplier portal.
    pub path: String,
    /// Scenario summary.
    pub description: String,
    /// Independent oracle pass condition.
    pub pass_condition: String,
    /// Evidence level (`engine`, `runtime`, `agent`, or `ecosystem`).
    pub evidence_level: String,
    /// Whether this fixture is enabled in the current milestone.
    pub enabled: bool,
}

/// Baseline browser or agent tooling specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineSpec {
    /// Unique identifier for the baseline.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Executable name searched on `PATH`.
    pub binary: String,
    /// Pinned version or commit string (`unpinned` when missing).
    pub version_pin: String,
    /// Recorded availability status on the reference machine.
    pub status: BaselineStatus,
    /// Licensing, compatibility, or gap notes.
    pub notes: String,
}

/// Trial repetition and resource policy for reproducible browser runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunPolicy {
    /// Number of paired repetitions for local timing runs.
    pub repetitions: usize,
    /// Number of paired repetitions required for release p95 claims.
    pub release_repetitions: usize,
    /// Number of warmup runs excluded from summary statistics.
    pub warmups: usize,
    /// Fixed cgroup v2 `memory.max` cap in MiB.
    pub memory_cap_mib: u64,
    /// Viewport width in CSS pixels.
    pub viewport_width: u32,
    /// Viewport height in CSS pixels.
    pub viewport_height: u32,
    /// Deterministic PRNG seed for fixtures and paired-order shuffling.
    pub seed: u64,
    /// Minimum number of agent seeds per task and condition.
    pub agent_seeds: usize,
}

/// Declared environment metadata recorded alongside benchmark results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentMeta {
    /// Target host description.
    pub host_profile: String,
    /// Memory accounting method (`cgroup-v2+smaps_rollup`).
    pub memory_accounting: String,
    /// GPU mode (`software`, `hardware`, or `none`).
    pub gpu_mode: String,
    /// Sandbox mode (`linux-sandbox` or `fixture-only`).
    pub sandbox_mode: String,
    /// Network isolation mode (`loopback-only`).
    pub network_mode: String,
}

/// Top-level pinned benchmark manifest (`browser/manifest.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserManifest {
    /// Schema version string.
    pub schema_version: String,
    /// Benchmark suite identifier.
    pub suite: String,
    /// Execution and statistical policy.
    pub policy: RunPolicy,
    /// Environment declaration.
    pub environment: EnvironmentMeta,
    /// Deterministic fixture catalog.
    pub fixtures: Vec<FixtureSpec>,
    /// Candidate and baseline browser/tool catalog.
    pub baselines: Vec<BaselineSpec>,
}

impl BrowserManifest {
    /// Loads and validates a manifest JSON file from `path`.
    pub fn load(path: &Path) -> Result<Self, ManifestError> {
        let raw = fs::read_to_string(path).map_err(|source| ManifestError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let manifest: Self = serde_json::from_str(&raw).map_err(|source| ManifestError::Json {
            path: path.to_path_buf(),
            source,
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Checks structural invariants and ensures required `R0` fixtures (`B01`-`B03`) exist.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version.trim().is_empty() {
            return Err(ManifestError::Validation(
                "schema_version must be non-empty".to_owned(),
            ));
        }
        if self.suite.trim().is_empty() {
            return Err(ManifestError::Validation(
                "suite must be non-empty".to_owned(),
            ));
        }
        validate_policy(&self.policy)?;
        let fixture_ids = validate_fixtures(&self.fixtures)?;
        for required in ["B01", "B02", "B03"] {
            if !fixture_ids.contains(required) {
                return Err(ManifestError::Validation(format!(
                    "missing required R0 fixture '{required}'"
                )));
            }
        }
        validate_baselines(&self.baselines)?;
        Ok(())
    }
}

fn validate_policy(policy: &RunPolicy) -> Result<(), ManifestError> {
    if policy.repetitions == 0 {
        return Err(ManifestError::Validation(
            "policy.repetitions must be > 0".to_owned(),
        ));
    }
    if policy.release_repetitions < policy.repetitions {
        return Err(ManifestError::Validation(
            "policy.release_repetitions must be >= policy.repetitions".to_owned(),
        ));
    }
    if policy.memory_cap_mib == 0 {
        return Err(ManifestError::Validation(
            "policy.memory_cap_mib must be > 0".to_owned(),
        ));
    }
    if policy.viewport_width == 0 || policy.viewport_height == 0 {
        return Err(ManifestError::Validation(
            "policy viewport dimensions must be > 0".to_owned(),
        ));
    }
    Ok(())
}

fn validate_fixtures(fixtures: &[FixtureSpec]) -> Result<HashSet<&str>, ManifestError> {
    let mut ids = HashSet::new();
    for f in fixtures {
        if f.id.trim().is_empty() || f.path.trim().is_empty() {
            return Err(ManifestError::Validation(format!(
                "fixture '{}' has empty id or path",
                f.id
            )));
        }
        if !ids.insert(f.id.as_str()) {
            return Err(ManifestError::Validation(format!(
                "duplicate fixture id '{}'",
                f.id
            )));
        }
    }
    Ok(ids)
}

fn validate_baselines(baselines: &[BaselineSpec]) -> Result<(), ManifestError> {
    let mut ids = HashSet::new();
    for b in baselines {
        if b.id.trim().is_empty() || b.binary.trim().is_empty() {
            return Err(ManifestError::Validation(format!(
                "baseline '{}' has empty id or binary",
                b.id
            )));
        }
        if !ids.insert(b.id.as_str()) {
            return Err(ManifestError::Validation(format!(
                "duplicate baseline id '{}'",
                b.id
            )));
        }
    }
    Ok(())
}

/// Live probe result for a single baseline executable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineProbe {
    /// Baseline ID from the manifest.
    pub id: String,
    /// Binary searched on `PATH`.
    pub binary: String,
    /// Status recorded in the manifest.
    pub manifest_status: BaselineStatus,
    /// Actual live availability on this host.
    pub detected_status: BaselineStatus,
    /// Resolved absolute path when found on `PATH`.
    pub resolved_path: Option<PathBuf>,
}

/// Environment readiness report returned by `axp-bench browser probe-env`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvProbeReport {
    /// Whether a writable delegated cgroup v2 parent was discovered.
    pub cgroup_v2_writable: bool,
    /// Discovered writable cgroup v2 parent directory, if any.
    pub cgroup_v2_parent: Option<PathBuf>,
    /// Per-baseline binary availability probes.
    pub baselines: Vec<BaselineProbe>,
}

/// Probes the local host for baseline binaries and cgroup v2 writability.
pub fn probe_environment(manifest: &BrowserManifest) -> EnvProbeReport {
    let cgroup_v2_parent = discover_writable_cgroup_parent();
    let cgroup_v2_writable = cgroup_v2_parent.is_some();
    let baselines = manifest
        .baselines
        .iter()
        .map(|b| {
            let resolved_path = find_on_path(&b.binary);
            let detected_status = if resolved_path.is_some() {
                BaselineStatus::Available
            } else {
                BaselineStatus::Missing
            };
            BaselineProbe {
                id: b.id.clone(),
                binary: b.binary.clone(),
                manifest_status: b.status,
                detected_status,
                resolved_path,
            }
        })
        .collect();

    EnvProbeReport {
        cgroup_v2_writable,
        cgroup_v2_parent,
        baselines,
    }
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        let Ok(meta) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        return Some(candidate);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> BrowserManifest {
        BrowserManifest {
            schema_version: "1.0".to_owned(),
            suite: "axp-browser-r0".to_owned(),
            policy: RunPolicy {
                repetitions: 30,
                release_repetitions: 100,
                warmups: 5,
                memory_cap_mib: 2048,
                viewport_width: 1280,
                viewport_height: 720,
                seed: 42,
                agent_seeds: 5,
            },
            environment: EnvironmentMeta {
                host_profile: "ryzen-9-5900x-32gb".to_owned(),
                memory_accounting: "cgroup-v2+smaps_rollup".to_owned(),
                gpu_mode: "software".to_owned(),
                sandbox_mode: "fixture-only".to_owned(),
                network_mode: "loopback-only".to_owned(),
            },
            fixtures: vec![
                FixtureSpec {
                    id: "B01".to_owned(),
                    name: "catalog".to_owned(),
                    path: "/b01".to_owned(),
                    description: "10,000-row catalog".to_owned(),
                    pass_condition: "exact SKU and price".to_owned(),
                    evidence_level: "engine".to_owned(),
                    enabled: true,
                },
                FixtureSpec {
                    id: "B02".to_owned(),
                    name: "reorder".to_owned(),
                    path: "/b02".to_owned(),
                    description: "duplicate buttons".to_owned(),
                    pass_condition: "target or explicit stale error".to_owned(),
                    evidence_level: "runtime".to_owned(),
                    enabled: true,
                },
                FixtureSpec {
                    id: "B03".to_owned(),
                    name: "ime".to_owned(),
                    path: "/b03".to_owned(),
                    description: "Malay and English form".to_owned(),
                    pass_condition: "exact event order and UTF-8".to_owned(),
                    evidence_level: "engine".to_owned(),
                    enabled: true,
                },
            ],
            baselines: vec![BaselineSpec {
                id: "chrome-headless-shell".to_owned(),
                name: "Chrome Headless Shell".to_owned(),
                binary: "chrome-headless-shell".to_owned(),
                version_pin: "unpinned".to_owned(),
                status: BaselineStatus::Missing,
                notes: "missing on current host".to_owned(),
            }],
        }
    }

    #[test]
    fn manifest_round_trip_and_validate() {
        let m = sample_manifest();
        let json = serde_json::to_string_pretty(&m).unwrap();
        let parsed: BrowserManifest = serde_json::from_str(&json).unwrap();
        parsed.validate().unwrap();
        assert_eq!(parsed, m);
    }

    #[test]
    fn manifest_rejects_missing_required_fixture() {
        let mut m = sample_manifest();
        m.fixtures.retain(|f| f.id != "B03");
        let err = m.validate().unwrap_err();
        assert!(err.to_string().contains("B03"));
    }

    #[test]
    fn manifest_rejects_invalid_policy() {
        let mut m = sample_manifest();
        m.policy.repetitions = 0;
        assert!(m.validate().is_err());
    }

    #[test]
    fn repo_manifest_contains_all_fifteen_fixtures() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("browser/manifest.json");
        let manifest = BrowserManifest::load(&path).unwrap();
        let ids: HashSet<&str> = manifest.fixtures.iter().map(|f| f.id.as_str()).collect();
        for expected in [
            "B01", "B02", "B03", "B04", "B05", "B06", "B07", "B08", "B09", "B10", "B11", "B12",
            "B13", "B14", "B15",
        ] {
            assert!(ids.contains(expected), "missing fixture {expected}");
        }
    }
}
