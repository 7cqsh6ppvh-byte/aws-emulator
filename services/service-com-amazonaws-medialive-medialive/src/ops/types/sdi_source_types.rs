// SPDX-License-Identifier: CC0-1.0

//! `SdiSource`: one SDI source of this account, as AWS reports it.
//!
//! This is the ONE `SdiSource` type of this crate — the shape `CreateSdiSource`,
//! `DescribeSdiSource`, `UpdateSdiSource` and `DeleteSdiSource` all answer with —
//! so what it declares is what every operation of this service reports.
//!
//! It is declared here rather than beside the other shared shapes because AWS
//! answers with one member the published model snapshot does not declare, and
//! that snapshot is kept as shipped (see `smithy-model/LOCAL-ADDITIONS.md`):
//!
//! * `Tags` — the source's tag set, which the recorded `CreateSdiSource` body of
//!   the `simparity-wire-aws-v1` wire fixtures carries as `sdiSource.tags` (the
//!   empty map for a source created with no tags). The snapshot declares seven
//!   members and no `Tags` among them.
//!
//! So the type is generated, like every other modelled shape, from a model file —
//! the small overlay `smithy-model/local-additions.json`, which restates the
//! seven members the snapshot declares, with their own targets so every enum and
//! list constraint is captured exactly as the snapshot spells it, and adds the
//! eighth. Nothing about the wire is hand-written: the member names, their
//! `jsonName`s, the shape id and the constraints all come from that file.
//!
//! `tests/all/sdi_source_tags_and_statuses.rs` pins the member on the wire and
//! that the overlay restates the snapshot's own member list in full.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// The overlay, read again here so cargo knows this module depends on it.
///
/// `smithy_model!` reads that file during macro expansion, and a file a proc macro reads is
/// invisible to cargo's change detection: without this, an edit to the overlay would leave
/// the already-compiled declaration — and the value sets it validates against — in place.
/// `include_str!` is the read cargo does see.
const _OVERLAY_MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

#[smithy_macros::smithy(shape = "com.amazonaws.medialive#SdiSource")]
#[derive(Debug, Clone, Default)]
pub struct SdiSource {
    pub arn: Option<String>,
    pub id: Option<String>,
    pub inputs: Option<Vec<String>>,
    pub mode: Option<String>,
    pub name: Option<String>,
    pub state: Option<String>,
    /// The member the snapshot does not declare: the tag set the source carries,
    /// always reported as a map — the empty map for a source carrying none.
    pub tags: Option<std::collections::HashMap<String, String>>,
    pub r#type: Option<String>,
}
