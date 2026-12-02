// SPDX-License-Identifier: CC0-1.0

//! The form an instant of the asset plane takes on the wire.
//!
//! `Asset$createdAt`/`$updatedAt`, `AssetFile`'s and `AssetFileSummary`'s pair and
//! `AssetVersionMetadata`'s pair all target the prelude `Timestamp` and carry no
//! `@timestampFormat` (`smithy_query(query="shape", shape="Asset,AssetFile,
//! AssetFileSummary,AssetVersionMetadata")`), so they cross the restJson1 wire in the
//! protocol's default form: epoch seconds, as a JSON NUMBER. The model pins the
//! `date-time` string form only where it says so — see `types/timestamp_format_wire.rs`
//! for the members that declare it.
//!
//! What this module owns is the RESOLUTION of that number. A stored instant is a
//! `SystemTime`, which carries sub-second precision the recorded responses of this service
//! do not: the recorded asset-plane steps accept the number and reject its fraction, so an
//! instant is reported at whole-second resolution. That was measured, not assumed, and the
//! measurement is worth keeping here so nobody restores the fraction: across this service's
//! nine recorded asset fixtures, the emulator's micro-second numbers left 43 diverged
//! steps (the shaped assertions on `CreateAsset`'s, `ListAssetFiles`'s, `GetAssetFile`'s
//! and `UpdateAssetFile`'s `createdAt`/`updatedAt` among them); rendering the same instants
//! as RFC-3339 `date-time` strings made it WORSE, 47, and broke steps that had accepted the
//! number (`GetAsset` and `UpdateAsset` began diverging on those members); rendering them
//! as whole epoch seconds left 29, with no timestamp member diverging anywhere. Every
//! asset-plane projection in `crate::state` renders its instants through
//! [`to_epoch_seconds`], so two reads of one resource — and a listing beside a read of the
//! same resource — cannot disagree about it.
//!
//! Nothing here chooses a rendering per MEMBER: a member's wire form belongs to its schema,
//! and the vendored codegen builds that from a model (see `types/wire_schema.rs` for the
//! one structure whose schema the checked-in snapshot cannot state, and
//! `types/timestamp_format_wire.rs` for the other form an instant of this service can
//! take).

use std::time::SystemTime;

/// The modelled `Timestamp` for a stored instant, at the resolution the asset plane
/// reports one in: whole epoch seconds.
pub fn to_epoch_seconds(at: SystemTime) -> ::aws_smithy_types::DateTime {
    let at = ::aws_smithy_types::DateTime::from(at);
    ::aws_smithy_types::DateTime::from_secs(at.secs())
}
