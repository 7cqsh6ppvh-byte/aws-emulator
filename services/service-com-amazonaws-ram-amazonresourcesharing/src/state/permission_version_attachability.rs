// SPDX-License-Identifier: CC0-1.0

//! Which version of a managed permission a read reports as attachable.
//!
//! The modelled `PermissionStatus` says what a version is for: `ATTACHABLE` — "this
//! permission or version can be associated with resource shares" — against
//! `UNATTACHABLE` — "this permission or version can't currently be associated with
//! resource shares" (`ResourceSharePermissionDetail$status`). What decides between them
//! for one version is the permission's DEFAULT version: a new version "is automatically
//! set as the default version of the customer managed permission" and from then on "new
//! resource shares automatically use this new default permission", while "existing
//! resource shares continue to use their original permission versions"
//! (`CreatePermissionVersion` and `SetDefaultPermissionVersion`). So the only version a
//! caller may hand to `AssociateResourceSharePermission` is the default one — which is
//! what that operation refuses a non-default version with
//! ([`super::not_default_permission_version_message`]) — and a version the default has
//! moved away from is superseded: it still governs the shares that attached it, and no
//! new share can be associated with it.
//!
//! Reported, never stored on the side: the status a read reports for one version is
//! computed from the permission's `default_version` on every read
//! ([`PermissionRecord::version_attachability`]), so the version a create or a default
//! move made the default is the one version reported attachable, and no later write can
//! leave two versions claiming it.

use super::{PermissionRecord, PermissionVersionRecord};

/// The `PermissionStatus` a version of a live managed permission carries once the
/// permission's default version has moved away from it: "this permission or version
/// can't currently be associated with resource shares"
/// (`ResourceSharePermissionDetail$status`).
pub const PERMISSION_STATUS_UNATTACHABLE: &str = "UNATTACHABLE";

impl PermissionRecord {
    /// Whether `version` is this permission's default version: the one a read that names
    /// no version reports, and the one a resource share may be associated with.
    pub fn is_default_version(&self, version: &PermissionVersionRecord) -> bool {
        version.version == self.default_version
    }

    /// The `PermissionStatus` a read reports for `version` of this permission on the
    /// strength of the default version alone — what [`PermissionRecord::version_status`]
    /// reports for a permission neither a delete nor a deprecation has anything to say
    /// about.
    ///
    /// The default version reports the status its own record carries
    /// ([`PermissionVersionRecord::status`]), and every other version of the permission
    /// is [`PERMISSION_STATUS_UNATTACHABLE`].
    pub fn version_attachability(&self, version: &PermissionVersionRecord) -> String {
        if self.is_default_version(version) {
            version.status.clone()
        } else {
            PERMISSION_STATUS_UNATTACHABLE.to_string()
        }
    }
}
