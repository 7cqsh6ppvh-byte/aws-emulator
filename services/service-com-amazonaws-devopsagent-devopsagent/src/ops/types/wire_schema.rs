// SPDX-License-Identifier: CC0-1.0

//! The structure of this service that carries a member the checked-in model snapshot does
//! not declare, and the model its schema and codec are generated from.
//!
//! WHY THIS MODULE EXISTS. This service reports who an asset belongs to: `Asset$creator`,
//! the identity that created it, and `Asset$editor`, the identity that last changed it —
//! each an object carrying that identity's `uid` and a `displayName` for the kind of
//! identity it is (`types/attribution_wire.rs` declares that object). The snapshot
//! declares neither member (`smithy_query(query="shape", shape="Asset")` lists `assetId`,
//! `assetType`, `metadata`, `version`, `createdAt` and `updatedAt`, and nothing else), and
//! the recorded responses are the only statement of them.
//!
//! `vendor/smithy-macros` builds a structure's schema and codec from a model: it requires
//! one Rust field per modelled member and refuses a field the model has no member for, so
//! a structure carrying a member the snapshot does not declare cannot be generated from
//! the snapshot at all. It is generated from this crate's own overlay model instead
//! (`smithy-model/local-additions.json`, named by the `smithy_model!` below), which
//! restates `Asset` against the snapshot's own member targets and `@required` markings
//! with the two attribution members added — so there is still one member list, one set of
//! constraint traits, and no hand-written schema, serializer or validator anywhere.
//! `smithy-model/LOCAL-ADDITIONS.md` states what else the overlay holds and why.
//!
//! The declaration lives HERE rather than in `types/shared_types.rs` because that file
//! carries `@generated`: a refresh of the snapshot rewrites it from the snapshot alone, so
//! a member list maintained there is lost on the next refresh — which is what the refresh
//! this module was written for did. This file carries no `@generated` marker, so a refresh
//! neither overwrites nor deletes it.
//!
//! Nothing here decides the FORM a value crosses the wire in: an asset-plane instant is
//! reported as epoch seconds (restJson1's default for a `Timestamp` the model pins no
//! format on) at the resolution `crate::state::to_epoch_seconds` gives it, and a member
//! whose model DOES declare the `date-time` form is corrected at the protocol seam
//! (`crate::service`, through `::service_common::date_time_json`), which is where that
//! correction lives for every service of this class — not here, and not per shape.
//!
//! REMOVE THIS MODULE once the snapshot declares the attribution members: declare `Asset`
//! where the snapshot's own shapes live and delete the overlay.
//! `tests/all/asset_wire_projection.rs` pins what every asset response carries, so it
//! fails if a member stops reaching the wire, and
//! `tests/all/asset_attribution_overlay.rs` fails once the snapshot declares either member
//! itself.

use super::*;

// This crate's overlay model: the one every declaration in this module is generated from.
smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// An asset of an agent space: what it is, the metadata describing it, the revision this
/// projection reports, and the identities it is attributed to.
#[smithy_macros::smithy(shape = "com.amazonaws.devopsagent#Asset")]
#[derive(Debug, Clone)]
pub struct Asset {
    pub asset_id: String,
    pub asset_type: String,
    pub metadata: ::aws_smithy_types::Document,
    pub version: i32,
    pub created_at: ::aws_smithy_types::DateTime,
    pub updated_at: ::aws_smithy_types::DateTime,
    /// The identity that created this asset.
    pub creator: Option<AssetIdentity>,
    /// The identity that last changed this asset, absent while nothing has changed it
    /// since it was created.
    pub editor: Option<AssetIdentity>,
}
