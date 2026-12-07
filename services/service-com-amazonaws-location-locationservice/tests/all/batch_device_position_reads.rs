// SPDX-License-Identifier: CC0-1.0

//! `BatchGetDevicePosition`: the devices a batch read reports, what each reported
//! entry carries, and the refusal a name no tracker is stored under earns, end to end
//! over the wire.
//!
//! RULE: a batch position read reports, for each device the request named that the
//! named tracker holds a sample for, that device's LAST KNOWN position — the sample
//! with the highest `SampleTime` — once, in the order the request named the devices;
//! a named device the tracker holds no sample for is reported nowhere, neither as a
//! position nor as an `Errors` entry, so the answer carries an empty `Errors` list
//! whatever was asked about and both lists are empty when no named device was ever
//! reported; a name no tracker is stored under is refused with the modelled
//! `ResourceNotFoundException`; and the read changes nothing a later caller sees.
//!
//! The entry members are the modelled ones:
//! `smithy_query(query="shape",shape="DevicePosition")` reports `DeviceId`,
//! `SampleTime`, `ReceivedTime`, `Position`, `Accuracy` and `PositionProperties`, so an
//! entry carries every member the stored sample has a value for and no other — which is
//! what makes a batch entry and the single-device read of the same device agree member
//! for member.
//!
//! The tables span what the rule generalises over: how many devices one request names
//! (one, several, every seeded one, the published maximum of ten), which of them the
//! tracker holds a sample for (all, some, none), the order they are named in (the seeded
//! order and its reverse), whether a device is named more than once, how many samples a
//! device holds and in which order they were written, and which optional members a
//! stored sample carries (an accuracy and properties, neither, an accuracy of zero).
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: a sample a batch read reports
//! survived from the write call because it was PERSISTED.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refused, call, emulator, iso_millis, millis_of, wire_time, Answer};

/// The tracker every seeded case reads under.
const TRACKER: &str = "batch-read-tracker";

/// The earlier instant every seeded device holds a sample at.
const EARLIER: &str = "2024-06-01T09:00:00Z";

/// The later one, 60 s after it — further apart than the 30 s interval a `TimeBased`
/// tracker stores at most one position in (the `BatchUpdateDevicePosition` doc:
/// "location data is stored at a maximum of one position per 30 second interval"), so
/// the tracker holds BOTH samples and this one is each device's last known position.
const LATER: &str = "2024-06-01T09:01:00Z";

/// One seeded device: the position it was at earlier, the position it is at now, and
/// the optional members its newest sample carries.
struct Seeded {
    /// Satisfies `Id`'s `^[-._\p{L}\p{N}]+$`.
    device: &'static str,
    older: [f64; 2],
    newest: [f64; 2],
    /// `PositionalAccuracy$Horizontal`, in metres, when the newest sample carries one.
    accuracy: Option<f64>,
    /// `PositionProperties` entries the newest sample carries, `PositionPropertyMap`
    /// being `len 0..4`.
    properties: &'static [(&'static str, &'static str)],
}

/// The devices the suite seeds, each holding two samples, differing in which optional
/// members their newest sample carries.
const SEEDED: [Seeded; 3] = [
    Seeded {
        device: "alpha",
        older: [10.0, 20.0],
        newest: [10.5, 20.5],
        accuracy: Some(12.5),
        properties: &[("driver", "ada"), ("route", "7")],
    },
    Seeded {
        device: "bravo.2",
        older: [-73.5, 40.25],
        newest: [-73.75, 40.5],
        accuracy: None,
        properties: &[],
    },
    Seeded {
        device: "charlie_3",
        older: [0.0, 0.0],
        newest: [1.0, -1.0],
        accuracy: Some(0.0),
        properties: &[("fleet", "north")],
    },
];

/// Device ids no update was ever sent for. Each satisfies `Id`'s
/// `^[-._\p{L}\p{N}]+$`.
const NEVER_REPORTED: [&str; 3] = ["zulu", "never.reported_9", "x"];

/// The largest `DeviceIds` batch the API accepts: the member is `@length` 1..10
/// (`smithy_query(query="operation",operation="BatchGetDevicePosition")`).
const LONGEST_ACCEPTED_BATCH: usize = 10;

/// The seeded device at `index`.
fn seeded(index: usize) -> &'static Seeded {
    &SEEDED[index]
}

/// The seeded entry for `device`, or `None` when the tracker holds nothing for it.
fn seeded_device(device: &str) -> Option<&'static Seeded> {
    SEEDED.iter().find(|row| row.device == device)
}

/// Create `name` as a `TimeBased` tracker — the mode whose interval both seeded
/// instants clear, so the tracker holds every sample the suite writes.
async fn create_tracker(router: &MultiServiceRouter, name: &str) {
    let created = call(
        router,
        "POST",
        "/tracking/v0/trackers",
        Some(json!({ "TrackerName": name, "PositionFiltering": "TimeBased" })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateTracker {name:?}: expected 200, got {} {}",
        created.status, created.body
    );
}

/// Write one batch of position updates, which must be accepted.
async fn batch_update(router: &MultiServiceRouter, tracker: &str, updates: Value) {
    let written = call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/positions"),
        Some(json!({ "Updates": updates })),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "BatchUpdateDevicePosition on {tracker:?}: expected 200, got {} {}",
        written.status, written.body
    );
}

/// One `BatchGetDevicePosition` call naming `device_ids`.
async fn batch_get(router: &MultiServiceRouter, tracker: &str, device_ids: &[&str]) -> Answer {
    call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/get-positions"),
        Some(json!({ "DeviceIds": device_ids })),
    )
    .await
}

/// The positions a served batch read reports, in the order it reported them, asserting
/// the answer is a served one carrying an EMPTY `Errors` list.
fn reported_positions(case: &str, answer: &Answer) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the batch read must be served, got {} {}",
        answer.status, answer.body
    );
    let body = answer.json();
    assert_eq!(
        body.get("Errors"),
        Some(&json!([])),
        "case {case:?}: nothing the request named failed, so Errors must be present and \
         empty, got {body}"
    );
    body.get("DevicePositions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: DevicePositions must be a list, got {body}"))
        .clone()
}

/// The device ids a served batch read reported, in order.
fn reported_devices(case: &str, answer: &Answer) -> Vec<String> {
    reported_positions(case, answer)
        .iter()
        .map(|position| {
            position
                .get("DeviceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: every reported position names its DeviceId, got {position}")
                })
                .to_string()
        })
        .collect()
}

/// The position a reported entry carries, as the `[longitude, latitude]` pair the
/// model's `Position` is (`len 2..2`).
fn reported_position(case: &str, entry: &Value) -> [f64; 2] {
    let position = entry
        .get("Position")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: an entry must carry a Position: {entry}"));
    assert_eq!(
        position.len(),
        2,
        "case {case:?}: a Position holds exactly 2 values, got {position:?}"
    );
    let axis = |index: usize| {
        position[index]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: Position[{index}] must be a number"))
    };
    [axis(0), axis(1)]
}

/// Stand up one emulator holding two samples for each [`SEEDED`] device under
/// [`TRACKER`].
///
/// The NEWEST samples are written first and the older ones after them, so the sample a
/// read reports is the one with the highest `SampleTime` rather than the last one that
/// arrived.
async fn seeded_emulator() -> MultiServiceRouter {
    let router = emulator();
    create_tracker(&router, TRACKER).await;

    let newest: Vec<Value> = SEEDED
        .iter()
        .map(|row| {
            let mut update = json!({
                "DeviceId": row.device,
                "SampleTime": wire_time(LATER),
                "Position": row.newest,
            });
            if let Some(horizontal) = row.accuracy {
                update["Accuracy"] = json!({ "Horizontal": horizontal });
            }
            if !row.properties.is_empty() {
                update["PositionProperties"] = Value::Object(
                    row.properties
                        .iter()
                        .map(|(key, value)| ((*key).to_string(), json!(value)))
                        .collect(),
                );
            }
            update
        })
        .collect();
    batch_update(&router, TRACKER, json!(newest)).await;

    let older: Vec<Value> = SEEDED
        .iter()
        .map(|row| {
            json!({
                "DeviceId": row.device,
                "SampleTime": wire_time(EARLIER),
                "Position": row.older,
            })
        })
        .collect();
    batch_update(&router, TRACKER, json!(older)).await;

    router
}

/// RULE: the batch read reports the last known position of each named device the
/// tracker holds one for, once, in the order the request named them, and reports a
/// named device it holds nothing for nowhere.
#[tokio::test]
async fn a_batch_read_reports_every_named_device_the_tracker_holds_and_omits_the_others() {
    let router = seeded_emulator().await;

    // The longest accepted batch, naming three seeded devices among ids no update was
    // ever sent for, so the published maximum is exercised as one of the rows.
    let mut longest: Vec<&str> = Vec::with_capacity(LONGEST_ACCEPTED_BATCH);
    longest.push(seeded(2).device);
    longest.push(NEVER_REPORTED[0]);
    longest.push(seeded(0).device);
    longest.push(NEVER_REPORTED[1]);
    longest.push(seeded(1).device);
    // `IdList`'s member pattern admits a digit-suffixed id, so the batch is padded to
    // its maximum with ids nothing was reported for.
    let padding: Vec<String> = (0..LONGEST_ACCEPTED_BATCH - longest.len())
        .map(|index| format!("pad.{index}"))
        .collect();
    longest.extend(padding.iter().map(String::as_str));

    let rows: Vec<(&str, Vec<&str>, Vec<&str>)> = vec![
        (
            "one device the tracker holds",
            vec![seeded(0).device],
            vec![seeded(0).device],
        ),
        (
            "every seeded device, in the seeded order",
            SEEDED.iter().map(|row| row.device).collect(),
            SEEDED.iter().map(|row| row.device).collect(),
        ),
        (
            "every seeded device, named the other way round",
            SEEDED.iter().rev().map(|row| row.device).collect(),
            SEEDED.iter().rev().map(|row| row.device).collect(),
        ),
        (
            "a held device and one never reported",
            vec![seeded(1).device, NEVER_REPORTED[0]],
            vec![seeded(1).device],
        ),
        (
            "devices never reported on either side of a held one",
            vec![NEVER_REPORTED[0], seeded(2).device, NEVER_REPORTED[1]],
            vec![seeded(2).device],
        ),
        (
            "only devices never reported",
            NEVER_REPORTED.to_vec(),
            Vec::new(),
        ),
        (
            "the same held device named twice",
            vec![seeded(0).device, seeded(0).device],
            vec![seeded(0).device],
        ),
        (
            "the same device never reported named twice",
            vec![NEVER_REPORTED[2], NEVER_REPORTED[2]],
            Vec::new(),
        ),
        (
            "a batch at the published maximum",
            longest,
            vec![seeded(2).device, seeded(0).device, seeded(1).device],
        ),
    ];

    for (case, named, expected) in rows {
        let answer = batch_get(&router, TRACKER, &named).await;
        let reported = reported_devices(case, &answer);
        assert_eq!(
            reported, expected,
            "case {case:?}: naming {named:?} must report {expected:?}, got {reported:?}"
        );

        // Each reported entry is the device's LAST KNOWN position: the newest sample's
        // instant and the position it was taken at, not the older sample's.
        for entry in reported_positions(case, &answer) {
            let device = entry["DeviceId"].as_str().unwrap_or_default().to_string();
            let row = seeded_device(&device).unwrap_or_else(|| {
                panic!("case {case:?}: {device:?} was never reported, so nothing may be \
                        reported for it: {entry}")
            });
            let sample_time = millis_of(&entry, "SampleTime");
            assert_eq!(
                sample_time,
                iso_millis(LATER),
                "case {case:?}: {device:?} must report its newest sample {LATER}, got {entry}"
            );
            assert_eq!(
                reported_position(case, &entry),
                row.newest,
                "case {case:?}: {device:?} must report the position of its newest sample, \
                 got {entry}"
            );
        }
    }
}

/// RULE: a reported entry carries every member the stored sample has a value for, and
/// omits the optional members it holds nothing for.
#[tokio::test]
async fn a_reported_entry_carries_the_members_the_stored_sample_holds() {
    let router = seeded_emulator().await;

    for row in &SEEDED {
        let case = format!("the entry for {:?}", row.device);
        let answer = batch_get(&router, TRACKER, &[row.device]).await;
        let positions = reported_positions(&case, &answer);
        let [entry] = positions.as_slice() else {
            panic!("case {case:?}: exactly one entry must be reported, got {positions:?}");
        };

        assert_eq!(
            entry.get("DeviceId").and_then(Value::as_str),
            Some(row.device),
            "case {case:?}: the entry names the device it reports, got {entry}"
        );
        assert_eq!(
            reported_position(&case, entry),
            row.newest,
            "case {case:?}: the entry carries the newest sample's position, got {entry}"
        );
        assert_eq!(
            millis_of(entry, "SampleTime"),
            iso_millis(LATER),
            "case {case:?}: the entry carries the newest sample's instant, got {entry}"
        );
        // `ReceivedTime` is stamped by the service when it accepted the update, so it
        // is asserted to be a modelled instant here and compared against the
        // single-device read of the same sample below.
        let received = millis_of(entry, "ReceivedTime");

        match row.accuracy {
            Some(horizontal) => assert_eq!(
                entry.get("Accuracy"),
                Some(&json!({ "Horizontal": horizontal })),
                "case {case:?}: the stored accuracy must be reported, got {entry}"
            ),
            None => assert_eq!(
                entry.get("Accuracy"),
                None,
                "case {case:?}: a sample stored with no accuracy reports no Accuracy \
                 member, got {entry}"
            ),
        }

        if row.properties.is_empty() {
            assert_eq!(
                entry.get("PositionProperties"),
                None,
                "case {case:?}: a sample stored with no properties reports no \
                 PositionProperties member, got {entry}"
            );
        } else {
            let expected = Value::Object(
                row.properties
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), json!(value)))
                    .collect(),
            );
            assert_eq!(
                entry.get("PositionProperties"),
                Some(&expected),
                "case {case:?}: every stored property must be reported, got {entry}"
            );
        }

        // Round trip: the single-device read of the same device reports the same
        // sample, member for member, so both reads project one stored sample.
        let single = call(
            &router,
            "GET",
            &format!(
                "/tracking/v0/trackers/{TRACKER}/devices/{}/positions/latest",
                row.device
            ),
            None,
        )
        .await;
        assert_eq!(
            single.status, 200,
            "case {case:?}: GetDevicePosition must be served, got {} {}",
            single.status, single.body
        );
        let read = single.json();
        for member in ["DeviceId", "SampleTime", "Position", "Accuracy", "PositionProperties"] {
            assert_eq!(
                entry.get(member),
                read.get(member),
                "case {case:?}: the batch entry's {member} must be what the single read \
                 reports, got {entry} against {read}"
            );
        }
        assert_eq!(
            millis_of(&read, "ReceivedTime"),
            received,
            "case {case:?}: both reads report the instant the service accepted the \
             sample, got {entry} against {read}"
        );
    }
}

/// RULE: a name no tracker is stored under holds no device position to report, so the
/// read is refused with the modelled `ResourceNotFoundException`.
#[tokio::test]
async fn a_batch_read_of_a_tracker_that_is_not_stored_is_refused() {
    let router = seeded_emulator().await;

    // A second tracker, deleted before it is read, so a name the service once knew is
    // refused exactly as one it never knew.
    const DELETED: &str = "batch-read-deleted";
    create_tracker(&router, DELETED).await;
    let deleted = call(&router, "DELETE", &format!("/tracking/v0/trackers/{DELETED}"), None).await;
    assert_eq!(
        deleted.status, 200,
        "DeleteTracker {DELETED:?}: expected 200, got {} {}",
        deleted.status, deleted.body
    );

    for (case, tracker, named) in [
        (
            "a tracker name nothing was ever created under",
            "batch-read-never-created",
            vec![seeded(0).device],
        ),
        (
            "a tracker deleted before the read",
            DELETED,
            vec![seeded(0).device],
        ),
        (
            "a tracker name nothing was created under, naming devices never reported",
            "batch-read-never-created",
            NEVER_REPORTED.to_vec(),
        ),
    ] {
        let refused = batch_get(&router, tracker, &named).await;
        assert_refused(
            case,
            &refused,
            404,
            "ResourceNotFoundException",
            &format!("Tracker not found: {tracker}."),
        );
    }
}

/// RULE: the read changes nothing a later caller sees — it reports no device the
/// tracker did not already hold a sample for, and reports the same answer however often
/// it is asked.
#[tokio::test]
async fn a_batch_read_changes_nothing_a_later_caller_sees() {
    let router = seeded_emulator().await;

    let named: Vec<&str> = SEEDED
        .iter()
        .map(|row| row.device)
        .chain(NEVER_REPORTED)
        .collect();
    let first = batch_get(&router, TRACKER, &named).await;
    let before = reported_positions("the first read", &first);

    // Read again, and read the devices the tracker holds through the plane's own list,
    // so a device the batch read invented would show up in either.
    let second = batch_get(&router, TRACKER, &named).await;
    let after = reported_positions("the second read", &second);
    assert_eq!(
        after, before,
        "a reporting read reports the same state twice: got {after:?} after {before:?}"
    );

    let listed = call(
        &router,
        "POST",
        &format!("/tracking/v0/trackers/{TRACKER}/list-positions"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "ListDevicePositions must be served, got {} {}",
        listed.status, listed.body
    );
    let entries = listed.json();
    // Sorted on both sides: this case is about WHICH devices the tracker holds after
    // the batch read, not about the order the list reports them in (which
    // `tests/all/device_position_listing.rs` is the suite for).
    let mut listed_devices: Vec<String> = entries["Entries"]
        .as_array()
        .unwrap_or_else(|| panic!("Entries must be a list, got {entries}"))
        .iter()
        .map(|entry| entry["DeviceId"].as_str().unwrap_or_default().to_string())
        .collect();
    listed_devices.sort();
    let mut expected: Vec<String> = SEEDED.iter().map(|row| row.device.to_string()).collect();
    expected.sort();
    assert_eq!(
        listed_devices, expected,
        "the batch read may create no device: expected {expected:?}, got {listed_devices:?}"
    );

    // And the single-device read of a device the batch read was asked about still
    // refuses it, so nothing was minted for the name it omitted.
    for device in NEVER_REPORTED {
        let single = call(
            &router,
            "GET",
            &format!("/tracking/v0/trackers/{TRACKER}/devices/{device}/positions/latest"),
            None,
        )
        .await;
        assert_refused(
            &format!("the single read of {device:?} after the batch read"),
            &single,
            404,
            "ResourceNotFoundException",
            "records not found for given deviceId",
        );
    }
}
