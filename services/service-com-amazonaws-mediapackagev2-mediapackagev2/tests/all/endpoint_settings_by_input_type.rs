// SPDX-License-Identifier: CC0-1.0

//! Which of an origin endpoint's settings its PARENT channel's `InputType` lets it carry,
//! driven end-to-end over HTTP through the same router the emulator boots and reusing the
//! restJson1 client in `channel_lifecycle`.
//!
//! The rule under test, asserted over a TABLE of inputs rather than over one recorded
//! request: a setting the model restricts to the endpoints of particular channel
//! `InputType`s is refused — with the `ValidationExceptionType` the model names for that
//! combination, and with nothing stored — under a channel whose input type is not one of
//! them, and accepted under one whose is. A restricted setting with a service-applied
//! default is materialised only where it may be carried, so an endpoint whose parent may
//! not carry it reports none.
//!
//! The settings and their discriminators are the model's own
//! (`smithy_query(query="shape", shape="ValidationExceptionType,InputType")`):
//! `ForceEndpointErrorConfiguration` on the endpoints of a CMAF-input channel only
//! (`ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION`), and — on a channel
//! that composites its tiles from other channels rather than ingesting a stream of its own
//! — no ISM container (`MULTIVIEW_INPUT_TYPE_WITH_ISM_CONTAINER`), no low-latency HLS
//! manifest (`MULTIVIEW_INPUT_TYPE_WITH_LL_HLS_MANIFEST`), no MSS manifest
//! (`MULTIVIEW_INPUT_TYPE_WITH_MSS_MANIFEST`) and no startover window
//! (`MULTIVIEW_STARTOVER_WINDOW_NOT_ALLOWED`). `StreamNameOutputMode`, the sixth setting
//! restricted this way, is covered by `endpoint_member_input_type_restriction`. One setting
//! runs the other way: a manifest pinned to a multiview combination
//! (`FilterConfiguration.Multiview`) is carried by the endpoints of a MULTIVIEW channel
//! ALONE (`MULTIVIEW_FILTER_CONFIGURATION_NOT_ALLOWED`).
//!
//! The second half of this suite is what such a pin may then name, and the member beside it
//! in the same block: the parent channel's own `AvailableLayouts`
//! (`MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE`) and `AvailableSources`
//! (`MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE`), as many sources as the layout composites
//! tiles (`MULTIVIEW_FILTER_SOURCE_COUNT_MISMATCH`), and a `TimeDelaySeconds` smaller than
//! the endpoint's startover window (`INVALID_TIME_DELAY_SECONDS`).
//!
//! The last section is the other cross-member rule a submitted manifest carries: where
//! inside the manifest a player may START (`StartTag.TimeOffset`), against the manifest
//! duration and the segment target duration the same write materialises for the endpoint
//! (`START_TAG_TIME_OFFSET_INVALID`).
//!
//! The rows span the model's whole `InputType` enum (HLS | CMAF | MULTIVIEW) plus the
//! absent case its doc defaults to HLS, and vary the endpoint's container type, the
//! manifest families it publishes and the value of the restricted setting.
//!
//! The parent channel restricts an endpoint's settings by its `OutputLockingMode` as well
//! as by its `InputType`, so the same rule is asserted over that member too, in the two
//! tables at the end of this suite: the failover settings are carried only by the
//! endpoints of a channel whose locking mode supports failover
//! (`smithy_query(query="doc", shape="CreateChannelRequest", member="OutputLockingMode")`:
//! `EPOCH_LOCKED` "supports cross-region synchronization and failover", `NON_EPOCH_LOCKED`
//! "does not support cross-region synchronization or failover"), and the model declares
//! `NON_EPOCH_LOCKED_WITH_FORCE_ENDPOINT_ERROR_CONFIGURATION` for the combination it
//! refuses. The sibling restriction the same channel member states, for
//! `Segment.OutputTimestampMode`, is the suite
//! `tests/all/segment_output_timestamp_mode.rs`.

use serde_json::{json, Value};
use service_com_amazonaws_mediapackagev2_mediapackagev2::ops::types::MULTIVIEW_LAYOUT_TYPE_VALUES;
use service_com_amazonaws_mediapackagev2_mediapackagev2::state::{
    multiview_layout_tiles, origin_endpoint_input_type_violation, SubmittedOriginEndpointMembers,
};

use crate::channel_lifecycle::{at, error_type, minimal_endpoint, Emulator};
use crate::multiview_configuration_validation::multiview;

/// The CMAF channels a multiview row lists as tile sources:
/// `MultiviewConfiguration$AvailableSources` requires each source to be a channel of the
/// same group with an `InputType` of `CMAF`.
const SOURCES: [&str; 2] = ["tile-one", "tile-two"];

/// A member a row pins on every projection of the created endpoint: the response member
/// and the value it must report. A `fn` pointer rather than a `Value`, so a row stays a
/// `const`-friendly table entry.
type PinnedMember = (&'static str, fn() -> Value);

/// What a create carrying the row's settings must answer.
enum Expected {
    /// 200, with these members reported by every projection. `Value::Null` means the
    /// endpoint carries none.
    Stored(&'static [PinnedMember]),
    /// 400 `ValidationException` with this `ValidationExceptionType`, naming this member
    /// path, with nothing stored.
    Refused(&'static str, &'static str),
}

/// One row: the parent channel's input type, the endpoint the create asks for, and what
/// the service answers.
struct Case {
    label: &'static str,
    input_type: Option<&'static str>,
    /// The `CreateOriginEndpoint` body, container type and manifests included.
    body: fn() -> Value,
    expected: Expected,
}

/// The failover settings a row submits, from the model's `EndpointErrorCondition` enum.
fn force_endpoint_error() -> Value {
    json!({"EndpointErrorConditions": ["STALE_MANIFEST", "MISSING_DRM_KEY"]})
}

/// A manifest's `FilterConfiguration` carrying nothing but a pinned multiview combination
/// — the `Layout` and the `Sources`, in tile order, that `MultiviewFilterConfiguration`
/// declares as its two required members.
///
/// `pub(crate)` because it is the ONE builder this crate's suites share for a pin
/// (`multiview_configuration_validation` pins the endpoints its channel-update rows read
/// through it), so no suite needs a second copy.
pub(crate) fn pin(layout: &str, sources: &[&str]) -> Value {
    json!({"Multiview": {"Layout": layout, "Sources": sources}})
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "failover settings under a CMAF-input channel",
            input_type: Some("CMAF"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{"ManifestName": "index"}],
                    "ForceEndpointErrorConfiguration": force_endpoint_error(),
                })
            },
            expected: Expected::Stored(&[(
                "ForceEndpointErrorConfiguration",
                force_endpoint_error,
            )]),
        },
        Case {
            label: "failover settings under an HLS-input channel",
            input_type: Some("HLS"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{"ManifestName": "index"}],
                    "ForceEndpointErrorConfiguration": force_endpoint_error(),
                })
            },
            expected: Expected::Refused(
                "ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION",
                "forceEndpointErrorConfiguration",
            ),
        },
        Case {
            label: "failover settings under a channel naming no input type",
            input_type: None,
            body: || {
                json!({
                    "ContainerType": "TS",
                    "HlsManifests": [{"ManifestName": "index"}],
                    "ForceEndpointErrorConfiguration": force_endpoint_error(),
                })
            },
            expected: Expected::Refused(
                "ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION",
                "forceEndpointErrorConfiguration",
            ),
        },
        Case {
            label: "failover settings under a multiview channel",
            input_type: Some("MULTIVIEW"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{"ManifestName": "index"}],
                    "ForceEndpointErrorConfiguration": force_endpoint_error(),
                })
            },
            expected: Expected::Refused(
                "ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION",
                "forceEndpointErrorConfiguration",
            ),
        },
        Case {
            label: "an ISM container under an HLS-input channel",
            input_type: Some("HLS"),
            body: || {
                json!({
                    "ContainerType": "ISM",
                    "MssManifests": [{"ManifestName": "smooth"}],
                })
            },
            expected: Expected::Stored(&[("ContainerType", || json!("ISM"))]),
        },
        Case {
            label: "an ISM container under a multiview channel",
            input_type: Some("MULTIVIEW"),
            body: || {
                json!({
                    "ContainerType": "ISM",
                    "MssManifests": [{"ManifestName": "smooth"}],
                })
            },
            expected: Expected::Refused("MULTIVIEW_INPUT_TYPE_WITH_ISM_CONTAINER", "containerType"),
        },
        Case {
            label: "a low-latency HLS manifest under a CMAF-input channel",
            input_type: Some("CMAF"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "LowLatencyHlsManifests": [{"ManifestName": "low-latency"}],
                })
            },
            expected: Expected::Stored(&[]),
        },
        Case {
            label: "a low-latency HLS manifest under a multiview channel",
            input_type: Some("MULTIVIEW"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{"ManifestName": "index"}],
                    "LowLatencyHlsManifests": [{"ManifestName": "low-latency"}],
                })
            },
            expected: Expected::Refused(
                "MULTIVIEW_INPUT_TYPE_WITH_LL_HLS_MANIFEST",
                "lowLatencyHlsManifests",
            ),
        },
        Case {
            label: "a startover window under an HLS-input channel",
            input_type: Some("HLS"),
            body: || {
                json!({
                    "ContainerType": "TS",
                    "HlsManifests": [{"ManifestName": "index"}],
                    "StartoverWindowSeconds": 300,
                })
            },
            expected: Expected::Stored(&[("StartoverWindowSeconds", || json!(300))]),
        },
        Case {
            label: "no startover window under a CMAF-input channel: the service applies one",
            input_type: Some("CMAF"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{"ManifestName": "index"}],
                })
            },
            // `state::DEFAULT_STARTOVER_WINDOW_SECONDS`, the value every endpoint whose
            // parent carries the member reports when the create names none.
            expected: Expected::Stored(&[("StartoverWindowSeconds", || json!(900))]),
        },
        Case {
            label: "a startover window under a multiview channel",
            input_type: Some("MULTIVIEW"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{"ManifestName": "index"}],
                    "StartoverWindowSeconds": 300,
                })
            },
            expected: Expected::Refused(
                "MULTIVIEW_STARTOVER_WINDOW_NOT_ALLOWED",
                "startoverWindowSeconds",
            ),
        },
        Case {
            label: "no startover window under a multiview channel: none is applied either",
            input_type: Some("MULTIVIEW"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{"ManifestName": "index"}],
                })
            },
            expected: Expected::Stored(&[("StartoverWindowSeconds", || Value::Null)]),
        },
        Case {
            label: "a pinned multiview combination under a channel naming no input type",
            input_type: None,
            body: || {
                json!({
                    "ContainerType": "TS",
                    "HlsManifests": [{
                        "ManifestName": "index",
                        "FilterConfiguration": pin("LAYOUT_2EH", &SOURCES),
                    }],
                })
            },
            expected: Expected::Refused(
                "MULTIVIEW_FILTER_CONFIGURATION_NOT_ALLOWED",
                "filterConfiguration.multiview",
            ),
        },
        Case {
            label: "a pinned combination on a low-latency HLS manifest under an HLS-input \
                    channel",
            input_type: Some("HLS"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "LowLatencyHlsManifests": [{
                        "ManifestName": "low-latency",
                        "FilterConfiguration": pin("LAYOUT_2EH", &SOURCES),
                    }],
                })
            },
            expected: Expected::Refused(
                "MULTIVIEW_FILTER_CONFIGURATION_NOT_ALLOWED",
                "filterConfiguration.multiview",
            ),
        },
        Case {
            label: "a pinned combination on a DASH manifest under a CMAF-input channel",
            input_type: Some("CMAF"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "DashManifests": [{
                        "ManifestName": "dash",
                        "FilterConfiguration": pin("LAYOUT_3EL", &SOURCES),
                    }],
                })
            },
            expected: Expected::Refused(
                "MULTIVIEW_FILTER_CONFIGURATION_NOT_ALLOWED",
                "filterConfiguration.multiview",
            ),
        },
        Case {
            label: "a pinned combination on an MSS manifest under an HLS-input channel",
            input_type: Some("HLS"),
            body: || {
                json!({
                    "ContainerType": "ISM",
                    "MssManifests": [{
                        "ManifestName": "smooth",
                        "FilterConfiguration": pin("LAYOUT_2EH", &SOURCES),
                    }],
                })
            },
            expected: Expected::Refused(
                "MULTIVIEW_FILTER_CONFIGURATION_NOT_ALLOWED",
                "filterConfiguration.multiview",
            ),
        },
        Case {
            label: "a pinned combination the multiview channel offers",
            input_type: Some("MULTIVIEW"),
            body: || {
                json!({
                    "ContainerType": "CMAF",
                    "HlsManifests": [{
                        "ManifestName": "index",
                        "FilterConfiguration": pin("LAYOUT_2EH", &SOURCES),
                    }],
                })
            },
            expected: Expected::Stored(&[]),
        },
    ]
}

/// A channel body for one input type: `None` names no input type at all, and a multiview
/// channel carries the configuration its input type requires.
fn channel_body(input_type: Option<&str>) -> Value {
    match input_type {
        None => json!({}),
        Some("MULTIVIEW") => json!({
            "InputType": "MULTIVIEW",
            "MultiviewConfiguration": multiview(&SOURCES, &["LAYOUT_2EH"]),
        }),
        Some(input_type) => json!({"InputType": input_type}),
    }
}

/// A channel group holding one channel of the given shape, with the tile sources a
/// multiview shape names seeded as CMAF channels of the same group first.
async fn parent_chain(emulator: &Emulator, case: &str, group: &str, channel: &str, body: Value) {
    let (status, answer) = emulator.create_group(group, json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannelGroup expected 200, got {status} {answer}"
    );
    if body.get("InputType") == Some(&json!("MULTIVIEW")) {
        for source in SOURCES {
            let (status, answer) = emulator
                .create_channel(group, source, json!({"InputType": "CMAF"}))
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: seeding source {source} expected 200, got {status} {answer}"
            );
        }
    }
    let (status, answer) = emulator.create_channel(group, channel, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannel expected 200, got {status} {answer}"
    );
}

/// Assert that `body` is this service's `ValidationException` carrying `expected_type` and
/// naming `member`.
fn assert_refused(case: &str, status: u16, body: &Value, expected_type: &str, member: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} {body}"
    );
    assert_eq!(
        error_type(body),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {body}"
    );
    assert_eq!(
        body.get("ValidationExceptionType")
            .and_then(Value::as_str)
            .unwrap_or(""),
        expected_type,
        "case {case:?}: expected ValidationExceptionType {expected_type}, got {body}"
    );
    let message = body
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        message.starts_with(&format!("Validation error encountered at request.{member}:")),
        "case {case:?}: the refusal must name {member} in this service's message form, \
         got {body}"
    );
}

/// RULE, on the create — a setting restricted to particular parent input types is carried
/// only under a channel that has one of them: elsewhere it is refused with the model's own
/// discriminator and nothing is stored, and a restricted setting with a default is
/// materialised only where it may be carried.
#[tokio::test]
async fn an_endpoints_settings_follow_the_parent_channels_input_type() {
    let emulator = Emulator::new();

    for (index, case) in cases().into_iter().enumerate() {
        let label = case.label;
        let group = format!("input-group-{index}");
        let channel = format!("input-channel-{index}");
        let endpoint = format!("input-endpoint-{index}");
        parent_chain(
            &emulator,
            label,
            &group,
            &channel,
            channel_body(case.input_type),
        )
        .await;

        let (status, created) = emulator
            .create_endpoint(&group, &channel, &endpoint, (case.body)())
            .await;

        match case.expected {
            Expected::Refused(expected_type, member) => {
                assert_refused(label, status, &created, expected_type, member);
                let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
                assert_eq!(
                    status, 404,
                    "case {label:?}: a refused create must mint nothing, got {status} {read}"
                );
            }
            Expected::Stored(expected) => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: CreateOriginEndpoint expected 200, got {status} {created}"
                );
                let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: GetOriginEndpoint expected 200, got {status} {read}"
                );
                for (member, value) in expected {
                    let value = value();
                    for (projection, body) in [("the create", &created), ("the read", &read)] {
                        let actual = body.get(member).cloned().unwrap_or(Value::Null);
                        assert_eq!(
                            actual, value,
                            "case {label:?}: {projection} must report {member} as {value}, \
                             got {body}"
                        );
                    }
                }
            }
        }
    }
}

/// RULE, through the update — `UpdateOriginEndpoint` writes the same settings, so it reads
/// the same table: a setting its parent channel may not carry is refused and the endpoint
/// is left as the create stored it.
#[tokio::test]
async fn an_update_reads_the_same_input_type_restrictions() {
    let emulator = Emulator::new();
    let group = "input-update-group";
    let channel = "input-update-channel";
    let endpoint = "input-update-endpoint";
    parent_chain(
        &emulator,
        "the update's parents",
        group,
        channel,
        channel_body(Some("MULTIVIEW")),
    )
    .await;
    let stored = json!({
        "ContainerType": "CMAF",
        "HlsManifests": [{"ManifestName": "index"}],
    });
    let (status, created) = emulator
        .create_endpoint(group, channel, endpoint, stored.clone())
        .await;
    assert_eq!(
        status, 200,
        "CreateOriginEndpoint expected 200, got {status} {created}"
    );

    // (label, the update body, the discriminator and member the refusal must carry)
    let rows: [(&str, Value, &str, &str); 3] = [
        (
            "an update adding a startover window",
            json!({
                "ContainerType": "CMAF",
                "HlsManifests": [{"ManifestName": "index"}],
                "StartoverWindowSeconds": 60,
            }),
            "MULTIVIEW_STARTOVER_WINDOW_NOT_ALLOWED",
            "startoverWindowSeconds",
        ),
        (
            "an update adding a low-latency HLS manifest",
            json!({
                "ContainerType": "CMAF",
                "HlsManifests": [{"ManifestName": "index"}],
                "LowLatencyHlsManifests": [{"ManifestName": "low-latency"}],
            }),
            "MULTIVIEW_INPUT_TYPE_WITH_LL_HLS_MANIFEST",
            "lowLatencyHlsManifests",
        ),
        (
            "an update adding failover settings",
            json!({
                "ContainerType": "CMAF",
                "HlsManifests": [{"ManifestName": "index"}],
                "ForceEndpointErrorConfiguration": force_endpoint_error(),
            }),
            "ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION",
            "forceEndpointErrorConfiguration",
        ),
    ];

    for (label, body, expected_type, member) in rows {
        let (status, answer) = emulator
            .update_endpoint(group, channel, endpoint, body, &[])
            .await;
        assert_refused(label, status, &answer, expected_type, member);
        let (status, read) = emulator.get_endpoint(group, channel, endpoint).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the endpoint must still be readable, got {status} {read}"
        );
        assert_eq!(
            read["ETag"], created["ETag"],
            "case {label:?}: a refused update must not rotate the entity tag, got {read}"
        );
        assert_eq!(
            read.get("StartoverWindowSeconds").cloned(),
            None,
            "case {label:?}: the endpoint must still carry no startover window, got {read}"
        );
    }
}

/// RULE, at the one combination no request can reach end to end — an MSS manifest is
/// served by the ISM container alone (`CMAF_CONTAINER_TYPE_WITH_MSS_MANIFEST` and
/// `TS_CONTAINER_TYPE_WITH_MSS_MANIFEST` refuse the others), and under a multiview channel
/// the ISM container is itself refused first, so the MSS restriction is asserted on the
/// shared rule the handlers read.
#[test]
fn a_multiview_channels_endpoint_carries_no_mss_manifest() {
    // (label, the input type, whether the set is refused)
    let rows: [(&str, &str, bool); 3] = [
        ("under a multiview channel", "MULTIVIEW", true),
        ("under an HLS-input channel", "HLS", false),
        ("under a CMAF-input channel", "CMAF", false),
    ];

    for (label, input_type, refused) in rows {
        let violation = origin_endpoint_input_type_violation(
            SubmittedOriginEndpointMembers {
                mss_manifests: true,
                ..SubmittedOriginEndpointMembers::default()
            },
            input_type,
        );
        match refused {
            true => {
                let violation = violation.unwrap_or_else(|| {
                    panic!("case {label:?}: expected a refusal, got none")
                });
                assert_eq!(
                    violation.validation_exception_type.as_deref(),
                    Some("MULTIVIEW_INPUT_TYPE_WITH_MSS_MANIFEST"),
                    "case {label:?}: expected the MSS discriminator, got {violation:?}"
                );
            }
            false => assert!(
                violation.is_none(),
                "case {label:?}: expected no refusal, got {violation:?}"
            ),
        }
    }
}

// =============================================================================
// What a pinned multiview combination may NAME, and the delay beside it in the same
// `FilterConfiguration`
// =============================================================================

/// The CMAF channels the multiview parent of the rows below OFFERS as tiles: a pin may
/// name these and no others (`MultiviewConfiguration$AvailableSources`).
const OFFERED_SOURCES: [&str; 3] = ["offered-one", "offered-two", "offered-three"];

/// A CMAF channel of the SAME group that the multiview parent does not offer as a tile, so
/// a pin naming it is refused against the channel's offer rather than against the group's
/// channels.
const UNOFFERED_SOURCE: &str = "unoffered-four";

/// The layouts the multiview parent offers, from the model's `MultiviewLayoutType` enum: a
/// two-tile and a three-tile one, so a row can break the tile count in both directions.
const OFFERED_LAYOUTS: [&str; 2] = ["LAYOUT_2EH", "LAYOUT_3EL"];

/// A layout the model's enum declares and the multiview parent does NOT offer.
const UNOFFERED_LAYOUT: &str = "LAYOUT_4PL";

/// The ceiling `FilterConfiguration$TimeDelaySeconds` and
/// `CreateOriginEndpointRequest$StartoverWindowSeconds` share (`@range 0..1209600` on both,
/// from the model).
const MAX_SECONDS: i64 = 1_209_600;

/// The startover window the service applies to an endpoint whose create names none
/// (`state::DEFAULT_STARTOVER_WINDOW_SECONDS`) — the window a delay is judged against then.
const DEFAULT_WINDOW: i64 = 900;

/// The pointer of the first HLS manifest's filter block, which is where these rows put
/// theirs and where every projection of the endpoint reports it.
const HLS_FILTER: &str = "/HlsManifests/0/FilterConfiguration";

/// A channel group holding a multiview channel that offers [`OFFERED_SOURCES`] and
/// [`OFFERED_LAYOUTS`], with every tile channel — the offered ones and
/// [`UNOFFERED_SOURCE`] — seeded as a CMAF channel of the same group first, so a pin naming
/// an unoffered one names a channel that EXISTS.
async fn multiview_parent(emulator: &Emulator, case: &str, group: &str, channel: &str) {
    let (status, answer) = emulator.create_group(group, json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannelGroup expected 200, got {status} {answer}"
    );
    for source in OFFERED_SOURCES.iter().copied().chain([UNOFFERED_SOURCE]) {
        let (status, answer) = emulator
            .create_channel(group, source, json!({"InputType": "CMAF"}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: seeding source {source} expected 200, got {status} {answer}"
        );
    }
    let (status, answer) = emulator
        .create_channel(
            group,
            channel,
            json!({
                "InputType": "MULTIVIEW",
                "MultiviewConfiguration": multiview(&OFFERED_SOURCES, &OFFERED_LAYOUTS),
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateChannel expected 200, got {status} {answer}"
    );
}

/// A `CreateOriginEndpoint` / `UpdateOriginEndpoint` body publishing one HLS manifest that
/// carries `filter`.
fn endpoint_with_filter(filter: Value) -> Value {
    json!({
        "ContainerType": "CMAF",
        "HlsManifests": [{"ManifestName": "index", "FilterConfiguration": filter}],
    })
}

/// One pin row: the label, the block it submits, and the refusal it earns (`None` for a
/// combination the parent channel offers) as the `ValidationExceptionType` and the member
/// path it has to name.
struct PinRow {
    label: &'static str,
    pinned: Value,
    refused: Option<(&'static str, &'static str)>,
}

/// The pins the rows below submit.
fn pin_rows() -> Vec<PinRow> {
    [
        (
            "a two-tile combination the channel offers",
            pin(OFFERED_LAYOUTS[0], &OFFERED_SOURCES[..2]),
            None,
        ),
        (
            "a three-tile combination the channel offers",
            pin(OFFERED_LAYOUTS[1], &OFFERED_SOURCES),
            None,
        ),
        (
            "a two-tile combination of the channel's two LAST sources",
            pin(OFFERED_LAYOUTS[0], &OFFERED_SOURCES[1..]),
            None,
        ),
        (
            "a layout the channel does not offer",
            pin(UNOFFERED_LAYOUT, &OFFERED_SOURCES),
            Some((
                "MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE",
                "hlsManifests.1.member.filterConfiguration.multiview.layout",
            )),
        ),
        (
            "a source channel the channel does not offer",
            pin(
                OFFERED_LAYOUTS[0],
                &[OFFERED_SOURCES[0], UNOFFERED_SOURCE],
            ),
            Some((
                "MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE",
                "hlsManifests.1.member.filterConfiguration.multiview.sources.2.member",
            )),
        ),
        (
            "a source channel of no group at all",
            pin(OFFERED_LAYOUTS[0], &[OFFERED_SOURCES[0], "nosuchchannel"]),
            Some((
                "MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE",
                "hlsManifests.1.member.filterConfiguration.multiview.sources.2.member",
            )),
        ),
        (
            "fewer sources than the layout composites tiles",
            pin(OFFERED_LAYOUTS[1], &OFFERED_SOURCES[..2]),
            Some((
                "MULTIVIEW_FILTER_SOURCE_COUNT_MISMATCH",
                "hlsManifests.1.member.filterConfiguration.multiview.sources",
            )),
        ),
        (
            "more sources than the layout composites tiles",
            pin(OFFERED_LAYOUTS[0], &OFFERED_SOURCES),
            Some((
                "MULTIVIEW_FILTER_SOURCE_COUNT_MISMATCH",
                "hlsManifests.1.member.filterConfiguration.multiview.sources",
            )),
        ),
    ]
    .into_iter()
    .map(|(label, pinned, refused)| PinRow {
        label,
        pinned,
        refused,
    })
    .collect()
}

/// RULE — a pinned multiview combination names the parent channel's OWN offer: one of its
/// available layouts, its available sources, and as many of them as that layout composites
/// tiles. A combination the channel offers is stored and reported back unchanged by the
/// create and by every later read; any other is refused with the discriminator the model
/// names for it, at the member path the pin sits at, and nothing is minted.
#[tokio::test]
async fn a_pinned_multiview_combination_resolves_against_the_parent_channels_offer() {
    let emulator = Emulator::new();

    for (index, row) in pin_rows().into_iter().enumerate() {
        let label = row.label;
        let group = format!("pin-group-{index}");
        let channel = format!("pin-channel-{index}");
        let endpoint = format!("pin-endpoint-{index}");
        multiview_parent(&emulator, label, &group, &channel).await;

        let (status, created) = emulator
            .create_endpoint(
                &group,
                &channel,
                &endpoint,
                endpoint_with_filter(row.pinned.clone()),
            )
            .await;

        if let Some((expected_type, member)) = row.refused {
            assert_refused(label, status, &created, expected_type, member);
            let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
            assert_eq!(
                status, 404,
                "case {label:?}: a refused create must mint nothing, got {status} {read}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {label:?}: CreateOriginEndpoint expected 200, got {status} {created}"
        );
        let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
        assert_eq!(
            status, 200,
            "case {label:?}: GetOriginEndpoint expected 200, got {status} {read}"
        );
        for (projection, body) in [("the create", &created), ("the read", &read)] {
            let actual = at(body, HLS_FILTER);
            assert_eq!(
                actual, row.pinned,
                "case {label:?}: {projection} must report the pin as {}, got {actual}",
                row.pinned
            );
        }
    }
}

/// One time-delay row: the startover window the create asks for (`None` names none, so the
/// service applies its own), whether the parent channel carries a window at all, the delay
/// a manifest's filter block carries, and whether the create is refused.
struct DelayCase {
    label: &'static str,
    /// `true` for the one parent whose endpoints carry no startover window at all: a
    /// channel that composites its tiles from other channels.
    multiview_parent: bool,
    window: Option<i64>,
    delay: i64,
    refused: bool,
}

fn delay_cases() -> Vec<DelayCase> {
    vec![
        DelayCase {
            label: "a delay just inside the service's own window",
            multiview_parent: false,
            window: None,
            delay: DEFAULT_WINDOW - 1,
            refused: false,
        },
        DelayCase {
            label: "a delay equal to the service's own window",
            multiview_parent: false,
            window: None,
            delay: DEFAULT_WINDOW,
            refused: true,
        },
        DelayCase {
            label: "the largest delay the member admits, against the service's own window",
            multiview_parent: false,
            window: None,
            delay: MAX_SECONDS,
            refused: true,
        },
        DelayCase {
            label: "a delay just inside a named window",
            multiview_parent: false,
            window: Some(300),
            delay: 299,
            refused: false,
        },
        DelayCase {
            label: "a delay equal to a named window",
            multiview_parent: false,
            window: Some(300),
            delay: 300,
            refused: true,
        },
        DelayCase {
            label: "no delay at all under a named window",
            multiview_parent: false,
            window: Some(300),
            delay: 0,
            refused: false,
        },
        DelayCase {
            label: "the largest delay the member admits, just inside the largest window",
            multiview_parent: false,
            window: Some(MAX_SECONDS),
            delay: MAX_SECONDS - 1,
            refused: false,
        },
        DelayCase {
            label: "the smallest window the member admits leaves room for no delay",
            multiview_parent: false,
            window: Some(0),
            delay: 0,
            refused: true,
        },
        DelayCase {
            label: "a delay on an endpoint whose parent carries no startover window",
            multiview_parent: true,
            window: None,
            delay: MAX_SECONDS,
            refused: false,
        },
    ]
}

/// RULE — a manifest's egress time delay has to be smaller than the startover window the
/// same write materialises for the endpoint, whether the request named that window or the
/// service applied its own; on an endpoint whose parent channel carries no window at all
/// there is nothing for the delay to be inside, so none is refused.
#[tokio::test]
async fn a_manifests_time_delay_stays_inside_the_endpoints_startover_window() {
    let emulator = Emulator::new();

    for (index, case) in delay_cases().into_iter().enumerate() {
        let label = case.label;
        let group = format!("delay-group-{index}");
        let channel = format!("delay-channel-{index}");
        let endpoint = format!("delay-endpoint-{index}");
        match case.multiview_parent {
            true => multiview_parent(&emulator, label, &group, &channel).await,
            false => {
                parent_chain(
                    &emulator,
                    label,
                    &group,
                    &channel,
                    channel_body(Some("CMAF")),
                )
                .await
            }
        }

        let mut body = endpoint_with_filter(json!({"TimeDelaySeconds": case.delay}));
        if let Some(window) = case.window {
            body["StartoverWindowSeconds"] = json!(window);
        }
        let (status, created) = emulator
            .create_endpoint(&group, &channel, &endpoint, body)
            .await;

        if case.refused {
            assert_refused(
                label,
                status,
                &created,
                "INVALID_TIME_DELAY_SECONDS",
                "hlsManifests.1.member.filterConfiguration.timeDelaySeconds",
            );
            let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
            assert_eq!(
                status, 404,
                "case {label:?}: a refused create must mint nothing, got {status} {read}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {label:?}: CreateOriginEndpoint expected 200, got {status} {created}"
        );
        let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
        assert_eq!(
            status, 200,
            "case {label:?}: GetOriginEndpoint expected 200, got {status} {read}"
        );
        assert_eq!(
            at(&read, "/HlsManifests/0/FilterConfiguration/TimeDelaySeconds"),
            json!(case.delay),
            "case {label:?}: the stored manifest must report the delay it was created \
             with, got {read}"
        );
    }
}

/// RULE, through the update — `UpdateOriginEndpoint` writes the whole manifest set, so it
/// reads the same filter rules: a replacement block the endpoint's parents could not serve
/// is refused and the endpoint keeps the pin and the entity tag the create left it with,
/// while a combination the channel does offer replaces the stored one.
#[tokio::test]
async fn an_update_reads_the_same_filter_configuration_rules() {
    let emulator = Emulator::new();
    let group = "filter-update-group";
    let channel = "filter-update-channel";
    let endpoint = "filter-update-endpoint";
    multiview_parent(&emulator, "the update's parents", group, channel).await;
    let (status, created) = emulator
        .create_endpoint(
            group,
            channel,
            endpoint,
            endpoint_with_filter(pin(OFFERED_LAYOUTS[0], &OFFERED_SOURCES[..2])),
        )
        .await;
    assert_eq!(
        status, 200,
        "CreateOriginEndpoint expected 200, got {status} {created}"
    );

    for row in pin_rows() {
        let label = row.label;
        let Some((expected_type, member)) = row.refused else {
            continue;
        };
        let (status, answer) = emulator
            .update_endpoint(
                group,
                channel,
                endpoint,
                endpoint_with_filter(row.pinned),
                &[],
            )
            .await;
        assert_refused(label, status, &answer, expected_type, member);
        let (status, read) = emulator.get_endpoint(group, channel, endpoint).await;
        assert_eq!(
            status, 200,
            "case {label:?}: the endpoint must still be readable, got {status} {read}"
        );
        assert_eq!(
            read["ETag"], created["ETag"],
            "case {label:?}: a refused update must not rotate the entity tag, got {read}"
        );
        assert_eq!(
            at(&read, HLS_FILTER),
            at(&created, HLS_FILTER),
            "case {label:?}: a refused update must leave the stored pin as it was, got {read}"
        );
    }

    // An update whose delay the endpoint's window cannot serve reads the same rule: a
    // multiview channel's endpoint carries no window, so the delay is judged under a
    // channel that does — this one's sibling case is the create table above.
    let replacement = pin(OFFERED_LAYOUTS[1], &OFFERED_SOURCES);
    let (status, updated) = emulator
        .update_endpoint(
            group,
            channel,
            endpoint,
            endpoint_with_filter(replacement.clone()),
            &[],
        )
        .await;
    assert_eq!(
        status, 200,
        "UpdateOriginEndpoint expected 200, got {status} {updated}"
    );
    let (status, read) = emulator.get_endpoint(group, channel, endpoint).await;
    assert_eq!(
        status, 200,
        "GetOriginEndpoint expected 200, got {status} {read}"
    );
    assert_eq!(
        at(&read, HLS_FILTER),
        replacement,
        "the accepted update must store the combination it pinned, got {read}"
    );
}

/// RULE, over the WHOLE catalog of layouts — every value of the model's
/// `MultiviewLayoutType` enum, whose own doc states each one's tile count
/// (`smithy_query(query="shape", shape="MultiviewLayoutType")`), plus a value the enum does
/// not declare, which constrains nothing because the request boundary refuses it first.
///
/// The coverage half is asserted against the model's own value list
/// (`types::MULTIVIEW_LAYOUT_TYPE_VALUES`, generated from that enum) rather than against the
/// rows below, so a layout the model grows later fails HERE instead of being stored with any
/// number of sources.
#[test]
fn every_layout_the_model_declares_has_a_tile_count() {
    for layout in MULTIVIEW_LAYOUT_TYPE_VALUES {
        let actual = multiview_layout_tiles(layout);
        assert!(
            actual.is_some(),
            "case {layout:?}: every layout the model declares must have a tile count, got \
             {actual:?}"
        );
    }

    // (the layout, the number of tiles its doc describes)
    let rows: [(&str, Option<usize>); 7] = [
        ("LAYOUT_2EH", Some(2)),
        ("LAYOUT_2PL", Some(2)),
        ("LAYOUT_3EL", Some(3)),
        ("LAYOUT_3PL", Some(3)),
        ("LAYOUT_4E", Some(4)),
        ("LAYOUT_4PL", Some(4)),
        ("LAYOUT_9E", None),
    ];

    for (layout, tiles) in rows {
        let actual = multiview_layout_tiles(layout);
        assert_eq!(
            actual, tiles,
            "case {layout:?}: expected {tiles:?} tiles, got {actual:?}"
        );
    }
}

/// The member path either of the failover settings' refusals is stated at (lowerCamel, as
/// the wire names the member).
const FAILOVER_MEMBER: &str = "forceEndpointErrorConfiguration";

/// The `ValidationExceptionType` the model declares for failover settings on the endpoint
/// of a channel whose output locking mode supports no failover.
const NON_EPOCH_LOCKED_WITH_FAILOVER: &str =
    "NON_EPOCH_LOCKED_WITH_FORCE_ENDPOINT_ERROR_CONFIGURATION";

/// Every failover condition the model publishes, from its `EndpointErrorCondition` enum
/// (`smithy_query(query="shape", shape="EndpointErrorCondition")`).
const CONDITIONS: [&str; 4] = [
    "STALE_MANIFEST",
    "INCOMPLETE_MANIFEST",
    "MISSING_DRM_KEY",
    "SLATE_INPUT",
];

/// One row of the output-locking-mode table: the parent channel the endpoint hangs under,
/// the container type it is created with, the failover block its create submits, and the
/// `ValidationExceptionType` the combination is refused with — `None` when the parent's
/// locking mode lets the endpoint carry what it submitted.
struct FailoverCase {
    label: &'static str,
    channel: Value,
    container: &'static str,
    failover: Option<Value>,
    refused_with: Option<&'static str>,
}

/// A CMAF channel in each locking mode it may have — named explicitly, and left to the
/// service's documented default — plus a channel that carries no locking mode at all, with
/// the submitted failover block varying over one condition, over every condition the enum
/// publishes, over a block that names none, and over no block at all.
fn failover_cases() -> Vec<FailoverCase> {
    vec![
        FailoverCase {
            label: "one failover condition under a channel that is not epoch-locked",
            channel: json!({"InputType": "CMAF", "OutputLockingMode": "NON_EPOCH_LOCKED"}),
            container: "CMAF",
            failover: Some(json!({"EndpointErrorConditions": [CONDITIONS[0]]})),
            refused_with: Some(NON_EPOCH_LOCKED_WITH_FAILOVER),
        },
        FailoverCase {
            label: "every published failover condition under a channel that is not \
                    epoch-locked",
            channel: json!({"InputType": "CMAF", "OutputLockingMode": "NON_EPOCH_LOCKED"}),
            container: "ISM",
            failover: Some(json!({"EndpointErrorConditions": CONDITIONS})),
            refused_with: Some(NON_EPOCH_LOCKED_WITH_FAILOVER),
        },
        FailoverCase {
            // The restriction is on the SETTING being configured at all, so a block that
            // names no condition is refused exactly as one that names four.
            label: "a failover block naming no condition under a channel that is not \
                    epoch-locked",
            channel: json!({"InputType": "CMAF", "OutputLockingMode": "NON_EPOCH_LOCKED"}),
            container: "TS",
            failover: Some(json!({})),
            refused_with: Some(NON_EPOCH_LOCKED_WITH_FAILOVER),
        },
        FailoverCase {
            label: "no failover block at all under a channel that is not epoch-locked",
            channel: json!({"InputType": "CMAF", "OutputLockingMode": "NON_EPOCH_LOCKED"}),
            container: "CMAF",
            failover: None,
            refused_with: None,
        },
        FailoverCase {
            label: "failover conditions under a channel locked to the epoch explicitly",
            channel: json!({"InputType": "CMAF", "OutputLockingMode": "EPOCH_LOCKED"}),
            container: "TS",
            failover: Some(json!({"EndpointErrorConditions": [CONDITIONS[3], CONDITIONS[1]]})),
            refused_with: None,
        },
        FailoverCase {
            // "If you don't specify a value, the default is `EPOCH_LOCKED`", so this
            // channel supports failover as surely as the row above it.
            label: "failover conditions under a CMAF channel naming no locking mode",
            channel: json!({"InputType": "CMAF"}),
            container: "ISM",
            failover: Some(json!({"EndpointErrorConditions": [CONDITIONS[2]]})),
            refused_with: None,
        },
        FailoverCase {
            // A channel whose input type carries no locking mode at all is judged by its
            // input type instead: the member's other parent-side restriction.
            label: "failover conditions under a channel that carries no locking mode",
            channel: json!({"InputType": "HLS"}),
            container: "TS",
            failover: Some(json!({"EndpointErrorConditions": [CONDITIONS[0]]})),
            refused_with: Some("ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION"),
        },
    ]
}

/// RULE, on the create — the failover settings are carried only by the endpoints of a
/// channel whose output locking mode supports failover: elsewhere the create is refused
/// with the model's own discriminator and mints nothing, and an endpoint the rule accepts
/// reports exactly the block it was created with on every projection.
#[tokio::test]
async fn an_endpoints_failover_settings_follow_the_parent_channels_output_locking_mode() {
    let emulator = Emulator::new();

    for (index, case) in failover_cases().into_iter().enumerate() {
        let label = case.label;
        let group = format!("failover-group-{index}");
        let channel = format!("failover-channel-{index}");
        let endpoint = format!("failover-endpoint-{index}");
        parent_chain(&emulator, label, &group, &channel, case.channel).await;

        let mut body = minimal_endpoint(case.container);
        if let Some(failover) = case.failover.clone() {
            body["ForceEndpointErrorConfiguration"] = failover;
        }
        let (status, created) = emulator
            .create_endpoint(&group, &channel, &endpoint, body)
            .await;

        match case.refused_with {
            Some(expected_type) => {
                assert_refused(label, status, &created, expected_type, FAILOVER_MEMBER);
                let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
                assert_eq!(
                    status, 404,
                    "case {label:?}: a refused create must mint nothing, got {status} {read}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {label:?}: CreateOriginEndpoint expected 200, got {status} {created}"
                );
                let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
                assert_eq!(
                    status, 200,
                    "case {label:?}: GetOriginEndpoint expected 200, got {status} {read}"
                );
                let expected = case.failover.clone().unwrap_or(Value::Null);
                for (projection, body) in [("the create", &created), ("the read", &read)] {
                    assert_eq!(
                        at(body, "/ForceEndpointErrorConfiguration"),
                        expected,
                        "case {label:?}: {projection} must report the failover settings as \
                         {expected}, got {body}"
                    );
                }
            }
        }
    }
}

/// RULE, through the update — `UpdateOriginEndpoint` writes the same setting, so it reads
/// the same restriction: a failover block is refused on the endpoint of a channel whose
/// locking mode supports no failover, with the endpoint (and its entity tag) left as the
/// create stored it, and accepted on one whose mode does, where the stored block reads
/// back and an update that omits the member clears it.
#[tokio::test]
async fn an_update_reads_the_same_output_locking_mode_restriction() {
    // (label, the parent channel, whether its locking mode supports failover)
    let rows: [(&str, Value, bool); 2] = [
        (
            "an update under a channel that is not epoch-locked",
            json!({"InputType": "CMAF", "OutputLockingMode": "NON_EPOCH_LOCKED"}),
            false,
        ),
        (
            "an update under a channel locked to the epoch",
            json!({"InputType": "CMAF", "OutputLockingMode": "EPOCH_LOCKED"}),
            true,
        ),
    ];

    for (index, (label, channel_body, supports_failover)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let group = format!("failover-update-group-{index}");
        let channel = format!("failover-update-channel-{index}");
        let endpoint = "failover-update-endpoint";
        parent_chain(&emulator, label, &group, &channel, channel_body).await;
        let (status, created) = emulator
            .create_endpoint(&group, &channel, endpoint, minimal_endpoint("CMAF"))
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: CreateOriginEndpoint expected 200, got {status} {created}"
        );
        assert_eq!(
            at(&created, "/ForceEndpointErrorConfiguration"),
            Value::Null,
            "case {label:?}: a create naming no failover settings must store none, got {created}"
        );

        let mut body = minimal_endpoint("CMAF");
        body["ForceEndpointErrorConfiguration"] = force_endpoint_error();
        let (status, updated) = emulator
            .update_endpoint(&group, &channel, endpoint, body, &[])
            .await;

        if !supports_failover {
            assert_refused(
                label,
                status,
                &updated,
                NON_EPOCH_LOCKED_WITH_FAILOVER,
                FAILOVER_MEMBER,
            );
            let (status, read) = emulator.get_endpoint(&group, &channel, endpoint).await;
            assert_eq!(
                status, 200,
                "case {label:?}: the endpoint must still be readable, got {status} {read}"
            );
            assert_eq!(
                read["ETag"], created["ETag"],
                "case {label:?}: a refused update must not rotate the entity tag, got {read}"
            );
            assert_eq!(
                at(&read, "/ForceEndpointErrorConfiguration"),
                Value::Null,
                "case {label:?}: a refused update must store no failover settings, got {read}"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {label:?}: UpdateOriginEndpoint expected 200, got {status} {updated}"
        );
        let (_, read) = emulator.get_endpoint(&group, &channel, endpoint).await;
        for (projection, body) in [("the update", &updated), ("the read", &read)] {
            assert_eq!(
                at(body, "/ForceEndpointErrorConfiguration"),
                force_endpoint_error(),
                "case {label:?}: {projection} must report the failover settings the update \
                 stored, got {body}"
            );
        }

        // An update carries the whole packaging configuration, so one that omits the
        // member clears it.
        let (status, cleared) = emulator
            .update_endpoint(&group, &channel, endpoint, minimal_endpoint("CMAF"), &[])
            .await;
        assert_eq!(
            status, 200,
            "case {label:?}: UpdateOriginEndpoint expected 200, got {status} {cleared}"
        );
        let (_, read) = emulator.get_endpoint(&group, &channel, endpoint).await;
        for (projection, body) in [("the update", &cleared), ("the read", &read)] {
            assert_eq!(
                at(body, "/ForceEndpointErrorConfiguration"),
                Value::Null,
                "case {label:?}: {projection} must report no failover settings after an \
                 update that omits them, got {body}"
            );
        }
    }
}

// =============================================================================
// Where inside the manifest a player may START: `StartTag.TimeOffset` against the two
// durations the same write materialises
// =============================================================================

/// The manifest duration the service applies to a manifest configuration that names no
/// `ManifestWindowSeconds` (`state::DEFAULT_MANIFEST_WINDOW_SECONDS`), and the segment
/// target duration it applies to an endpoint whose write carries no
/// `SegmentDurationSeconds` (`state::DEFAULT_SEGMENT_DURATION_SECONDS`) — the two durations
/// an EXT-X-START offset is judged against when the request names neither.
const APPLIED_MANIFEST_WINDOW: f64 = 60.0;
const APPLIED_SEGMENT_DURATION: f64 = 6.0;

/// The headroom `StartTag$TimeOffset`'s own doc keeps between the offset and the edge of
/// the manifest: a positive offset stays below "the configured manifest duration minus
/// three times the configured segment target duration", and the absolute value of a
/// negative one above "three times the configured segment target duration"
/// (`smithy_query(query="doc", shape="StartTag", member="TimeOffset")`).
const SEGMENT_MULTIPLE: f64 = 3.0;

/// The ceiling a positive offset stays under, and the floor a negative offset's absolute
/// value stays over, for the service's own durations: 60 - 3*6 and 3*6.
const APPLIED_CEILING: f64 = APPLIED_MANIFEST_WINDOW - SEGMENT_MULTIPLE * APPLIED_SEGMENT_DURATION;
const APPLIED_FLOOR: f64 = SEGMENT_MULTIPLE * APPLIED_SEGMENT_DURATION;

/// The published bounds of the two durations the rule reads: `ManifestWindowSeconds` is
/// `@range` min 30 with no maximum, and `Segment$SegmentDurationSeconds` is `@range(1, 30)`
/// (`smithy_query(query="shape", shape="CreateHlsManifestConfiguration,Segment")`).
const MIN_MANIFEST_WINDOW: i64 = 30;
const MIN_SEGMENT_DURATION: i64 = 1;
const MAX_SEGMENT_DURATION: i64 = 30;

/// The `ValidationExceptionType` the model declares for an EXT-X-START offset the
/// endpoint's durations cannot carry.
const START_TAG_OFFSET_INVALID: &str = "START_TAG_TIME_OFFSET_INVALID";

/// The two request members whose manifest shapes declare a `StartTag` at all — EXT-X-START
/// is an HLS playlist tag, and neither `CreateDashManifestConfiguration` nor
/// `CreateMssManifestConfiguration` carries the member.
const START_TAG_FAMILIES: [&str; 2] = ["HlsManifests", "LowLatencyHlsManifests"];

/// One manifest configuration carrying an EXT-X-START tag: the offset, and the manifest
/// window the row names for it (`None` leaves the service to apply its own).
fn manifest_with_offset(name: &str, time_offset: f64, window: Option<i64>) -> Value {
    let mut manifest = json!({
        "ManifestName": name,
        "StartTag": {"TimeOffset": time_offset, "Precise": true},
    });
    if let Some(window) = window {
        manifest["ManifestWindowSeconds"] = json!(window);
    }
    manifest
}

/// A `CreateOriginEndpoint` / `UpdateOriginEndpoint` body publishing `manifests` in one of
/// the two families that carry a start tag, with the endpoint's segment duration when the
/// row names one.
fn endpoint_with_start_tags(family: &str, manifests: Vec<Value>, duration: Option<i64>) -> Value {
    let mut body = json!({"ContainerType": "CMAF"});
    body[family] = Value::Array(manifests);
    if let Some(duration) = duration {
        body["Segment"] = json!({"SegmentDurationSeconds": duration});
    }
    body
}

/// One offset row: the body a write submits, and the member path the refusal has to name
/// (`None` for an offset the durations admit).
struct OffsetCase {
    label: &'static str,
    body: Value,
    refused_at: Option<&'static str>,
}

/// The rows span what the rule generalises over: the SIGN of the offset (positive, zero,
/// negative), each published bound of the relation and one step past it, whether the
/// manifest window and the segment duration are submitted or service-applied, both
/// published ends of the segment duration's range and the published minimum of the window,
/// which manifest family carries the tag, how many manifests the family lists, and which
/// position in that list carries the offending tag.
fn offset_cases() -> Vec<OffsetCase> {
    vec![
        OffsetCase {
            label: "a positive offset just under the ceiling the applied durations leave",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", APPLIED_CEILING - 0.5, None)],
                None,
            ),
            refused_at: None,
        },
        OffsetCase {
            label: "a positive offset exactly at that ceiling",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", APPLIED_CEILING, None)],
                None,
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "a positive offset far past that ceiling",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", 1000.0, None)],
                None,
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            // Neither half of the doc's rule constrains it: the playlist simply starts at
            // its first segment, which every manifest can do.
            label: "an offset of zero",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", 0.0, None)],
                None,
            ),
            refused_at: None,
        },
        OffsetCase {
            label: "a negative offset just past three applied segment durations",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", -(APPLIED_FLOOR + 0.5), None)],
                None,
            ),
            refused_at: None,
        },
        OffsetCase {
            label: "a negative offset of exactly three applied segment durations",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", -APPLIED_FLOOR, None)],
                None,
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "a negative offset inside three applied segment durations",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", -1.0, None)],
                None,
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "a negative offset just inside the applied manifest duration",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", -(APPLIED_MANIFEST_WINDOW - 0.5), None)],
                None,
            ),
            refused_at: None,
        },
        OffsetCase {
            label: "a negative offset of exactly the applied manifest duration",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", -APPLIED_MANIFEST_WINDOW, None)],
                None,
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "a negative offset past the applied manifest duration",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", -1000.0, None)],
                None,
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            // A window the manifest names moves the ceiling with it: 300 - 3*6 = 282.
            label: "a positive offset just under the ceiling a named window leaves",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset(
                    "index",
                    300.0 - SEGMENT_MULTIPLE * APPLIED_SEGMENT_DURATION - 0.5,
                    Some(300),
                )],
                None,
            ),
            refused_at: None,
        },
        OffsetCase {
            label: "a positive offset exactly at the ceiling a named window leaves",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset(
                    "index",
                    300.0 - SEGMENT_MULTIPLE * APPLIED_SEGMENT_DURATION,
                    Some(300),
                )],
                None,
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            // And a segment duration the endpoint names moves it the other way:
            // 120 - 3*30 = 30.
            label: "a positive offset just under the ceiling the largest segment duration \
                    leaves",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset(
                    "index",
                    120.0 - SEGMENT_MULTIPLE * MAX_SEGMENT_DURATION as f64 - 0.5,
                    Some(120),
                )],
                Some(MAX_SEGMENT_DURATION),
            ),
            refused_at: None,
        },
        OffsetCase {
            label: "a positive offset exactly at the ceiling the largest segment duration \
                    leaves",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset(
                    "index",
                    120.0 - SEGMENT_MULTIPLE * MAX_SEGMENT_DURATION as f64,
                    Some(120),
                )],
                Some(MAX_SEGMENT_DURATION),
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            // The smallest segment duration the member admits leaves the most room:
            // 60 - 3*1 = 57.
            label: "a positive offset just under the ceiling the smallest segment duration \
                    leaves",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset(
                    "index",
                    APPLIED_MANIFEST_WINDOW - SEGMENT_MULTIPLE * MIN_SEGMENT_DURATION as f64 - 0.5,
                    None,
                )],
                Some(MIN_SEGMENT_DURATION),
            ),
            refused_at: None,
        },
        OffsetCase {
            // The smallest window the member admits with the largest segment duration
            // leaves room for no offset at all: the ceiling is 30 - 90 and the floor, 90,
            // is already past the window.
            label: "a positive offset where the published bounds leave no room at all",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset("index", 0.5, Some(MIN_MANIFEST_WINDOW))],
                Some(MAX_SEGMENT_DURATION),
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "a negative offset where the published bounds leave no room at all",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![manifest_with_offset(
                    "index",
                    -(SEGMENT_MULTIPLE * MAX_SEGMENT_DURATION as f64 + 0.5),
                    Some(MIN_MANIFEST_WINDOW),
                )],
                Some(MAX_SEGMENT_DURATION),
            ),
            refused_at: Some("hlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "a low-latency HLS manifest's offset under the applied ceiling",
            body: endpoint_with_start_tags(
                "LowLatencyHlsManifests",
                vec![manifest_with_offset("ll", APPLIED_CEILING - 0.5, None)],
                None,
            ),
            refused_at: None,
        },
        OffsetCase {
            label: "a low-latency HLS manifest's offset past the applied ceiling",
            body: endpoint_with_start_tags(
                "LowLatencyHlsManifests",
                vec![manifest_with_offset("ll", 1000.0, None)],
                None,
            ),
            refused_at: Some("lowLatencyHlsManifests.1.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "the third manifest of a list carrying the offending offset",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![
                    manifest_with_offset("first", 1.0, None),
                    manifest_with_offset("second", -APPLIED_MANIFEST_WINDOW + 0.5, None),
                    manifest_with_offset("third", 1000.0, None),
                ],
                None,
            ),
            refused_at: Some("hlsManifests.3.member.startTag.timeOffset"),
        },
        OffsetCase {
            // Each manifest is judged against its OWN window: 200 is inside the ceiling of
            // a 300-second manifest and past the ceiling of a 60-second one.
            label: "two manifests judged against their own windows",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![
                    manifest_with_offset("wide", 200.0, Some(300)),
                    manifest_with_offset("narrow", 200.0, None),
                ],
                None,
            ),
            refused_at: Some("hlsManifests.2.member.startTag.timeOffset"),
        },
        OffsetCase {
            label: "both start-tag families carrying an offset the durations admit",
            body: {
                let mut body = endpoint_with_start_tags(
                    "HlsManifests",
                    vec![manifest_with_offset("hls", 1.0, None)],
                    None,
                );
                body["LowLatencyHlsManifests"] =
                    json!([manifest_with_offset("ll", -(APPLIED_FLOOR + 1.0), None)]);
                body
            },
            refused_at: None,
        },
        OffsetCase {
            label: "a manifest that carries no start tag at all",
            body: endpoint_with_start_tags(
                "HlsManifests",
                vec![json!({"ManifestName": "index"})],
                None,
            ),
            refused_at: None,
        },
    ]
}

/// Every start tag the request submitted, as the body reports it back: one entry per
/// manifest of either start-tag family that carried a tag.
fn submitted_start_tags(body: &Value) -> Vec<(String, Value)> {
    let mut tags = Vec::new();
    for family in START_TAG_FAMILIES {
        let Some(manifests) = body.get(family).and_then(Value::as_array) else {
            continue;
        };
        for (index, manifest) in manifests.iter().enumerate() {
            if let Some(tag) = manifest.get("StartTag") {
                tags.push((format!("/{family}/{index}/StartTag"), tag.clone()));
            }
        }
    }
    tags
}

/// Assert that `reported` carries exactly the start tags `submitted` asked for.
fn assert_start_tags_reported(label: &str, projection: &str, submitted: &Value, reported: &Value) {
    for (pointer, expected) in submitted_start_tags(submitted) {
        let actual = at(reported, &pointer);
        assert_eq!(
            actual, expected,
            "case {label:?}: {projection} {pointer} expected {expected}, got {actual}"
        );
    }
}

/// RULE, on the create — a manifest's EXT-X-START time offset is judged against the
/// manifest duration and the segment target duration the SAME write materialises for the
/// endpoint, whether the request named them or the service applied its own: a positive
/// offset has to be smaller than the manifest duration less three segment durations, and
/// the absolute value of a negative one has to be larger than three segment durations and
/// smaller than the manifest duration. An offset outside that is refused with the model's
/// own discriminator, at the member path the tag sits at, and nothing is minted; one inside
/// it is stored and read back unchanged.
#[tokio::test]
async fn a_manifests_start_tag_offset_stays_inside_the_endpoints_durations() {
    let emulator = Emulator::new();

    for (index, case) in offset_cases().into_iter().enumerate() {
        let label = case.label;
        let group = format!("start-tag-group-{index}");
        let channel = format!("start-tag-channel-{index}");
        let endpoint = format!("start-tag-endpoint-{index}");
        parent_chain(
            &emulator,
            label,
            &group,
            &channel,
            channel_body(Some("CMAF")),
        )
        .await;

        let (status, created) = emulator
            .create_endpoint(&group, &channel, &endpoint, case.body.clone())
            .await;

        if let Some(member) = case.refused_at {
            assert_refused(label, status, &created, START_TAG_OFFSET_INVALID, member);
            let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
            assert_eq!(
                status, 404,
                "case {label:?}: a refused create must mint nothing, got {status} {read}"
            );
            continue;
        }
        assert_eq!(
            status, 200,
            "case {label:?}: CreateOriginEndpoint expected 200, got {status} {created}"
        );
        let (status, read) = emulator.get_endpoint(&group, &channel, &endpoint).await;
        assert_eq!(
            status, 200,
            "case {label:?}: GetOriginEndpoint expected 200, got {status} {read}"
        );
        for (projection, body) in [("the create", &created), ("the read", &read)] {
            assert_start_tags_reported(label, projection, &case.body, body);
        }
    }
}

/// RULE, through the update — `UpdateOriginEndpoint` writes the whole manifest set and the
/// segment configuration, so it reads the same bound off the durations IT materialises: an
/// offset outside them is refused with the endpoint (and its entity tag) left exactly as it
/// was, while the same offset becomes acceptable once the update names durations that admit
/// it.
#[tokio::test]
async fn an_update_reads_the_same_start_tag_offset_bound() {
    let emulator = Emulator::new();
    let group = "start-tag-update-group";
    let channel = "start-tag-update-channel";
    let endpoint = "start-tag-update-endpoint";
    parent_chain(
        &emulator,
        "the update's parents",
        group,
        channel,
        channel_body(Some("CMAF")),
    )
    .await;

    let created_body = endpoint_with_start_tags(
        "HlsManifests",
        vec![manifest_with_offset("index", 1.0, None)],
        None,
    );
    let (status, created) = emulator
        .create_endpoint(group, channel, endpoint, created_body.clone())
        .await;
    assert_eq!(
        status, 200,
        "CreateOriginEndpoint expected 200, got {status} {created}"
    );

    // The offset the applied durations cannot carry: 200 is past 60 - 3*6.
    let refused_body = endpoint_with_start_tags(
        "HlsManifests",
        vec![manifest_with_offset("index", 200.0, None)],
        None,
    );
    let (status, answer) = emulator
        .update_endpoint(group, channel, endpoint, refused_body.clone(), &[])
        .await;
    assert_refused(
        "an update whose offset the applied durations cannot carry",
        status,
        &answer,
        START_TAG_OFFSET_INVALID,
        "hlsManifests.1.member.startTag.timeOffset",
    );
    let (status, read) = emulator.get_endpoint(group, channel, endpoint).await;
    assert_eq!(
        status, 200,
        "the endpoint must still be readable, got {status} {read}"
    );
    assert_eq!(
        read["ETag"], created["ETag"],
        "a refused update must not rotate the entity tag, got {read}"
    );
    assert_start_tags_reported(
        "a refused update",
        "the read",
        &created_body,
        &read,
    );

    // The SAME offset under a window this update names: 300 - 3*6 leaves room for it.
    let accepted_body = endpoint_with_start_tags(
        "HlsManifests",
        vec![manifest_with_offset("index", 200.0, Some(300))],
        None,
    );
    let (status, updated) = emulator
        .update_endpoint(group, channel, endpoint, accepted_body.clone(), &[])
        .await;
    assert_eq!(
        status, 200,
        "UpdateOriginEndpoint expected 200, got {status} {updated}"
    );
    let (status, read) = emulator.get_endpoint(group, channel, endpoint).await;
    assert_eq!(
        status, 200,
        "GetOriginEndpoint expected 200, got {status} {read}"
    );
    for (projection, body) in [("the update", &updated), ("the read", &read)] {
        assert_start_tags_reported(
            "an update whose window admits the offset",
            projection,
            &accepted_body,
            body,
        );
    }
}

