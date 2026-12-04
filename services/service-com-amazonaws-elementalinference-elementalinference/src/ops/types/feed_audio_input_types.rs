// SPDX-License-Identifier: CC0-1.0

//! The feed shapes that carry the AUDIO INPUT a feed exposes: the output configs that
//! name the input an output reads from, and the read response that reports the input set.
//!
//! These are declared here rather than beside the other feed shapes because AWS answers
//! with two members the published model snapshot does not declare, and that snapshot is
//! kept as shipped (see `smithy-model/LOCAL-ADDITIONS.md`):
//!
//! * `audioInput` on `CroppingConfig`, `ClippingConfig` and `SubtitlingConfig` — the audio
//!   input of the feed that the output reads from, reported on the answer of every
//!   operation that writes the output and on every later read;
//! * `inputs` on `GetFeedResponse` — the input set itself, which those bindings point
//!   into and which the media data plane addresses by position.
//!
//! So each type is generated, like every other modelled shape, from a model file — the
//! small overlay `smithy-model/local-additions.json`, which restates the members the
//! snapshot declares, with their own targets so every enum, length and pattern constraint
//! is captured exactly as the snapshot spells it, and adds the two above. Nothing about
//! the wire is hand-written here: the member names, the shape ids and the constraints all
//! come from that file.
//!
//! `tests/all/feed_audio_binding.rs` pins both halves: the members on the wire, and the
//! snapshot's own member list for each restated shape, which these declarations must
//! cover in full — so a snapshot that ever declares the two members itself, or that moves
//! a member these shapes carry, fails that suite instead of silently diverging.
//!
//! This is also why the `@generated` `shared_types.rs` and `get_feed_types.rs` beside this
//! module declare these shapes no longer: a model refresh renders them there from the
//! snapshot, which declares neither member.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/local-additions.json");

/// The overlay, read again here so cargo knows this module depends on it.
///
/// `smithy_model!` reads that file during macro expansion, and a file a proc macro reads
/// is invisible to cargo's change detection: without this, an edit to the overlay would
/// leave the already-compiled declarations — and the constraints they validate against —
/// in place. `include_str!` is the read cargo does see.
const _OVERLAY_MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

#[smithy_macros::smithy(shape = "com.amazonaws.elementalinference#CroppingConfig")]
#[derive(Debug, Clone, Default)]
pub struct CroppingConfig {
    /// The audio input of the feed that this output reads from. The member the snapshot
    /// does not declare; it names an input of the feed's own input set, so it carries the
    /// same spelling as every other name this service mints.
    pub audio_input: Option<String>,
    pub template_groups: Option<Vec<TemplateGroup>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.elementalinference#ClippingConfig")]
#[derive(Debug, Clone, Default)]
pub struct ClippingConfig {
    /// The audio input of the feed that this output reads from (see
    /// [`CroppingConfig::audio_input`]).
    pub audio_input: Option<String>,
    pub callback_metadata: Option<String>,
    pub data_source_configuration: Option<DataSourceConfiguration>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.elementalinference#SubtitlingConfig")]
#[derive(Debug, Clone, Default)]
pub struct SubtitlingConfig {
    /// The audio input of the feed that this output reads from (see
    /// [`CroppingConfig::audio_input`]).
    pub audio_input: Option<String>,
    pub language: String,
    pub aspect_ratio: Option<AspectRatio>,
    pub dictionary: Option<String>,
    pub profanity_filter: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.elementalinference#GetFeedResponse")]
#[derive(Debug, Clone, Default)]
pub struct GetFeedOutput {
    /// The media inputs the feed exposes. The member the snapshot does not declare; a
    /// READ of the feed is what reports it, which is why no other feed response carries
    /// it.
    pub inputs: Option<FeedInputs>,
    pub arn: String,
    pub name: String,
    pub id: String,
    pub data_endpoints: Vec<String>,
    pub outputs: Vec<GetOutput>,
    pub access_role_arn: Option<String>,
    pub status: String,
    pub association: Option<FeedAssociation>,
    pub tags: Option<std::collections::HashMap<String, String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.elementalinference#FeedInputs")]
#[derive(Debug, Clone, Default)]
pub struct FeedInputs {
    pub audio: Vec<AudioInput>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.elementalinference#AudioInput")]
#[derive(Debug, Clone, Default)]
pub struct AudioInput {
    pub name: String,
}
