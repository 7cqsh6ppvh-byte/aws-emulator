// SPDX-License-Identifier: CC0-1.0

//! Which Fargate PLATFORM VERSION a task of a given revision could be placed on.
//!
//! The platform versions are published per operating system, so a version is a version OF
//! one of the `OSFamily` values — which makes the pairing a cross-field rule, keyed on the
//! `runtimePlatform` the registration stored rather than on anything the request carries.
//! Read by every operation that pairs a `platformVersion` with a revision: `RunTask`,
//! `CreateService`, `UpdateService` and `CreateTaskSet`.

use super::*;

/// The Fargate platform versions that WERE published and have since been RETIRED, as the
/// `platformVersion` doc's "Fargate platform versions" page keeps them under its
/// deprecation notice: the Linux versions before the current one
/// ([`LATEST_LINUX_PLATFORM_VERSION`]).
///
/// A retired version is not a value that never named a platform — it named one Fargate no
/// longer runs, and no account may place a task on it any more, which is the entitlement
/// `AccessDeniedException` ("You don't have authorization to perform the requested action")
/// is the class for. `1.0.0` is NOT one of them: that string is the Windows platform
/// version Fargate still publishes ([`LATEST_WINDOWS_PLATFORM_VERSION`]).
pub const RETIRED_PLATFORM_VERSIONS: [&str; 3] = ["1.1.0", "1.2.0", "1.3.0"];

/// Whether a request's `platformVersion` names a platform version Fargate has RETIRED
/// ([`RETIRED_PLATFORM_VERSIONS`]).
///
/// Asked BEFORE [`is_unknown_platform_version`], which answers for the other values outside
/// the published list: the two conditions are different — a version that once existed and is
/// gone is refused as the entitlement it is, a value that never named one as the unknown
/// platform it is — so the operations that pair a `platformVersion` with a placement answer
/// them in two different modelled error classes.
pub fn names_retired_platform_version(platform_version: Option<&str>) -> bool {
    requested_platform_version(platform_version)
        .is_some_and(|version| RETIRED_PLATFORM_VERSIONS.contains(&version))
}

/// `AccessDeniedException$message` for a placement that names a retired Fargate platform
/// version: the whole sentence is FIXED text, as the recorded refusal carries it — it states
/// the entitlement the account does not have on the platform it asked for, and names neither
/// the version the request carried nor a version it could use instead.
pub const PLATFORM_ACCESS_DENIED_MESSAGE: &str =
    "You do not have authorization to access the specified platform.";

/// Whether a requested `platformVersion` names no platform the revision's tasks could be
/// placed on, because it is not published for the operating system they run.
///
/// The Fargate platform versions are published PER OPERATING SYSTEM, and the WINDOWS
/// families have exactly one of them ([`LATEST_WINDOWS_PLATFORM_VERSION`]): the Linux
/// versions are not published for Windows containers at all, so a Windows revision paired
/// with one names a platform that does not exist — which is what
/// `PlatformUnknownException` ("The specified platform version doesn't exist.") is
/// modelled for, exactly as a value that was never a version is.
/// [`PLATFORM_VERSION_LATEST`] names no version of either, so it resolves against
/// whichever family the revision declares and always exists.
///
/// The Linux families are NOT held to one version in the same way: Linux has had several
/// published platform versions, and which of them a task may still be placed on is what
/// [`is_unknown_platform_version`] decides, before this check.
///
/// Three string comparisons over values this function only reads: it parses nothing,
/// indexes nothing and allocates nothing, whatever the caller spelled.
pub fn names_no_platform_for_os_family(requested: Option<&str>, os_family: &str) -> bool {
    let Some(requested) = requested else {
        return false;
    };
    requested != PLATFORM_VERSION_LATEST
        && is_windows_os_family(os_family)
        && requested != LATEST_WINDOWS_PLATFORM_VERSION
}

/// The container-agent capabilities the WINDOWS Fargate platform does not provide, by the
/// prefix of the attribute each is published under.
///
/// A Fargate platform version is what a task's infrastructure can do, and the versions are
/// published per operating system: the Windows families have exactly one
/// ([`LATEST_WINDOWS_PLATFORM_VERSION`]), and the features it serves are a SUBSET of the Linux
/// ones — the "Fargate platform versions" page's own Windows considerations, which exclude the
/// FireLens log router from Amazon ECS Windows containers on Fargate. So a Windows placement
/// requiring the log-router capability of either router kind
/// ([`ATTRIBUTE_FIRELENS_PREFIX`], which `FirelensConfiguration$type` completes with `fluentd`
/// or `fluentbit`) asks its platform for something no published Windows version provides.
///
/// Stated as a PREFIX because the capability is published per router kind, so one entry covers
/// every kind the member takes, including a kind a later model adds.
pub const WINDOWS_UNSUPPORTED_CAPABILITY_PREFIXES: [&str; 1] = [ATTRIBUTE_FIRELENS_PREFIX];

/// Whether the Fargate platform a placement asks for cannot serve a capability the revision it
/// runs REQUIRES — `PlatformTaskDefinitionIncompatibilityException`'s own condition: "The
/// specified platform version doesn't satisfy the required capabilities of the task
/// definition."
///
/// The capabilities a revision requires are the ones it reports through
/// `TaskDefinition$requiresAttributes` ([`TaskDefinitionRecord::requires_attributes`]), derived
/// from the features it declares, and which of them a platform provides is decided by the
/// operating system the platform is published for: a Windows placement is refused for a
/// capability [`WINDOWS_UNSUPPORTED_CAPABILITY_PREFIXES`] names, whether it asked for the one
/// published Windows version by name or for [`PLATFORM_VERSION_LATEST`], which resolves to that
/// same version ([`resolved_platform_version`]).
///
/// Asked only of a placement that runs on Fargate at all — the caller decides that
/// ([`places_on_fargate`]) — since a platform version is "only specified for tasks hosted on
/// Fargate" and a container instance publishes its own capabilities.
pub fn platform_withholds_required_capability(
    requested: Option<&str>,
    os_family: &str,
    definition: &TaskDefinitionRecord,
) -> bool {
    // The version a placement names is a version OF the family the revision declares — a
    // value published for no family at all is already refused as the unknown platform it is
    // ([`names_no_platform_for_os_family`], asked before this) — so what decides which
    // capabilities the platform provides is that family, whether the request named the one
    // published Windows version or `LATEST`, which resolves to it.
    if !is_windows_os_family(os_family) || names_no_platform_for_os_family(requested, os_family) {
        return false;
    }
    definition
        .requires_attributes()
        .into_iter()
        .flatten()
        .any(|attribute| {
            WINDOWS_UNSUPPORTED_CAPABILITY_PREFIXES
                .iter()
                .any(|prefix| attribute.name.starts_with(prefix))
        })
}

/// The message a `PlatformTaskDefinitionIncompatibilityException` carries: the FIXED sentence
/// Amazon ECS answers for this condition, naming neither the platform version the request
/// carried nor the capability the revision required.
pub const PLATFORM_CAPABILITIES_UNSUPPORTED_MESSAGE: &str =
    "One or more of the requested capabilities are not supported.";
