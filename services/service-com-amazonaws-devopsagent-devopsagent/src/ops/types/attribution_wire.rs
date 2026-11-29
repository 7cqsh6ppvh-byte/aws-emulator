// SPDX-License-Identifier: CC0-1.0

//! The attribution an asset carries, and how it crosses the wire.
//!
//! This service reports who an asset belongs to: `Asset$creator`, the identity that
//! created it, and `Asset$editor`, the identity that last changed it — each an object
//! carrying that identity's `uid` and a `displayName` for the kind of identity it is.
//! The checked-in model declares neither member, nor the structure they target
//! (`smithy_query(query="shape", shape="Asset")` lists `assetId`, `assetType`,
//! `metadata`, `version`, `createdAt` and `updatedAt`, and nothing else), and the
//! recorded responses are the only statement of them — so that structure is declared
//! here, with its schema and codec written out by [`devops_schema_and_codec!`] rather
//! than derived (`types/wire_schema.rs` states why the derive cannot carry it).
//!
//! REMOVE THIS MODULE once the model declares the attribution members: put
//! `#[smithy_macros::smithy(shape = ...)]` back on the structures that carry them and
//! declare this shape where the model's own shapes live. `tests/all/asset_wire_projection.rs`
//! pins what every asset response carries, so it fails if a member stops reaching the wire.

/// One identity this service attributes an asset to: the `uid` that names the
/// principal and the `displayName` of the KIND of identity it is.
#[derive(Debug, Clone, Default)]
pub struct AssetIdentity {
    pub uid: String,
    pub display_name: String,
}

devops_schema_and_codec!(
    AssetIdentity,
    ASSET_IDENTITY_SCHEMA,
    "com.amazonaws.devopsagent#AssetIdentity",
    "com.amazonaws.devopsagent",
    "AssetIdentity",
    (M_UID, uid, "uid", 0, req, string),
    (M_DISPLAY_NAME, display_name, "displayName", 1, req, string),
);
