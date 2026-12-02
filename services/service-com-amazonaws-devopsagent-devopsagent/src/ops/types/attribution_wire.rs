// SPDX-License-Identifier: CC0-1.0

//! The attribution an asset carries, and how it crosses the wire.
//!
//! This service reports who an asset belongs to: `Asset$creator`, the identity that
//! created it, and `Asset$editor`, the identity that last changed it — each an object
//! carrying that identity's `uid` and a `displayName` for the kind of identity it is.
//! The checked-in snapshot declares neither member, nor the structure they target
//! (`smithy_query(query="shape", shape="Asset")` lists `assetId`, `assetType`,
//! `metadata`, `version`, `createdAt` and `updatedAt`, and nothing else), and the
//! recorded responses are the only statement of them — so this structure, and the `Asset`
//! that carries it (`types/wire_schema.rs`), are generated from this crate's own overlay
//! model instead of the snapshot: one member list, one set of constraint traits, no
//! hand-written schema, serializer or validator. `smithy-model/LOCAL-ADDITIONS.md` states
//! what the overlay holds and why.
//!
//! This module is HAND-WRITTEN: it carries no `@generated` marker, so a refresh of the
//! snapshot neither overwrites nor deletes it.
//!
//! REMOVE THIS MODULE once the snapshot declares the attribution members: declare
//! `AssetIdentity` where the snapshot's own shapes live and delete the overlay.
//! `tests/all/asset_wire_projection.rs` pins what every asset response carries, so it
//! fails if a member stops reaching the wire, and
//! `tests/all/asset_attribution_overlay.rs` fails once the snapshot declares either member
//! itself.

// This crate's overlay model: the one this module's declaration is generated from.
smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// One identity this service attributes an asset to: the `uid` that names the
/// principal and the `displayName` of the KIND of identity it is.
#[smithy_macros::smithy(shape = "com.amazonaws.devopsagent#AssetIdentity")]
#[derive(Debug, Clone, Default)]
pub struct AssetIdentity {
    pub uid: String,
    pub display_name: String,
}
