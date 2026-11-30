// SPDX-License-Identifier: CC0-1.0

//! `UsageLimit`: the usage-limit object, as AWS carries it.
//!
//! This is the ONE `UsageLimit` type of this crate — the shape the
//! `CreateUsageLimit`, `GetUsageLimit`, `ListUsageLimits`, `UpdateUsageLimit` and
//! `DeleteUsageLimit` responses all reach, and the record
//! [`crate::state::ComAmazonawsRedshiftserverlessRedshiftserverlessState::usage_limits`]
//! stores — so what it declares is what every operation of this service persists and
//! reports.
//!
//! It is declared here rather than beside the other shared shapes because AWS answers with
//! two members the published model snapshot does not declare, and that snapshot is kept as
//! shipped (see `smithy-model/LOCAL-ADDITIONS.md`):
//!
//! * `featureType` — the feature the limit is taken out over, which restates the
//!   `usageType` the limit was created with.
//! * `limitType` — the metered dimension the `amount` is counted in, which follows from
//!   that usage type (see [`crate::state::usage_limit_limit_type`]).
//!
//! So the type is generated, like every other modelled shape, from a model file — the
//! small overlay `smithy-model/local-additions.json`, which restates the seven members the
//! snapshot declares, with their own targets so every enum value set is captured exactly as
//! the snapshot spells it, and adds the two. Nothing about the wire is hand-written: the
//! member names, the shape id and the value sets all come from that file.
//!
//! `tests/all/usage_limit_local_members.rs` pins both halves: the member set on the wire,
//! through every operation that reports a usage limit, and the overlay against the
//! snapshot, shape by shape.
//!
//! This is also why the `@generated` `shared_types.rs` beside this module declares the
//! shape no longer: rendered from the snapshot alone it would drop both members on the next
//! model refresh.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// The overlay, read again here so cargo knows this module depends on it.
///
/// `smithy_model!` reads that file during macro expansion, and a file a proc macro reads is
/// invisible to cargo's change detection: without this, an edit to the overlay would leave
/// the already-compiled declaration — and the value sets it carries — in place.
/// `include_str!` is the read cargo does see.
const _OVERLAY_MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

#[smithy_macros::smithy(shape = "com.amazonaws.redshiftserverless#UsageLimit")]
#[derive(Debug, Clone, Default)]
pub struct UsageLimit {
    pub usage_limit_id: Option<String>,
    pub usage_limit_arn: Option<String>,
    pub resource_arn: Option<String>,
    pub usage_type: Option<String>,
    pub amount: Option<i64>,
    pub period: Option<String>,
    pub breach_action: Option<String>,
    /// The feature being limited, the first member the snapshot does not declare. Drawn
    /// from the same value set as `usageType`, which it restates.
    pub feature_type: Option<String>,
    /// The metered dimension `amount` is counted in, the second member the snapshot does
    /// not declare. An open string: nothing publishes a value set for it, and the two
    /// values this service reports follow from the usage type
    /// ([`crate::state::usage_limit_limit_type`]).
    pub limit_type: Option<String>,
}
