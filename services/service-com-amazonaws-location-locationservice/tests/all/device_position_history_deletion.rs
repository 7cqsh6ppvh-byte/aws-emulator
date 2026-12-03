// SPDX-License-Identifier: CC0-1.0

//! `BatchDeleteDevicePositionHistory`: what a batch delete forgets, what it leaves
//! alone, and how it answers for a name it holds nothing for.
//!
//! RULE: a batch position-history delete forgets every sample the named tracker
//! holds for each device named in `DeviceIds` and leaves every other device, every
//! other tracker and the tracker resource itself untouched; a device the tracker
//! holds no samples for is ACCEPTED, because the request asks for a state that
//! device is already in, so the required `Errors` list carries only the entries that
//! failed to delete — for a well-formed request against an existing tracker, none.
//! An unknown tracker is a `ResourceNotFoundException`. Source:
//! `smithy_query(query="operation",operation="BatchDeleteDevicePositionHistory")` —
//! "Deletes the position history of one or more devices from a tracker resource",
//! whose `Errors` member "Contains error details for each device history that failed
//! to delete", with `DeviceIds` a `len 1..100` list of `Id` and `TrackerName` the
//! URI label. Because the delete persists, every later read is answered from a
//! tracker the samples are gone from: the latest-position read answers 404
//! `ResourceNotFoundException`, naming that shape bare in `x-amzn-errortype` and
//! stating the sentence this service words a device with no records with, while the
//! history read — whose tracker and device still resolve — answers 200 with its
//! required `DevicePositions` as the EMPTY list, however often either is repeated.
//!
//! The tables span what the rule generalises over: how many devices one request
//! names (one, several, every device the tracker holds), whether a named device
//! holds samples at all (known, unknown, a mix), whether a name repeats inside one
//! batch, how many samples the deleted device held (one, several), and the batch's
//! size at its published bound and one entry past it.
//!
//! Every call goes through `MultiServiceRouter::dispatch` via the shared harness, so
//! each one is a separate HTTP request against one shared engine: a sample that is
//! gone after the delete call is gone from PERSISTED state, and one that survives
//! survived there.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, emulator, iso_millis, millis_of, wire_time, Answer};
// The one assertion both delete suites of this crate make about a read issued
// after a delete.
use crate::reads_after_a_delete::{assert_read_as_gone, REPEATED_READS};

/// The tracker the seeded fixture lives under.
const TRACKER: &str = "delete-tracker";

/// A second tracker holding the SAME device ids, so a delete addressed to one
/// tracker can be shown not to reach the other.
const OTHER_TRACKER: &str = "other-tracker";

/// The seeded devices and the sample instants each one holds, oldest first.
///
/// The ids span the shapes `Id`'s `^[-._\p{L}\p{N}]+$` admits (a hyphen, a dot, an
/// underscore), and the sample counts differ so a delete is asserted for a device
/// holding one sample and for devices holding several. The instants are a minute
/// apart, which is wider than the 30-second interval the
/// `BatchUpdateDevicePosition` doc states a `TimeBased` tracker — this service's
/// default `PositionFiltering` — stores at most one position per, so every seeded
/// sample survives the write.
const SEEDED: [(&str, &[&str]); 3] = [
    (
        "fleet-alpha",
        &[
            "2024-05-01T00:00:00Z",
            "2024-05-01T00:01:00Z",
            "2024-05-01T00:02:00Z",
        ],
    ),
    (
        "fleet.beta",
        &["2024-05-01T00:00:00Z", "2024-05-01T00:01:00Z"],
    ),
    ("fleet_gamma", &["2024-05-01T00:00:00Z"]),
];

/// Largest `DeviceIds` batch the API admits: the `DeviceIdsList` shape is
/// `len 1..100`
/// (`smithy_query(query="shape",shape="DeviceIdsList")`).
const MAX_DEVICE_IDS: usize = 100;

/// The sentence a latest-position read states when it RESOLVED its tracker and the
/// device holds no samples: entirely fixed text, carrying no request value. Written
/// out here rather than read off the crate, so a reworded constant fails this suite
/// instead of moving with it.
const NO_POSITION_RECORDS: &str = "records not found for given deviceId";

// How often a post-delete read is repeated lives beside the assertion that reads
// it, in `crate::reads_after_a_delete`, so both delete suites repeat it the same
// number of times.

/// A window wide enough to cover every seeded instant, so a history read reports
/// everything the tracker holds for the device rather than a slice of it.
const WINDOW_START: &str = "2024-01-01T00:00:00Z";
const WINDOW_END: &str = "2025-01-01T00:00:00Z";

async fn create_tracker(router: &MultiServiceRouter, name: &str) {
    let answer = call(
        router,
        "POST",
        "/tracking/v0/trackers",
        Some(json!({ "TrackerName": name })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "CreateTracker {name:?}: expected 200, got {} {}",
        answer.status, answer.body
    );
}

/// Write one sample per `(device, instant)` pair, each at its own position so no
/// filtering mode has a reason to drop it, asserting every write was served.
async fn seed(router: &MultiServiceRouter, tracker: &str) {
    for (device_index, (device, instants)) in SEEDED.iter().enumerate() {
        for (sample_index, instant) in instants.iter().enumerate() {
            let longitude = -122.0 + (device_index as f64) + (sample_index as f64) * 0.1;
            let answer = call(
                router,
                "POST",
                &format!("/tracking/v0/trackers/{tracker}/positions"),
                Some(json!({
                    "Updates": [{
                        "DeviceId": device,
                        "SampleTime": wire_time(instant),
                        "Position": [longitude, 47.6],
                    }],
                })),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "seeding {device:?}@{instant:?}: expected 200, got {} {}",
                answer.status, answer.body
            );
            let errors = answer
                .json()
                .get("Errors")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert!(
                errors.is_empty(),
                "seeding {device:?}@{instant:?}: expected no per-entry errors, got {errors:?}"
            );
        }
    }
}

/// One emulator holding the seeded fixture under both trackers.
async fn seeded_emulator() -> MultiServiceRouter {
    let router = emulator();
    for tracker in [TRACKER, OTHER_TRACKER] {
        create_tracker(&router, tracker).await;
        seed(&router, tracker).await;
    }
    router
}

/// `BatchDeleteDevicePositionHistory`
/// (`POST /tracking/v0/trackers/{TrackerName}/delete-positions`).
async fn delete_history(router: &MultiServiceRouter, tracker: &str, device_ids: &[String]) -> Answer {
    call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/delete-positions"),
        Some(json!({ "DeviceIds": device_ids })),
    )
    .await
}

/// `GetDevicePositionHistory` (`POST …/devices/{DeviceId}/list-positions`) over a
/// window covering every seeded instant.
async fn position_history(router: &MultiServiceRouter, tracker: &str, device: &str) -> Answer {
    call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/devices/{device}/list-positions"),
        Some(json!({
            "StartTimeInclusive": wire_time(WINDOW_START),
            "EndTimeExclusive": wire_time(WINDOW_END),
        })),
    )
    .await
}

/// The sample instants the tracker still holds for `device`, read back through
/// `GetDevicePositionHistory`.
async fn held_sample_times(router: &MultiServiceRouter, tracker: &str, device: &str) -> Vec<i64> {
    let answer = position_history(router, tracker, device).await;
    assert_eq!(
        answer.status, 200,
        "history of {device:?} under {tracker:?}: expected 200, got {} {}",
        answer.status, answer.body
    );
    let body = answer.json();
    body.get("DevicePositions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("history of {device:?}: expected a DevicePositions list, got {body}"))
        .iter()
        .map(|position| millis_of(position, "SampleTime"))
        .collect()
}

/// `GetDevicePosition` (`GET …/devices/{DeviceId}/positions/latest`) — the other
/// reader of a device's stored samples, so a delete is proven against both.
async fn latest_position(router: &MultiServiceRouter, tracker: &str, device: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/tracking/v0/trackers/{tracker}/devices/{device}/positions/latest"),
        None,
    )
    .await
}

/// The `Errors` list of a batch answer: required, so present on every 200.
fn reported_errors(case: &str, answer: &Answer) -> Vec<Value> {
    let body = answer.json();
    body.get("Errors")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Errors list, got {body}"))
        .clone()
}

/// The instants `device` was seeded with, as epoch millis.
fn seeded_sample_times(device: &str) -> Vec<i64> {
    SEEDED
        .iter()
        .find(|(name, _)| *name == device)
        .map(|(_, instants)| instants.iter().copied().map(iso_millis).collect())
        .unwrap_or_default()
}

/// Assert what each seeded device holds under `tracker` after a delete: the devices
/// in `deleted` hold nothing and are refused by the latest-position read, every
/// other seeded device still holds exactly the instants it was seeded with.
async fn assert_remaining(
    case: &str,
    router: &MultiServiceRouter,
    tracker: &str,
    deleted: &[&str],
) {
    for (device, _) in SEEDED {
        let held = held_sample_times(router, tracker, device).await;
        let latest = latest_position(router, tracker, device).await;
        if deleted.contains(&device) {
            assert!(
                held.is_empty(),
                "case {case:?}: {device:?} under {tracker:?} must hold no samples, got {held:?}"
            );
            assert_eq!(
                latest.status, 404,
                "case {case:?}: the latest position of the deleted {device:?} must be a 404, \
                 got {} {}",
                latest.status, latest.body
            );
            assert_eq!(
                latest.error_code(),
                "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException for {device:?}, got {}",
                latest.body
            );
        } else {
            let expected = seeded_sample_times(device);
            assert_eq!(
                held, expected,
                "case {case:?}: {device:?} under {tracker:?} must still hold {expected:?}, \
                 got {held:?}"
            );
            assert_eq!(
                latest.status, 200,
                "case {case:?}: the latest position of the untouched {device:?} must be served, \
                 got {} {}",
                latest.status, latest.body
            );
            assert_eq!(
                Some(millis_of(&latest.json(), "SampleTime")),
                expected.last().copied(),
                "case {case:?}: {device:?} must still report its newest seeded sample, got {}",
                latest.body
            );
        }
    }
}

/// One delete request: the ids it names, and the seeded devices whose history it
/// must have forgotten.
struct DeleteCase {
    case: &'static str,
    device_ids: Vec<String>,
    deleted: Vec<&'static str>,
}

/// The delete table. Rows differ along how many devices are named, whether each
/// named device holds samples, whether a name repeats, and how large the batch is.
fn delete_cases() -> Vec<DeleteCase> {
    let ids = |names: &[&str]| names.iter().map(|name| (*name).to_string()).collect();
    let mut cases = vec![
        DeleteCase {
            case: "one device holding several samples",
            device_ids: ids(&["fleet-alpha"]),
            deleted: vec!["fleet-alpha"],
        },
        DeleteCase {
            case: "one device holding a single sample",
            device_ids: ids(&["fleet_gamma"]),
            deleted: vec!["fleet_gamma"],
        },
        DeleteCase {
            case: "two of the three devices",
            device_ids: ids(&["fleet-alpha", "fleet.beta"]),
            deleted: vec!["fleet-alpha", "fleet.beta"],
        },
        DeleteCase {
            case: "every device the tracker holds",
            device_ids: ids(&["fleet-alpha", "fleet.beta", "fleet_gamma"]),
            deleted: vec!["fleet-alpha", "fleet.beta", "fleet_gamma"],
        },
        DeleteCase {
            case: "a device the tracker holds nothing for",
            device_ids: ids(&["never.seen"]),
            deleted: vec![],
        },
        DeleteCase {
            case: "several devices the tracker holds nothing for",
            device_ids: ids(&["never.seen", "also-unseen", "third_unseen"]),
            deleted: vec![],
        },
        DeleteCase {
            case: "a known device beside an unknown one",
            device_ids: ids(&["fleet.beta", "never.seen"]),
            deleted: vec!["fleet.beta"],
        },
        DeleteCase {
            case: "one device named twice in the same batch",
            device_ids: ids(&["fleet-alpha", "fleet-alpha"]),
            deleted: vec!["fleet-alpha"],
        },
    ];

    // The published bound: a batch of exactly `MAX_DEVICE_IDS` entries, one of them
    // a device the tracker holds samples for.
    let mut at_bound: Vec<String> = (1..MAX_DEVICE_IDS)
        .map(|index| format!("bulk-{index}"))
        .collect();
    at_bound.push("fleet.beta".to_string());
    cases.push(DeleteCase {
        case: "a batch at the published maximum of 100 ids",
        device_ids: at_bound,
        deleted: vec!["fleet.beta"],
    });
    cases
}

#[tokio::test]
async fn a_batch_delete_forgets_every_named_device_and_leaves_the_rest_alone() {
    for DeleteCase {
        case,
        device_ids,
        deleted,
    } in delete_cases()
    {
        let router = seeded_emulator().await;

        let answer = delete_history(&router, TRACKER, &device_ids).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} {}",
            answer.status, answer.body
        );
        let errors = reported_errors(case, &answer);
        assert!(
            errors.is_empty(),
            "case {case:?}: nothing failed to delete, so Errors must be empty, got {errors:?}"
        );

        assert_remaining(case, &router, TRACKER, &deleted).await;
        // The delete named ONE tracker, so the other tracker's identically named
        // devices keep every sample they hold.
        assert_remaining(case, &router, OTHER_TRACKER, &[]).await;
    }
}

#[tokio::test]
async fn deleting_the_same_history_twice_is_accepted_and_the_device_can_be_written_again() {
    // Idempotence, then a round trip: the second delete asks for the state the first
    // left, and a sample written after the delete is the only one the device holds —
    // so the delete forgot the history rather than hiding it from the reader.
    let router = seeded_emulator().await;
    let ids = vec!["fleet-alpha".to_string()];

    for attempt in 1..=2 {
        let answer = delete_history(&router, TRACKER, &ids).await;
        assert_eq!(
            answer.status, 200,
            "attempt {attempt}: expected 200, got {} {}",
            answer.status, answer.body
        );
        let errors = reported_errors(&format!("attempt {attempt}"), &answer);
        assert!(
            errors.is_empty(),
            "attempt {attempt}: expected no reported entries, got {errors:?}"
        );
        let held = held_sample_times(&router, TRACKER, "fleet-alpha").await;
        assert!(
            held.is_empty(),
            "attempt {attempt}: the device must hold no samples, got {held:?}"
        );
    }

    let rewritten = "2024-06-01T12:00:00Z";
    let written = call(
        &router,
        "POST",
        &format!("/tracking/v0/trackers/{TRACKER}/positions"),
        Some(json!({
            "Updates": [{
                "DeviceId": "fleet-alpha",
                "SampleTime": wire_time(rewritten),
                "Position": [-100.0, 10.0],
            }],
        })),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "re-writing after the delete: expected 200, got {} {}",
        written.status, written.body
    );
    let held = held_sample_times(&router, TRACKER, "fleet-alpha").await;
    assert_eq!(
        held,
        vec![iso_millis(rewritten)],
        "after the delete the device holds only the sample written since, got {held:?}"
    );
}

#[tokio::test]
async fn a_delete_against_an_unknown_tracker_is_refused_and_deletes_nothing() {
    // The tracker is the addressed resource, so a name no tracker is stored under is
    // a 404 — and the refusal leaves every other tracker's history where it was.
    let router = seeded_emulator().await;

    for (case, tracker) in [
        ("a name no tracker holds", "no-such-tracker"),
        ("a name differing only in case", "Delete-Tracker"),
    ] {
        let refused = delete_history(&router, tracker, &["fleet-alpha".to_string()]).await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected 404, got {} {}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {}",
            refused.body
        );
        let expected = format!("Tracker not found: {tracker}.");
        assert_eq!(
            refused.message(),
            expected,
            "case {case:?}: expected message {expected:?}, got {:?}",
            refused.message()
        );
        assert_remaining(case, &router, TRACKER, &[]).await;
    }
}

#[tokio::test]
async fn a_batch_past_the_published_bound_is_refused_and_deletes_nothing() {
    // One entry past `DeviceIdsList`'s `len 1..100`: a bad request, not a partial
    // delete, so nothing the tracker holds may be forgotten.
    let router = seeded_emulator().await;

    let mut too_many: Vec<String> = (0..MAX_DEVICE_IDS)
        .map(|index| format!("bulk-{index}"))
        .collect();
    too_many.push("fleet-alpha".to_string());
    assert_eq!(
        too_many.len(),
        MAX_DEVICE_IDS + 1,
        "the case must name one id past the bound, got {}",
        too_many.len()
    );

    let refused = delete_history(&router, TRACKER, &too_many).await;
    assert_eq!(
        refused.status, 400,
        "a batch of {} ids must be refused, got {} {}",
        too_many.len(),
        refused.status,
        refused.body
    );
    assert_remaining("past the bound", &router, TRACKER, &[]).await;
}

/// One row of the read-after-delete table: the device whose history the row
/// deletes, and how the delete batch that named it was composed.
struct ReadAfterDeleteCase {
    case: &'static str,
    /// A seeded device, so the row's reads are served before the delete. The seeded
    /// devices differ in how many samples they hold and in the punctuation their
    /// ids carry.
    device: &'static str,
    /// The `DeviceIds` the delete batch names, built around `device`.
    batch: Vec<String>,
}

/// The read-after-delete table. Rows differ along how many samples the deleted
/// device held (one, two, three) and where it sits in the delete batch: alone,
/// beside ids the tracker holds nothing for, named twice, and inside a batch filled
/// to the modelled maximum.
fn read_after_delete_cases() -> Vec<ReadAfterDeleteCase> {
    let owned = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
    let mut full: Vec<String> = (0..MAX_DEVICE_IDS - 1)
        .map(|index| format!("bulk-{index}"))
        .collect();
    full.insert(MAX_DEVICE_IDS / 2, "fleet.beta".to_string());

    vec![
        ReadAfterDeleteCase {
            case: "a device holding three samples, deleted alone",
            device: "fleet-alpha",
            batch: owned(&["fleet-alpha"]),
        },
        ReadAfterDeleteCase {
            case: "a device holding a single sample, deleted alone",
            device: "fleet_gamma",
            batch: owned(&["fleet_gamma"]),
        },
        ReadAfterDeleteCase {
            case: "the device beside ids the tracker holds nothing for",
            device: "fleet.beta",
            batch: owned(&["never.seen", "fleet.beta", "also-unseen"]),
        },
        ReadAfterDeleteCase {
            case: "the device named twice in one batch",
            device: "fleet-alpha",
            batch: owned(&["fleet-alpha", "fleet-alpha"]),
        },
        ReadAfterDeleteCase {
            case: "the device inside a batch filled to the modelled maximum",
            device: "fleet.beta",
            batch: full,
        },
    ]
}

/// RULE: the delete persists, so EVERY later read is answered from a tracker the
/// device's samples are gone from — the latest-position read answers 404 with its
/// shape named bare in `x-amzn-errortype` and the no-records sentence, and the
/// history read, whose tracker and device still resolve, answers 200 with the
/// required `DevicePositions` as the EMPTY list and no further page — and each
/// answers the same however often it is read, because a read changes nothing.
#[tokio::test]
async fn every_read_after_a_delete_states_the_no_records_sentence_and_stays_empty() {
    for ReadAfterDeleteCase {
        case,
        device,
        batch,
    } in read_after_delete_cases()
    {
        let router = seeded_emulator().await;

        // Both reads are served BEFORE the delete, so what they answer afterwards is
        // the delete's doing rather than a device that never held a sample.
        let before = latest_position(&router, TRACKER, device).await;
        assert_eq!(
            before.status, 200,
            "case {case:?}: the latest position must be served before the delete, got {} {}",
            before.status, before.body
        );
        assert_eq!(
            held_sample_times(&router, TRACKER, device).await,
            seeded_sample_times(device),
            "case {case:?}: the history must hold every seeded sample before the delete"
        );

        let deleted = delete_history(&router, TRACKER, &batch).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: BatchDeleteDevicePositionHistory must answer 200, got {} {}",
            deleted.status, deleted.body
        );

        for attempt in 1..=REPEATED_READS {
            assert_read_as_gone(
                &format!("{case} (read {attempt})"),
                &latest_position(&router, TRACKER, device).await,
                NO_POSITION_RECORDS,
            );

            // The tracker and the device still resolve for the history read: only
            // the samples are gone, so it is a 200 carrying the EMPTY list.
            let history = position_history(&router, TRACKER, device).await;
            assert_eq!(
                history.status, 200,
                "case {case:?} (read {attempt}): the history read must be served, got {} {}",
                history.status, history.body
            );
            let body = history.json();
            let left = body
                .get("DevicePositions")
                .and_then(Value::as_array)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a DevicePositions list, got {body}")
                });
            assert!(
                left.is_empty(),
                "case {case:?} (read {attempt}): the deleted history must project no positions, \
                 got {left:?}"
            );
            assert_eq!(
                body.get("NextToken"),
                None,
                "case {case:?} (read {attempt}): an empty history has no further page, got {}",
                history.body
            );
        }

        // Every other seeded device, and the other tracker's devices of the same
        // ids, still hold exactly what they were seeded with.
        assert_remaining(case, &router, TRACKER, &[device]).await;
        assert_remaining(case, &router, OTHER_TRACKER, &[]).await;
    }
}
