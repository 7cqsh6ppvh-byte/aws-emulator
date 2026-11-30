// SPDX-License-Identifier: CC0-1.0

//! `TargetGrant`: one grant on the log objects a bucket's server access logs are delivered
//! as, as AWS admits it.
//!
//! This is the ONE `TargetGrant` type of this crate — the shape `LoggingEnabled$TargetGrants`
//! reaches through `TargetGrants` — so what it declares bounds both the grants a
//! `PutBucketLogging` may carry and the grants `GetBucketLogging` reports back.
//!
//! The `@generated` marker is absent on purpose, and this file is HAND-WRITTEN at a generated
//! path: the published model snapshot beside it is kept EXACTLY as shipped, and the one
//! member whose admitted values are not the snapshot's — `TargetGrant$Permission`, which the
//! snapshot targets at a three-value logging-permission enum where the service admits every
//! permission of its access control list vocabulary, the log delivery group's `READ_ACP`
//! among them — is declared from the small overlay model
//! `smithy-model/local-additions.json` instead (see `smithy-model/LOCAL-ADDITIONS.md`). The
//! overlay restates this structure against the snapshot's own member names and traits, the
//! `xsi` namespace on the grantee included, so only the permission set is the service's.
//! Nothing about the wire is hand-written: the member names, the shape ids and the
//! constraints all come from a model file.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-s3-amazons3.json");

/// One grant on the delivered logs, declared from the overlay model — the shape whose
/// permission member targets the enum the snapshot declares short (see the module docs).
#[smithy_macros::smithy(
    shape = "com.amazonaws.s3#TargetGrant",
    model = "smithy-model/local-additions.json"
)]
#[derive(Debug, Clone, Default)]
pub struct TargetGrant {
    pub grantee: Option<Grantee>,
    pub permission: Option<String>,
}

/// The values the overlay's `BucketLogsPermission` enum declares, in the form every generated
/// enum value list takes — the permissions a target grant is admitted with and reported back
/// under.
///
/// Written out here because the shape is declared in the overlay rather than in the snapshot,
/// whose own catalogue
/// ([`BUCKET_LOGS_PERMISSION_VALUES`](super::shared_types::BUCKET_LOGS_PERMISSION_VALUES)) is
/// short of what the service admits; it is the access control list vocabulary
/// ([`PERMISSION_VALUES`](super::shared_types::PERMISSION_VALUES)) every grant of this
/// service is judged against ([`crate::state::validate_acl_grants`]).
/// `tests/all/bucket_logging_target_grant_permissions.rs` checks this list against the
/// overlay file itself.
pub const ADMITTED_TARGET_GRANT_PERMISSIONS: &[&str] =
    &["FULL_CONTROL", "READ", "READ_ACP", "WRITE", "WRITE_ACP"];
