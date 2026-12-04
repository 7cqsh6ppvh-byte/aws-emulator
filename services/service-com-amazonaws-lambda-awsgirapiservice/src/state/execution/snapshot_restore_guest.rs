// SPDX-License-Identifier: CC0-1.0

//! The SNAPSHOT RUNTIME HOOKS a Python handler registers its SnapStart work through: the
//! `snapshot_restore_py` module this runtime supplies, in Python.
//!
//! AWS Lambda's managed `python3.12`-and-later runtimes ship this module on a function's
//! import path, the way they ship the AWS SDK ([`super::aws_sdk_guest`]), so a handler that
//! has work to do before its environment is snapshotted — closing a connection, clearing a
//! cached credential, reseeding a generator — imports it without shipping a dependency of its
//! own:
//!
//! ```text
//! from snapshot_restore_py import register_before_snapshot, register_after_restore
//! ```
//!
//! The module is a REGISTRY and nothing more: `register_before_snapshot(func, *args, **kwargs)`
//! and `register_after_restore(func, *args, **kwargs)` record a callable together with the
//! arguments it is to be called with and answer that same callable, which is what lets either
//! be written as a decorator on the function it registers, and `get_before_snapshot()` /
//! `get_after_restore()` report what has been registered so far. Nothing in it decides WHEN a
//! hook runs: the phases are the platform's.
//!
//! The BEFORE-SNAPSHOT hooks are run by the call that takes the snapshot — `PublishVersion` on
//! a function whose `SnapStart.ApplyOn` is `PublishedVersions`, which "runs the initialization
//! and every registered before-snapshot hook while taking the snapshot" — through this
//! runtime's own snapshot phase ([`super::bootstrap`]'s `_snapshot`), so a hook that raises
//! fails the version being published ([`super::snap_start_snapshot`]). The AFTER-RESTORE hooks
//! belong to the RESTORE phase of an environment restored from such a snapshot
//! ([`super::runtime_api`]), which no call of this emulator drives yet: they are recorded here
//! and run by the change that implements that phase.

use super::package::PackageModule;

/// The module this runtime puts on a Python handler's import path as the SnapStart runtime
/// hooks it ships.
///
/// Resolved like the AWS SDK's ([`super::aws_sdk_guest::runtime_modules`]): after the
/// deployment package's own entries, so a package shipping its own copy wins.
#[must_use]
pub fn runtime_modules() -> Vec<PackageModule> {
    vec![PackageModule {
        // WHERE it is mounted, which is the name a handler imports it by: the module name plus
        // the suffix a Python source file carries, so the name the snapshot phase looks the
        // registry up under and the name an `import` resolves cannot drift apart.
        path: format!("{MODULE_NAME}.py"),
        source: SNAPSHOT_RESTORE_SOURCE.to_string(),
    }]
}

/// The MODULE NAME a handler imports those hooks from, which is also the name the snapshot
/// phase looks the registry up under ([`super::bootstrap`]).
pub const MODULE_NAME: &str = "snapshot_restore_py";

/// `snapshot_restore_py`: the registry itself.
const SNAPSHOT_RESTORE_SOURCE: &str = r#""""The SnapStart runtime hooks of this execution environment.

Registering a hook records the callable and the arguments it is to be called with; the
platform runs the before-snapshot hooks while it takes the snapshot of an initialized
environment, and the after-restore hooks when it restores one.
"""

__all__ = [
    "register_before_snapshot",
    "register_after_restore",
    "get_before_snapshot",
    "get_after_restore",
]

# What the handler's own module registered, in the order it registered them. They belong to
# the execution environment, so they stand for as long as the imported module does.
_BEFORE_SNAPSHOT = []
_AFTER_RESTORE = []


def register_before_snapshot(func, *args, **kwargs):
    """Register ``func`` to be called with ``args`` and ``kwargs`` before the snapshot.

    Answers ``func`` itself, so the registration can be written as a decorator on the
    function it registers.
    """

    _BEFORE_SNAPSHOT.append((func, args, kwargs))
    return func


def register_after_restore(func, *args, **kwargs):
    """Register ``func`` to be called with ``args`` and ``kwargs`` after a restore.

    Answers ``func`` itself, for the same reason as above.
    """

    _AFTER_RESTORE.append((func, args, kwargs))
    return func


def get_before_snapshot():
    """The before-snapshot hooks registered so far, in registration order."""

    return list(_BEFORE_SNAPSHOT)


def get_after_restore():
    """The after-restore hooks registered so far, in registration order."""

    return list(_AFTER_RESTORE)
"#;

#[cfg(test)]
mod tests {
    use super::{runtime_modules, MODULE_NAME};

    /// The module a handler imports is the one this runtime mounts: the path it is mounted at
    /// is the module name plus the source suffix, so the name the snapshot phase looks the
    /// registry up under and the name an `import` resolves cannot drift apart.
    #[test]
    fn the_registry_is_mounted_under_the_name_a_handler_imports() {
        let mounted = runtime_modules();
        let paths: Vec<&str> = mounted.iter().map(|module| module.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![format!("{MODULE_NAME}.py")],
            "expected the one module this runtime supplies, got {paths:?}"
        );
        // Every entry point the snapshot phase and a handler use is defined in it.
        for name in [
            "def register_before_snapshot",
            "def register_after_restore",
            "def get_before_snapshot",
            "def get_after_restore",
        ] {
            assert!(
                mounted[0].source.contains(name),
                "expected the registry to define {name:?}"
            );
        }
    }
}
