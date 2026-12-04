// SPDX-License-Identifier: CC0-1.0

//! `DomainStats`: the "usage-specific statistics about the domain" `GetDomain` reports.
//!
//! This is the ONE `DomainStats` type of this crate, so what it declares is what the
//! service counts off its store and puts on the wire.
//!
//! It is declared here rather than beside the operation's other shapes because AWS answers
//! with one counter the published model snapshot does not declare, and that snapshot is
//! kept as shipped (see `smithy-model/LOCAL-ADDITIONS.md`):
//!
//! * `PendingIngestionObjectCount` — recorded in the `simparity-wire-aws-v1` wire fixtures'
//!   `GetDomain` body, at 0 for a domain with nothing queued. The snapshot declares the
//!   four counters beside it and not this one.
//!
//! So the type is generated, like every other modelled shape, from a model file — the small
//! overlay `smithy-model/local-additions.json`, which restates the four members the
//! snapshot declares, with their own target and default, and adds the fifth. Nothing about
//! the wire is hand-written: the member names, the shape id and the default all come from
//! that file.
//!
//! `tests/all/domain_stats_local_member.rs` pins both halves: the counter on the wire, and
//! the overlay against the snapshot's own declaration, which this one must restate in full.
//!
//! Because this module is not rendered from the published snapshot, its `mod` line lives in
//! `src/ops/types_local/mod.rs` rather than in the `@generated` `types/mod.rs` a model
//! update rewrites, and it is re-exported from there into `types`.
#![allow(unused_imports)]

use crate::ops::types::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// The overlay, read again here so cargo knows this module depends on it.
///
/// `smithy_model!` reads that file during macro expansion, and a file a proc macro reads is
/// invisible to cargo's change detection: without this, an edit to the overlay would leave
/// the already-compiled declaration in place. `include_str!` is the read cargo does see.
const _OVERLAY_MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

#[smithy_macros::smithy(shape = "com.amazonaws.customerprofiles#DomainStats")]
#[derive(Debug, Clone, Default)]
pub struct DomainStats {
    pub profile_count: i64,
    pub metering_profile_count: i64,
    pub object_count: i64,
    pub total_size: i64,
    /// The counter the snapshot does not declare: the objects the domain has been handed to
    /// ingest and has not ingested yet. Like the four beside it, a count that is always
    /// reported and 0 when there is nothing to count.
    pub pending_ingestion_object_count: i64,
}
