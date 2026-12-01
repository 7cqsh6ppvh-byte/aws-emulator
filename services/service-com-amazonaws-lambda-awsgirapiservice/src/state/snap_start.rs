// SPDX-License-Identifier: CC0-1.0

//! Which functions Lambda SnapStart can be applied to, and the refusals for the two
//! configurations that ask for it where it does not hold.
//!
//! # The rule
//!
//! `SnapStart$ApplyOn` set to [`super::SNAP_START_APPLY_ON_PUBLISHED_VERSIONS`] asks Lambda
//! to "create a snapshot of the initialized execution environment when you publish a
//! function version" — which only a MANAGED RUNTIME that carries the snapshot/restore
//! machinery can do. AWS publishes the set as runtime FAMILIES from a minimum version
//! ([`SNAP_START_RUNTIMES`]), so a request applying SnapStart to any other runtime asks for
//! something that runtime cannot do and is refused with the modelled 400, before anything
//! is stored.
//!
//! The second rule is an EXCLUSION: provisioned concurrency keeps initialised environments
//! of a version warm, and SnapStart restores each environment from a snapshot instead, so
//! one version cannot be served both ways. The refusal belongs to the call that would add
//! the second of the two — `PutProvisionedConcurrencyConfig` on a version whose
//! configuration applies SnapStart.
//!
//! Both are properties of a CONFIGURATION rather than of one operation, so every operation
//! that writes one (`CreateFunction`, `UpdateFunctionConfiguration`) asks the same question
//! here instead of each deciding for itself.

/// One runtime FAMILY SnapStart is supported on, from the version it is supported from:
/// the identifier prefix the model's `Runtime` values are built from, and the lowest
/// `(major, minor)` of that family that carries SnapStart.
///
/// Source: AWS's SnapStart documentation, "Supported runtimes" — Java 11 and later, Python
/// 3.12 and later, and .NET 8 and later. A family absent from this table supports SnapStart
/// in no version of it, which is why the table is the whole statement of the rule.
const SNAP_START_RUNTIMES: &[(&str, (u32, u32))] =
    &[("java", (11, 0)), ("python", (3, 12)), ("dotnet", (8, 0))];

/// The `(major, minor)` version `identifier` names inside the runtime family `family`, or
/// `None` when it is not a versioned identifier of that family at all.
///
/// A managed runtime identifier is the family name and then the language version, with an
/// operating-system suffix after it on some of them (`java17.al2023`): the version is the
/// leading numeric part, so a suffix that is no number contributes nothing and
/// `dotnetcore3.1` is not a version of the `dotnet` family at all.
fn family_version(identifier: &str, family: &str) -> Option<(u32, u32)> {
    let mut parts = identifier.strip_prefix(family)?.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts
        .next()
        .and_then(|minor| minor.parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, minor))
}

/// Whether SnapStart can be applied to a function running `runtime`.
///
/// A function with no `Runtime` at all is a container image (`PackageType=Image`), which
/// carries no managed runtime to snapshot, so it supports SnapStart no more than an
/// unsupported family does.
#[must_use]
pub fn runtime_supports_snap_start(runtime: Option<&str>) -> bool {
    let Some(runtime) = runtime else {
        return false;
    };
    SNAP_START_RUNTIMES
        .iter()
        .any(|(family, from)| family_version(runtime, family).is_some_and(|version| version >= *from))
}

/// The refusal a request applying SnapStart to a runtime that does not support it gets.
///
/// The runtime is the one variable part — it is what the caller has to change, and it comes
/// from the request or from the configuration the request leaves alone — and it opens the
/// sentence, as AWS words this refusal.
#[must_use]
pub fn snap_start_unsupported_message(runtime: Option<&str>) -> String {
    format!(
        "{} is not supported for SnapStart enabled functions.",
        runtime.unwrap_or_default()
    )
}

/// The refusal `PutProvisionedConcurrencyConfig` gives for a version whose configuration
/// applies SnapStart.
///
/// Fixed text: the request already names the version, and the two features are exclusive
/// for every version alike. It opens with the lead-in AWS gives this conflict — the
/// operation cannot be performed as things stand — and then states why.
pub const PROVISIONED_CONCURRENCY_WITH_SNAP_START_MESSAGE: &str =
    "The operation cannot be performed at this time. Provisioned Concurrency is not \
     supported for SnapStart enabled functions";

/// Whether `apply_on` — a `SnapStart$ApplyOn` as a configuration holds it — asks for
/// SnapStart at all. The member's other value and its absence both mean no snapshot is
/// taken, so neither is a function SnapStart applies to.
#[must_use]
pub fn applies_snap_start(apply_on: Option<&str>) -> bool {
    apply_on == Some(super::SNAP_START_APPLY_ON_PUBLISHED_VERSIONS)
}

/// Whether an invocation of `executed_version` of a function whose configuration holds the
/// `SnapStart$ApplyOn` `apply_on` runs in an execution environment RESTORED FROM A SNAPSHOT
/// rather than one initialized from the deployment package.
///
/// The member asks Lambda to "create a snapshot of the initialized execution environment when
/// you publish a function version", so what is restored from a snapshot is an environment of a
/// PUBLISHED version: an invocation of the unpublished version initializes its environment
/// however the function is configured, because no snapshot was ever taken of it.
///
/// It is what decides whether the execution environment has a RESTORE PHASE at all, which is
/// the phase the runtime API's restore endpoint belongs to
/// (`super::execution::runtime_api`).
#[must_use]
pub fn restores_from_a_snapshot(apply_on: Option<&str>, executed_version: &str) -> bool {
    applies_snap_start(apply_on) && executed_version != super::VERSION_LATEST
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: SnapStart is supported on the Java 11+, Python 3.12+ and .NET 8+ managed
    /// runtimes and on nothing else.
    ///
    /// The rows span what the rule generalises over: each supported family at its own
    /// minimum and above it, the release just below each minimum, an identifier carrying an
    /// operating-system suffix, a family the table does not name, an OS-only runtime and a
    /// function with no runtime at all.
    #[test]
    fn snap_start_is_supported_exactly_on_the_published_runtime_families() {
        let rows: &[(Option<&str>, bool)] = &[
            (Some("java11"), true),
            (Some("java11.al2023"), true),
            (Some("java17"), true),
            (Some("java21"), true),
            (Some("java25"), true),
            (Some("java8.al2"), false),
            (Some("python3.12"), true),
            (Some("python3.13"), true),
            (Some("python3.11"), false),
            (Some("python2.7"), false),
            (Some("dotnet8"), true),
            (Some("dotnet10"), true),
            (Some("dotnet6"), false),
            (Some("dotnetcore3.1"), false),
            (Some("nodejs22.x"), false),
            (Some("ruby3.4"), false),
            (Some("provided.al2023"), false),
            (Some("go1.x"), false),
            (None, false),
        ];
        for (runtime, supported) in rows {
            let answered = runtime_supports_snap_start(*runtime);
            assert_eq!(
                answered, *supported,
                "case {runtime:?}: expected supported {supported}, got {answered}"
            );
        }
    }

    /// Only the value that asks for a snapshot is a configuration SnapStart applies to.
    #[test]
    fn only_published_versions_applies_snap_start() {
        let rows: &[(Option<&str>, bool)] = &[
            (Some(super::super::SNAP_START_APPLY_ON_PUBLISHED_VERSIONS), true),
            (Some(super::super::SNAP_START_APPLY_ON_NONE), false),
            (None, false),
        ];
        for (apply_on, applies) in rows {
            let answered = applies_snap_start(*apply_on);
            assert_eq!(
                answered, *applies,
                "case {apply_on:?}: expected applies {applies}, got {answered}"
            );
        }
    }

    /// RULE: the environment an invocation runs in is restored from a snapshot exactly when
    /// the configuration applies SnapStart AND the version executed is a published one — the
    /// snapshot is taken when a version is published, so the unpublished version has none.
    ///
    /// The rows span what the rule generalises over: each `ApplyOn` value and its absence,
    /// against the unpublished version and published versions of more than one number.
    #[test]
    fn only_a_published_version_of_a_snap_start_function_is_restored_from_a_snapshot() {
        // (the ApplyOn the configuration holds, the version executed, restored from a snapshot)
        let rows: &[(Option<&str>, &str, bool)] = &[
            (
                Some(super::super::SNAP_START_APPLY_ON_PUBLISHED_VERSIONS),
                "1",
                true,
            ),
            (
                Some(super::super::SNAP_START_APPLY_ON_PUBLISHED_VERSIONS),
                "42",
                true,
            ),
            (
                Some(super::super::SNAP_START_APPLY_ON_PUBLISHED_VERSIONS),
                super::super::VERSION_LATEST,
                false,
            ),
            (Some(super::super::SNAP_START_APPLY_ON_NONE), "1", false),
            (None, "1", false),
            (None, super::super::VERSION_LATEST, false),
        ];
        for (apply_on, executed_version, restored) in rows {
            let answered = restores_from_a_snapshot(*apply_on, executed_version);
            assert_eq!(
                answered, *restored,
                "case {apply_on:?} at {executed_version:?}: expected restored {restored}, got \
                 {answered}"
            );
        }
    }
}
