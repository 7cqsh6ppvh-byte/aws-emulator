// SPDX-License-Identifier: CC0-1.0

//! What a manifest's `StartTag` is judged against before an origin endpoint is stored with
//! it: the EXT-X-START time offset against the manifest duration and the segment target
//! duration the SAME write materialises for that endpoint.
//!
//! The sibling of [`super::manifest_filters`] and the same CLASS of rule: the member's own
//! doc states a bound the request alone cannot express, because what it relates is the
//! offset to two values the write itself settles — the manifest's window and the
//! endpoint's segment duration, either submitted or applied by the service. The model
//! names one `ValidationExceptionType` for the failure, which is what a caller branches
//! on. Both writers of an endpoint's manifest set (`CreateOriginEndpoint` and
//! `UpdateOriginEndpoint`) read this one reading, so the two cannot disagree about which
//! start tags an endpoint can be stored with.

use super::*;

/// One `StartTag` a request's manifest set carries, with where the request carried it —
/// the family's list member and the manifest's position in it, which is what a refusal has
/// to name — and the manifest window that manifest was submitted with, if any.
#[derive(Debug, Clone, Copy)]
pub struct SubmittedStartTag<'a> {
    /// The manifest family whose list carried the manifest.
    pub family: ManifestFamily,
    /// The manifest's 0-based position in that list.
    pub index: usize,
    /// The tag the manifest carried.
    pub start_tag: &'a StartTag,
    /// The window the manifest named, or `None` when it named none and the service
    /// therefore applies its own ([`materialized_manifest_window_seconds`]).
    pub submitted_manifest_window_seconds: Option<i32>,
}

impl SubmittedStartTag<'_> {
    /// The member path one member INSIDE this tag is at, as a validation message names it:
    /// the family's request member, the manifest's position (spelled the way
    /// [`element_path`] spells every list element of this service), then the member within
    /// the tag.
    fn member_path(&self, member: &str) -> String {
        format!(
            "{}.startTag.{member}",
            element_path(self.family.member(), self.index)
        )
    }

    /// The manifest duration this tag's offset is judged against: the window the SAME
    /// write materialises for the manifest, whether the request named it or the service
    /// applied its own.
    fn manifest_window_seconds(&self) -> i32 {
        materialized_manifest_window_seconds(self.submitted_manifest_window_seconds)
    }
}

/// Every `StartTag` a request's manifest set carries, in [`ManifestFamily::ALL`] order
/// and, within a family, in the order the request listed the manifests — so a refusal
/// below is a function of the request rather than of which family the service happens to
/// read first.
///
/// Built by mapping over `ALL` itself, exactly as [`submitted_filter_configurations`] and
/// the crate's other readings of a submitted manifest set are, so a family that gains the
/// member in the model is a non-exhaustive `match` here rather than a family whose start
/// tags are silently never judged. Only the two HLS families declare a `StartTag` at all
/// — EXT-X-START is an HLS playlist tag, and neither `CreateDashManifestConfiguration` nor
/// `CreateMssManifestConfiguration` carries the member — so those families contribute no
/// entry, and neither does a manifest that carries no tag.
pub fn submitted_start_tags<'a>(
    hls_manifests: Option<&'a [CreateHlsManifestConfiguration]>,
    low_latency_hls_manifests: Option<&'a [CreateLowLatencyHlsManifestConfiguration]>,
) -> Vec<SubmittedStartTag<'a>> {
    let per_family: [Vec<(Option<&'a StartTag>, Option<i32>)>; ManifestFamily::ALL.len()] =
        ManifestFamily::ALL.map(|family| match family {
            ManifestFamily::Hls => family_start_tags(hls_manifests, |manifest| {
                (
                    manifest.start_tag.as_ref(),
                    manifest.manifest_window_seconds,
                )
            }),
            ManifestFamily::LowLatencyHls => {
                family_start_tags(low_latency_hls_manifests, |manifest| {
                    (
                        manifest.start_tag.as_ref(),
                        manifest.manifest_window_seconds,
                    )
                })
            }
            ManifestFamily::Dash | ManifestFamily::Mss => Vec::new(),
        });
    ManifestFamily::ALL
        .into_iter()
        .zip(per_family)
        .flat_map(|(family, tags)| {
            tags.into_iter()
                .enumerate()
                .filter_map(move |(index, (start_tag, window))| {
                    Some(SubmittedStartTag {
                        family,
                        index,
                        start_tag: start_tag?,
                        submitted_manifest_window_seconds: window,
                    })
                })
        })
        .collect()
}

/// The start tag and the submitted window of each manifest of ONE family, in the order the
/// request listed them.
fn family_start_tags<'a, Manifest>(
    manifests: Option<&'a [Manifest]>,
    read: fn(&'a Manifest) -> (Option<&'a StartTag>, Option<i32>),
) -> Vec<(Option<&'a StartTag>, Option<i32>)> {
    manifests.map_or_else(Vec::new, |manifests| manifests.iter().map(read).collect())
}

/// The `ValidationExceptionType` an EXT-X-START offset the endpoint's manifest duration
/// and segment duration cannot carry is refused with, from the model's
/// `ValidationExceptionType` enum.
pub const VALIDATION_START_TAG_TIME_OFFSET_INVALID: &str = "START_TAG_TIME_OFFSET_INVALID";

/// How many segment durations of headroom the bound keeps between the offset and the edge
/// of the manifest, from `StartTag$TimeOffset`'s own doc: a positive offset stays below
/// "the configured manifest duration minus three times the configured segment target
/// duration", and the absolute value of a negative one stays above "three times the
/// configured segment target duration".
const START_TAG_SEGMENT_MULTIPLE: f64 = 3.0;

/// The first EXT-X-START time offset a request carries that the manifest it is on cannot
/// start at, as the modeled `ValidationException` to answer it with, or `None` when every
/// submitted offset satisfies the bound.
///
/// `TimeOffset` is where a player begins inside the manifest, so an offset has to leave a
/// whole playable manifest behind it: the member's own doc therefore requires a positive
/// offset to be "less than the configured manifest duration minus three times the
/// configured segment target duration", and the absolute value of a negative one — an
/// offset back from the live edge — to be "larger than three times the configured segment
/// target duration" and "smaller than the configured manifest duration", which is why the
/// model names `START_TAG_TIME_OFFSET_INVALID`. Both durations compared against are the
/// ones the SAME write materialises for the endpoint, whether the request named them or
/// the service applied its own ([`materialized_manifest_window_seconds`] per manifest and
/// [`materialized_segment_duration_seconds`] for the endpoint), so an offset is judged
/// against the values the endpoint is actually stored with. A zero offset is neither
/// positive nor negative: it starts the playlist at its first segment, which every
/// manifest can do, so the doc's two halves leave it unconstrained.
pub fn start_tag_time_offset_violation(
    segment_duration_seconds: i32,
    submitted: &[SubmittedStartTag<'_>],
) -> Option<ValidationException> {
    let headroom = START_TAG_SEGMENT_MULTIPLE * f64::from(segment_duration_seconds);
    submitted.iter().find_map(|entry| {
        let offset = f64::from(entry.start_tag.time_offset);
        let window = f64::from(entry.manifest_window_seconds());
        let requirement = if offset > 0.0 {
            (offset >= window - headroom).then_some(
                "Member must have value smaller than the manifest duration minus three \
                 times the segment target duration",
            )
        } else if offset < 0.0 {
            let magnitude = -offset;
            (magnitude <= headroom || magnitude >= window).then_some(
                "Member must have absolute value larger than three times the segment \
                 target duration and smaller than the manifest duration",
            )
        } else {
            None
        }?;
        Some(validation_failed(
            &entry.member_path("timeOffset"),
            &format!("{requirement}. {CHECK_THE_VALUE}"),
            VALIDATION_START_TAG_TIME_OFFSET_INVALID,
        ))
    })
}
