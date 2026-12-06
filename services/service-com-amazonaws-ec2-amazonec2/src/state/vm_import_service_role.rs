// SPDX-License-Identifier: CC0-1.0

//! The VM Import/Export SERVICE ROLE an import or export task runs under, as the operations
//! that take a `RoleName` resolve it.
//!
//! "The name of the role to use when not using the default role, 'vmimport'"
//! (`ImportSnapshotRequest$RoleName`, `ImportImageRequest$RoleName`, and
//! `ExportImageRequest$RoleName`: "the name of the role that grants VM Import/Export
//! permission to export images to your Amazon S3 bucket"). The task reads the caller's disk
//! image out of Amazon S3 — or writes one into it — UNDER that role, so the account has to
//! hold a role of that name that the VM Import/Export service can assume before there is any
//! task to create. A role is IAM's resource, so this keeps no copy of which roles exist and
//! no second trust-policy reading: it ASKS the service that owns roles, over the emulator's
//! in-process callback, through the one reading of that question this workspace has
//! ([`::service_common::iam_role::named_role_is_unassumable`]).
//!
//! NOTHING here opens a socket or leaves the host: the transport is the emulator's own
//! in-process channel into its own services, the same one
//! [`super::acm_certificates`] reads a certificate over.
//!
//! READ ONLY: nothing here writes to IAM, and nothing caches its answer — two calls naming one
//! role ask that service twice, so a role created between them is seen.

use ::smithy_server_runtime::OperationContext;

use super::*;

/// The role a VM Import/Export request that names none runs under: "the default role is named
/// 'vmimport'" (`ExportImageRequest$RoleName`).
pub const VM_IMPORT_DEFAULT_SERVICE_ROLE: &str = "vmimport";

/// The service principal VM Import/Export assumes that role as, which the trust policy of a
/// usable import role names (the `vmie.amazonaws.com` principal AWS documents the service role
/// for VM Import/Export is created for).
pub const VM_IMPORT_SERVICE_PRINCIPAL: &str = "vmie.amazonaws.com";

/// The service role one request runs under: the `RoleName` it names, or
/// [`VM_IMPORT_DEFAULT_SERVICE_ROLE`] when it names none.
///
/// ec2Query carries an omitted member and an empty one identically, and an empty value names
/// no role either way, so both read as "not given" — which is the default role, exactly as a
/// request that left the member out.
pub fn vm_import_service_role(role_name: Option<&str>) -> &str {
    role_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(VM_IMPORT_DEFAULT_SERVICE_ROLE)
}

/// The sentence EC2 refuses a VM Import/Export call whose service role it cannot act under
/// with: the role as the request named it, and the two reasons the one class covers.
pub fn unusable_vm_import_service_role_message(role_name: &str) -> String {
    format!(
        "The service role {role_name} provided does not exist or does not have sufficient \
         permissions."
    )
}

/// Refuse a VM Import/Export call whose service role the account cannot hand the service —
/// `Some` with the refusal, `None` when nothing stands in the way of the task.
///
/// The task ACTS UNDER that role, so a role this account's IAM holds nothing under, or one
/// whose trust policy does not let VM Import/Export assume it, is a role no import or export
/// could ever run under: the call is refused HTTP 400 [`INVALID_PARAMETER`] — the class of a
/// member whose value cannot be honoured given the state of what it names — before anything is
/// created, so the inventory read that follows reports no task.
///
/// NOT refused: any role at all when the ask does not REACH IAM, which is what an emulator
/// with no IAM mounted looks like from here. Nothing is then known about the role, and a
/// refusal has to be grounded in what IAM answered rather than assumed — the same line
/// [`super::unheld_iam_instance_profile`] draws for an instance profile and
/// [`super::volume_key_refusal`] for a volume's encryption key.
///
/// The ONE resolution of this question, shared by every operation of this crate that names a
/// VM Import/Export service role, so two of them cannot admit different roles for one account.
pub async fn unusable_vm_import_service_role<E>(
    ctx: &OperationContext<'_>,
    region: &str,
    role_name: Option<&str>,
) -> Option<Scaffolded<E>> {
    let role = vm_import_service_role(role_name);
    if ::service_common::iam_role::named_role_is_unassumable(
        ctx,
        region,
        role,
        VM_IMPORT_SERVICE_PRINCIPAL,
    )
    .await
    {
        return Some(Scaffolded::service_error(
            INVALID_PARAMETER,
            400,
            unusable_vm_import_service_role_message(role),
        ));
    }
    None
}
