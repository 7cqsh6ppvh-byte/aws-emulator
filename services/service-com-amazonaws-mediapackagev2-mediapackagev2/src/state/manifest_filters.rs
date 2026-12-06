// SPDX-License-Identifier: CC0-1.0

//! What a manifest's `FilterConfiguration` is judged against before an origin endpoint is
//! stored with it: the pinned multiview combination against the parent channel's own
//! multiview configuration, and the egress time delay against the endpoint's startover
//! window.
//!
//! Split out of [`super`] so the module root keeps the store and this file holds the one
//! reading of a submitted filter block. Every rule here is about the block's RELATIONSHIP
//! to a resource the request does not carry — the parent channel, and the endpoint's own
//! materialised window — which is why none of them can be a model constraint, and the
//! model names one `ValidationExceptionType` per failure. Both writers of an endpoint's
//! manifest set (`CreateOriginEndpoint` and `UpdateOriginEndpoint`) read them, so the two
//! cannot disagree about which filter configurations an endpoint can be stored with — and
//! the writer of the OTHER half of the multiview relationship (`UpdateChannel`, which
//! replaces the parent channel's offer) reads the same verdict against the endpoints
//! already stored ([`stored_pin_outside_multiview_offer`]), so neither side can leave the
//! store holding a pin the other would refuse.

use super::*;

/// One `FilterConfiguration` a request's manifest set carries, with where the request
/// carried it — the family's list member and the manifest's position in it, which is what
/// a refusal has to name.
#[derive(Debug, Clone, Copy)]
pub struct SubmittedFilterConfiguration<'a> {
    /// The manifest family whose list carried the manifest.
    pub family: ManifestFamily,
    /// The manifest's 0-based position in that list.
    pub index: usize,
    /// The block the manifest carried.
    pub filter: &'a FilterConfiguration,
}

impl SubmittedFilterConfiguration<'_> {
    /// The member path one member INSIDE this block is at, as a validation message names
    /// it: the family's request member, the manifest's position (spelled the way
    /// [`element_path`] spells every list element of this service), then the member
    /// within the block.
    fn member_path(&self, member: &str) -> String {
        format!(
            "{}.filterConfiguration.{member}",
            element_path(self.family.member(), self.index)
        )
    }
}

/// Every `FilterConfiguration` a request's manifest set carries, in
/// [`ManifestFamily::ALL`] order and, within a family, in the order the request listed
/// the manifests — so a refusal below is a function of the request rather than of which
/// family the service happens to read first.
///
/// Built by mapping over `ALL` itself, exactly as [`manifest_counts`] and the crate's
/// other readings of a submitted manifest set are, so a family added to the model is a
/// non-exhaustive `match` here rather than a family whose filters are silently never
/// judged. A manifest that carries no block contributes no entry.
pub fn submitted_filter_configurations<'a>(
    hls_manifests: Option<&'a [CreateHlsManifestConfiguration]>,
    low_latency_hls_manifests: Option<&'a [CreateLowLatencyHlsManifestConfiguration]>,
    dash_manifests: Option<&'a [CreateDashManifestConfiguration]>,
    mss_manifests: Option<&'a [CreateMssManifestConfiguration]>,
) -> Vec<SubmittedFilterConfiguration<'a>> {
    filter_configurations(ManifestFamily::ALL.map(|family| match family {
        ManifestFamily::Hls => family_filters(hls_manifests, |manifest| {
            manifest.filter_configuration.as_ref()
        }),
        ManifestFamily::LowLatencyHls => family_filters(low_latency_hls_manifests, |manifest| {
            manifest.filter_configuration.as_ref()
        }),
        ManifestFamily::Dash => family_filters(dash_manifests, |manifest| {
            manifest.filter_configuration.as_ref()
        }),
        ManifestFamily::Mss => family_filters(mss_manifests, |manifest| {
            manifest.filter_configuration.as_ref()
        }),
    }))
}

/// Every `FilterConfiguration` an origin endpoint is STORED with, in the same order
/// [`submitted_filter_configurations`] reads a request's — so one reading of a filter set
/// judges both the set a request carries and the set the store already holds, and the two
/// cannot disagree about which combinations an endpoint is pinned to.
///
/// The stored manifests are the materialised (`Get*`) projections the endpoint's writers
/// persisted, and each family's filter block is read off its own list, exactly as the
/// submitted set is.
pub fn stored_filter_configurations(
    endpoint: &OriginEndpoint,
) -> Vec<SubmittedFilterConfiguration<'_>> {
    filter_configurations(ManifestFamily::ALL.map(|family| match family {
        ManifestFamily::Hls => {
            family_filters(Some(endpoint.hls_manifests.as_slice()), |manifest| {
                manifest.filter_configuration.as_ref()
            })
        }
        ManifestFamily::LowLatencyHls => family_filters(
            Some(endpoint.low_latency_hls_manifests.as_slice()),
            |manifest| manifest.filter_configuration.as_ref(),
        ),
        ManifestFamily::Dash => {
            family_filters(Some(endpoint.dash_manifests.as_slice()), |manifest| {
                manifest.filter_configuration.as_ref()
            })
        }
        ManifestFamily::Mss => {
            family_filters(Some(endpoint.mss_manifests.as_slice()), |manifest| {
                manifest.filter_configuration.as_ref()
            })
        }
    }))
}

/// The filter blocks of a whole manifest set, flattened into one list in
/// [`ManifestFamily::ALL`] order and, within a family, in list order — the ONE place an
/// entry's family and position are attached to its block, so a refusal names the same
/// member path however the set was obtained.
fn filter_configurations<'a>(
    per_family: [Vec<Option<&'a FilterConfiguration>>; ManifestFamily::ALL.len()],
) -> Vec<SubmittedFilterConfiguration<'a>> {
    ManifestFamily::ALL
        .into_iter()
        .zip(per_family)
        .flat_map(|(family, filters)| {
            filters
                .into_iter()
                .enumerate()
                .filter_map(move |(index, filter)| {
                    Some(SubmittedFilterConfiguration {
                        family,
                        index,
                        filter: filter?,
                    })
                })
        })
        .collect()
}

/// The filter block of each manifest of ONE family, in the order the request listed them.
fn family_filters<'a, Manifest>(
    manifests: Option<&'a [Manifest]>,
    filter: fn(&'a Manifest) -> Option<&'a FilterConfiguration>,
) -> Vec<Option<&'a FilterConfiguration>> {
    manifests.map_or_else(Vec::new, |manifests| manifests.iter().map(filter).collect())
}

/// Whether a request's manifest set pins any manifest to a multiview combination.
///
/// The PRESENCE of the member, which is restricted by the parent channel's input type
/// like every other such endpoint setting, so it is answered here and refused off the one
/// table that holds those restrictions ([`ORIGIN_ENDPOINT_INPUT_TYPE_RULES`], through
/// `SubmittedOriginEndpointMembers::multiview_filter_configuration`).
pub fn pins_multiview_combination(submitted: &[SubmittedFilterConfiguration<'_>]) -> bool {
    submitted
        .iter()
        .any(|entry| entry.filter.multiview.is_some())
}

/// How many source tiles each `MultiviewLayoutType` composites into the output.
///
/// Read off that enum's own doc, which states the tile count of every value it declares
/// (`smithy_query(query="shape", shape="MultiviewLayoutType")`): `LAYOUT_2EH` "two tiles
/// of equal size, arranged horizontally" and `LAYOUT_2PL` "two tiles, with one larger
/// primary tile"; `LAYOUT_3EL` and `LAYOUT_3PL` three; `LAYOUT_4E` and `LAYOUT_4PL` four.
/// The count is what a pinned combination's source list has to match, so it is stated
/// once here rather than at the rule that reads it.
const MULTIVIEW_LAYOUT_TILES: &[(&str, usize)] = &[
    ("LAYOUT_2EH", 2),
    ("LAYOUT_2PL", 2),
    ("LAYOUT_3EL", 3),
    ("LAYOUT_3PL", 3),
    ("LAYOUT_4E", 4),
    ("LAYOUT_4PL", 4),
];

/// How many tiles `layout` composites, or `None` for a value the model's
/// `MultiviewLayoutType` enum does not declare — which the request boundary has already
/// refused against that enum, so such a value constrains nothing here.
pub fn multiview_layout_tiles(layout: &str) -> Option<usize> {
    MULTIVIEW_LAYOUT_TILES
        .iter()
        .find(|(declared, _)| *declared == layout)
        .map(|(_, tiles)| *tiles)
}

/// The `ValidationExceptionType` a pinned multiview combination the parent channel cannot
/// serve carries, from the model's `ValidationExceptionType` enum — one value per way the
/// combination can fail to resolve against that channel.
pub const VALIDATION_MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE: &str =
    "MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE";
/// See [`VALIDATION_MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE`].
pub const VALIDATION_MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE: &str =
    "MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE";
/// See [`VALIDATION_MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE`].
pub const VALIDATION_MULTIVIEW_FILTER_SOURCE_COUNT_MISMATCH: &str =
    "MULTIVIEW_FILTER_SOURCE_COUNT_MISMATCH";

/// The `ValidationExceptionType` an egress time delay the endpoint's startover window
/// cannot serve carries, from the model's `ValidationExceptionType` enum.
pub const VALIDATION_INVALID_TIME_DELAY_SECONDS: &str = "INVALID_TIME_DELAY_SECONDS";

/// The first pinned multiview combination a request carries that the parent channel
/// cannot serve, as the modeled `ValidationException` to answer it with, or `None` when
/// every combination resolves against `channel_multiview`.
///
/// A pin names the channel's OWN offer, so it is resolved against it the way every other
/// reference is resolved against the store: the layout has to be one of the channel's
/// `AvailableLayouts` ("This layout must be one of the `AvailableLayouts` of the channel
/// that this origin endpoint is on"), each source one of its `AvailableSources`, and the
/// number of sources the number of tiles the layout composites ("the number of channels
/// must equal the number of tiles in `Layout`", [`MULTIVIEW_LAYOUT_TILES`]) — a
/// combination that breaks any of them is one the service could never serve, so it is
/// refused rather than stored and echoed. Resolved against the channel's configuration
/// rather than against the group's channels directly: the available-source list is itself
/// resolved against the group when the channel is written
/// ([`multiview_source_violation`]), so what an endpoint may pin is exactly what that
/// list offers.
pub fn multiview_filter_violation(
    channel_multiview: &MultiviewConfiguration,
    submitted: &[SubmittedFilterConfiguration<'_>],
) -> Option<ValidationException> {
    for entry in submitted {
        let Some(multiview) = entry.filter.multiview.as_ref() else {
            continue;
        };
        if !channel_multiview
            .available_layouts
            .contains(&multiview.layout)
        {
            return Some(validation_failed(
                &entry.member_path("multiview.layout"),
                &format!(
                    "The layout of a pinned multiview combination must be one of the \
                     available layouts of the channel that the origin endpoint is on. \
                     {CHECK_THE_VALUE}"
                ),
                VALIDATION_MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE,
            ));
        }
        for (index, source) in multiview.sources.iter().enumerate() {
            if channel_multiview.available_sources.contains(source) {
                continue;
            }
            return Some(validation_failed(
                &entry.member_path(&element_path("multiview.sources", index)),
                &format!(
                    "Each source channel of a pinned multiview combination must be one of \
                     the available sources of the channel that the origin endpoint is on. \
                     {CHECK_THE_VALUE}"
                ),
                VALIDATION_MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE,
            ));
        }
        if multiview_layout_tiles(&multiview.layout)
            .is_some_and(|tiles| tiles != multiview.sources.len())
        {
            return Some(validation_failed(
                &entry.member_path("multiview.sources"),
                &format!(
                    "A pinned multiview combination must name as many source channels as \
                     its layout composites tiles. {CHECK_THE_VALUE}"
                ),
                VALIDATION_MULTIVIEW_FILTER_SOURCE_COUNT_MISMATCH,
            ));
        }
    }
    None
}

/// Whether any origin endpoint of `channel` is STORED with a pinned multiview combination
/// that `replacement` would not serve — the question a write replacing the channel's own
/// multiview offer is refused by.
///
/// A pin is a reference from a stored endpoint INTO its channel's offer
/// ([`multiview_filter_violation`]), so the channel writer owns the other half of the same
/// relationship the endpoint writers own: replacing the offer with one that no longer
/// serves a stored pin would leave that pin naming a layout or a source its channel does
/// not have — the state those writers refuse to write, so the service cannot be left
/// holding it by a write from the other side either. The verdict is the WHOLE reading the
/// endpoint writers apply, taken against the replacement offer, so what an endpoint may be
/// stored with and what a channel may be left offering can never disagree.
pub fn stored_pin_outside_multiview_offer(
    channel: &Channel,
    replacement: &MultiviewConfiguration,
) -> bool {
    channel.origin_endpoints.values().any(|endpoint| {
        multiview_filter_violation(replacement, &stored_filter_configurations(endpoint)).is_some()
    })
}

/// The first egress time delay a request carries that the endpoint's startover window
/// cannot serve, as the modeled `ValidationException` to answer it with, or `None` when
/// every delay is inside the window.
///
/// `TimeDelaySeconds` delays every manifest egress request, and what a player can still
/// reach behind the live edge is the startover window: the member's own doc therefore
/// requires "a value that is smaller than your endpoint's startover window", which is why
/// the model names `INVALID_TIME_DELAY_SECONDS`. The window compared against is the one
/// the SAME write materialises for the endpoint
/// ([`materialized_startover_window_seconds`]), whether the request named it or the
/// service applied its own, so the delay is judged against the window the endpoint is
/// actually stored with. `startover_window_seconds` is `None` on an endpoint whose parent
/// channel's input type carries no window at all: there is no window for a delay to be
/// inside, so this rule constrains nothing there.
pub fn filter_time_delay_violation(
    startover_window_seconds: Option<i32>,
    submitted: &[SubmittedFilterConfiguration<'_>],
) -> Option<ValidationException> {
    let window = startover_window_seconds?;
    submitted.iter().find_map(|entry| {
        let delay = entry.filter.time_delay_seconds?;
        (delay >= window).then(|| {
            validation_failed(
                &entry.member_path("timeDelaySeconds"),
                &format!(
                    "Member must have value smaller than the origin endpoint's startover \
                     window. {CHECK_THE_VALUE}"
                ),
                VALIDATION_INVALID_TIME_DELAY_SECONDS,
            )
        })
    })
}
