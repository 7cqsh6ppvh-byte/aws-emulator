// SPDX-License-Identifier: CC0-1.0

//! A time-window bound a client takes from an instant this service REPORTED, end to end
//! over the wire and over the number the wire carries.
//!
//! The rule pinned here: a reported instant survives the round trip through a client only
//! down to the resolution the wire carries it at — an epoch-seconds number a client holds
//! as a 64-bit float, whose nearest representable value sits a fraction of a microsecond
//! ABOVE or BELOW the instant it was given, and for an instant on a millisecond boundary
//! on either side of that boundary. A window bound a client read off a reported instant
//! therefore selects the item it came from whichever side of it the client's number landed
//! on, while a bound a whole resolution step away names a different instant and selects
//! nothing.
//!
//! Two suites' worth of rows, differing along what the rule generalises over:
//!
//! 1. over the wire: which item of a recorded history the bound was taken from, and how
//!    far and in which direction the client's number sits from it (nothing, half a
//!    microsecond either way — the float wobble — and two milliseconds either way, which
//!    is past the resolution and must NOT select);
//! 2. over the number: the sub-second part of the instant the client reads back, from one
//!    exactly on a millisecond boundary (the case the wobble can push across it) through
//!    microsecond- and nanosecond-precision instants to one a nanosecond short of the next
//!    boundary — each asserted to come back inside the window built from it.
//!
//! The sibling `recorded_resource_config_history` suite pins the same rule on the exact
//! number the wire reported.

use std::time::Duration;

use aws_smithy_types::DateTime;
use serde_json::{json, Value};

use crate::config_setup_and_rule_loop::{recorder_request, Emulator, ROLE_ARN};
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    window_from_nanos, window_to_nanos,
};

/// The operation under test.
const HISTORY: &str = "GetResourceConfigHistory";

/// The name Config assigns a configuration recorder created without one.
const RECORDER: &str = "default";

/// The resource type the states are recorded under, an entry of
/// `com.amazonaws.configservice#ResourceType`.
const EC2_VOLUME: &str = "AWS::EC2::Volume";

/// How many states of the resource the rows select from.
const REVISIONS: usize = 3;

/// How long one recording is spaced from the next, so each state is captured at its own
/// instant: a row names ONE state by its capture instant, which needs the instants to
/// differ by more than the resolution a window is matched at.
const BETWEEN_RECORDINGS: Duration = Duration::from_millis(5);

/// The resolution an instant this service reports is read back at, in seconds: the
/// millisecond AWS reports an instant at.
const REPORTED_RESOLUTION: f64 = 0.001;

/// The `PutResourceConfig` body recording `configuration` for one resource.
fn resource_config(resource_id: &str, configuration: &str) -> Value {
    json!({
        "ResourceType": EC2_VOLUME,
        "SchemaVersionId": "00000000-0000-0000-0000-000000000001",
        "ResourceId": resource_id,
        "ResourceName": resource_id,
        "Configuration": configuration,
    })
}

/// The configuration document the `revision`-th state records.
fn configuration(revision: usize) -> String {
    json!({ "revision": revision }).to_string()
}

/// An emulator whose configuration recorder is RECORDING, holding [`REVISIONS`] states of
/// one resource, each captured at its own instant.
async fn recorded_history(resource_id: &str) -> Emulator {
    let emulator = Emulator::new();
    emulator
        .ok(
            "PutConfigurationRecorder",
            &recorder_request(json!({ "roleARN": ROLE_ARN })),
        )
        .await;
    emulator
        .ok(
            "PutDeliveryChannel",
            &json!({ "DeliveryChannel": { "s3BucketName": "config-bucket" } }),
        )
        .await;
    emulator
        .ok(
            "StartConfigurationRecorder",
            &json!({ "ConfigurationRecorderName": RECORDER }),
        )
        .await;
    for revision in 0..REVISIONS {
        if revision > 0 {
            tokio::time::sleep(BETWEEN_RECORDINGS).await;
        }
        emulator
            .ok(
                "PutResourceConfig",
                &resource_config(resource_id, &configuration(revision)),
            )
            .await;
    }
    emulator
}

/// One history read, with the `extra` members the row adds.
async fn history(emulator: &Emulator, resource_id: &str, extra: Value) -> Value {
    let mut request = json!({ "resourceType": EC2_VOLUME, "resourceId": resource_id });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        request[member] = value;
    }
    emulator.ok(HISTORY, &request).await
}

/// The `configuration` document of each reported item, in the order reported.
fn configurations(case: &str, body: &Value) -> Vec<String> {
    body["configurationItems"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected configurationItems, got {body}"))
        .iter()
        .map(|item| {
            item["configuration"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a configuration, got {item}"))
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_window_bound_a_client_read_off_a_reported_instant_selects_the_item_it_came_from() {
    let resource_id = "vol-window-round-trip";
    let emulator = recorded_history(resource_id).await;

    // The instants the history reports, as the epoch-seconds numbers a client holds,
    // oldest first — so index `revision` is the state recording that revision.
    let body = history(&emulator, resource_id, json!({ "chronologicalOrder": "Forward" })).await;
    let reported: Vec<f64> = body["configurationItems"]
        .as_array()
        .unwrap_or_else(|| panic!("expected a history to take the bounds from, got {body}"))
        .iter()
        .map(|item| {
            item["configurationItemCaptureTime"]
                .as_f64()
                .unwrap_or_else(|| panic!("expected an item capture time, got {item}"))
        })
        .collect();
    assert_eq!(
        reported.len(),
        REVISIONS,
        "expected one reported instant per recorded state, got {body}"
    );

    // (what the client's number does, how far it sits from the reported instant, whether
    // it still names that instant).
    let offsets: [(&str, f64, bool); 5] = [
        ("the number exactly as reported", 0.0, true),
        (
            "half a microsecond above it, a float round trip up",
            0.000_000_5,
            true,
        ),
        (
            "half a microsecond below it, a float round trip down",
            -0.000_000_5,
            true,
        ),
        (
            "two milliseconds above it, past the resolution",
            2.0 * REPORTED_RESOLUTION,
            false,
        ),
        (
            "two milliseconds below it, past the resolution",
            -2.0 * REPORTED_RESOLUTION,
            false,
        ),
    ];

    for (revision, at) in reported.iter().enumerate() {
        for (offset_case, offset, selects) in offsets {
            let case = format!("the state recording revision {revision}, with {offset_case}");
            let bound = at + offset;
            let expected: Vec<String> = match selects {
                true => vec![configuration(revision)],
                false => Vec::new(),
            };
            // Both ends of the window at the same bound: the window is the one
            // millisecond that bound names, so what it selects is exactly the item
            // captured in it.
            let body = history(
                &emulator,
                resource_id,
                json!({ "earlierTime": bound, "laterTime": bound }),
            )
            .await;
            let got = configurations(&case, &body);
            assert_eq!(
                got, expected,
                "case {case:?}: a bound of {bound} against the reported {at} must select \
                 {expected:?}, got {got:?} in {body}"
            );
        }
    }
}

/// The same rule over the NUMBER rather than over the wire: whatever the sub-second part
/// of an instant this service holds, the window built from the epoch-seconds number a
/// client reads it back as still contains that instant.
///
/// The rows span the sub-second part, including the millisecond-aligned instant whose
/// float the client can hold a hair BELOW the boundary — the case a window that merely
/// truncated the bound would open one millisecond early and select nothing.
#[test]
fn a_bound_read_back_as_an_epoch_seconds_number_still_contains_the_instant_it_names() {
    // (what the sub-second part is, the whole seconds, the nanoseconds within the second).
    let instants: [(&str, i64, u32); 8] = [
        ("on a millisecond boundary", 1_796_064_067, 953_000_000),
        ("on a second boundary", 1_796_064_068, 0),
        ("one nanosecond past a millisecond", 1_796_064_067, 953_000_001),
        (
            "one nanosecond short of a millisecond",
            1_796_064_067,
            952_999_999,
        ),
        ("microsecond precision", 1_796_064_805, 617_915_000),
        ("nanosecond precision", 1_796_064_805, 617_915_613),
        ("the first nanosecond of a second", 1_796_064_806, 1),
        ("the last nanosecond of a second", 1_796_064_806, 999_999_999),
    ];

    for (case, secs, nanos) in instants {
        let held = i128::from(secs) * 1_000_000_000 + i128::from(nanos);
        // What the wire carries and what a client sends back: the instant as an
        // epoch-seconds number, re-read as the instant a request carries.
        let reported = DateTime::from_secs_and_nanos(secs, nanos).as_secs_f64();
        let bound = DateTime::from_secs_f64(reported);
        let (from, to) = (window_from_nanos(bound), window_to_nanos(bound));
        assert!(
            from <= held && held <= to,
            "case {case:?}: an instant at {held} ns reported as {reported} must fall inside the \
             window [{from}, {to}] a bound read off that number opens"
        );
        // And the window is still the resolution it is matched at, not an open interval:
        // an instant two milliseconds either side of the bound is outside it. Two, not
        // one, because a bound within the slack of a millisecond boundary legitimately
        // names the millisecond on either side of it.
        for away in [-2_000_000_i128, 2_000_000] {
            assert!(
                !(from <= held + away && held + away <= to),
                "case {case:?}: an instant {away} ns from {held} is past the millisecond the \
                 bound names, so it must fall outside the window [{from}, {to}]"
            );
        }
    }
}
