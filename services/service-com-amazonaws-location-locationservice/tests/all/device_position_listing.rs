// SPDX-License-Identifier: CC0-1.0

//! `ListDevicePositions`: one entry per device, the latest sample, the page order,
//! the filter region and the refusals, end to end over the wire.
//!
//! RULE: a device-position list reports ONE entry per device the named tracker holds
//! a position for, carrying that device's LAST KNOWN position — the newest sample
//! stored for it — in `DeviceId` order, at most `MaxResults` entries per page, with a
//! `NextToken` that resumes at the next device exactly when devices remain past the
//! page, so every device the tracker holds is reported on exactly one page whatever
//! the page size; a `FilterGeometry` narrows the page to the devices whose last known
//! position lies in the region its polygon encloses; and the read mutates nothing. A
//! cursor the service did not mint, and a filter geometry that names no region (no
//! polygon at all, an unclosed ring, a coordinate outside its WGS 84 axis), are
//! refused with the modelled `ValidationException`.
//!
//! The entry members are the modelled ones:
//! `smithy_query(query="shape",shape="ListDevicePositionsResponseEntry")` reports
//! `DeviceId`, `SampleTime`, `Position`, `Accuracy` and `PositionProperties` and no
//! received instant, so an entry carries every member of the stored sample that the
//! shape has a place for and no other.
//!
//! The tables span what the rule generalises over: the page size (absent, and every
//! divisor and non-divisor of the device count, up to one larger than it), how many
//! samples a device holds and in which order they were written, which region a filter
//! polygon encloses (a small square, the same square listed the other way round, a
//! square with a hole cut out of it, a square holding every device, one holding
//! none), and the form a cursor or a filter polygon is wrong in.
//!
//! Every call goes through the shared harness (`crate::harness`), so each one is a
//! separate HTTP request against one shared engine: an entry a list reports survived
//! from the write call because it was PERSISTED.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, clockwise_ring, counter_clockwise_ring, emulator, iso_millis, millis_of, wire_time,
    Answer,
};

/// The tracker the seeded cases write under.
const TRACKER: &str = "listing-tracker";

/// The devices every seeded case writes, each with the position it sits at.
///
/// Listed in the order a read must report them — `DeviceId` ascending — and each id
/// satisfies `Id`'s `^[-._\p{L}\p{N}]+$`.
const DEVICES: [(&str, [f64; 2]); 5] = [
    ("alpha", [10.0, 10.0]),
    ("bravo", [10.01, 10.01]),
    ("charlie", [-20.0, -20.0]),
    ("delta", [0.0, 0.0]),
    ("echo", [100.0, 40.0]),
];

/// The earlier instant every seeded device is sampled at.
const EARLIER: &str = "2024-05-01T08:00:00Z";

/// The later one, 60 s after it — further apart than the 30 s interval a `TimeBased`
/// tracker stores at most one position in (the `BatchUpdateDevicePosition` doc:
/// "location data is stored at a maximum of one position per 30 second interval"), so
/// the tracker holds BOTH samples and this one is each device's last known position.
const LATER: &str = "2024-05-01T08:01:00Z";

/// The `ValidationExceptionReason` every member refusal of this service carries.
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// Create `name` with the `PositionFiltering` mode the cases need.
async fn create_tracker(router: &MultiServiceRouter, name: &str, position_filtering: &str) {
    let answer = call(
        router,
        "POST",
        "/tracking/v0/trackers",
        Some(json!({ "TrackerName": name, "PositionFiltering": position_filtering })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "CreateTracker {name:?}: expected 200, got {} {}",
        answer.status, answer.body
    );
}

/// Write one batch of position updates.
async fn batch_update(router: &MultiServiceRouter, tracker: &str, updates: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/positions"),
        Some(json!({ "Updates": updates })),
    )
    .await
}

/// One `ListDevicePositions` call.
async fn list(router: &MultiServiceRouter, tracker: &str, body: Value) -> Answer {
    call(
        router,
        "POST",
        &format!("/tracking/v0/trackers/{tracker}/list-positions"),
        Some(body),
    )
    .await
}

/// The entries a served list reports, in the order it reported them.
fn entries(case: &str, answer: &Answer) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the list must be served, got {} {}",
        answer.status, answer.body
    );
    let body = answer.json();
    body.get("Entries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: Entries must be a list, got {body}"))
        .clone()
}

/// The device ids a served list reports, in order.
fn reported_devices(case: &str, answer: &Answer) -> Vec<String> {
    entries(case, answer)
        .iter()
        .map(|entry| {
            entry
                .get("DeviceId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: an entry must carry a DeviceId: {entry}"))
                .to_string()
        })
        .collect()
}

/// The `NextToken` an answer carries, if any.
fn next_token(answer: &Answer) -> Option<String> {
    answer
        .json()
        .get("NextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The position an entry reports, as the `[longitude, latitude]` pair the model's
/// `Position` is (`len 2..2`).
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
    let value = |index: usize| {
        position[index]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: Position[{index}] must be a number"))
    };
    [value(0), value(1)]
}

/// Seed [`DEVICES`] under [`TRACKER`], each device holding its earlier and its later
/// sample, and answer the emulator they live in.
///
/// The updates are sent in two batches, one per instant, so the LATEST sample of a
/// device is not the last one the seeding wrote for it in request order.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_tracker(&router, TRACKER, "TimeBased").await;
    for instant in [LATER, EARLIER] {
        let updates: Vec<Value> = DEVICES
            .iter()
            .map(|(device, position)| {
                json!({
                    "DeviceId": device,
                    "SampleTime": wire_time(instant),
                    "Position": [position[0], position[1]],
                })
            })
            .collect();
        let written = batch_update(&router, TRACKER, json!(updates)).await;
        assert_eq!(
            written.status, 200,
            "seeding {instant}: the batch must be served, got {} {}",
            written.status, written.body
        );
        let errors = written.json().get("Errors").and_then(Value::as_array).cloned();
        assert_eq!(
            errors.as_deref().map(<[Value]>::len),
            Some(0),
            "seeding {instant}: every update must be accepted, got {}",
            written.body
        );
    }
    router
}

/// Walk every page of a list, following the `NextToken` the service mints, and answer
/// the device ids each page reported.
async fn pages(
    case: &str,
    router: &MultiServiceRouter,
    tracker: &str,
    request: &Value,
) -> Vec<Vec<String>> {
    let mut walked = Vec::new();
    let mut token: Option<String> = None;
    // Bounded by one page per device plus one, so a cursor that failed to advance
    // ends the walk with a readable failure rather than looping.
    for _ in 0..=DEVICES.len() {
        let mut body = request.clone();
        if let Some(cursor) = token.as_deref() {
            body["NextToken"] = json!(cursor);
        }
        let answer = list(router, tracker, body).await;
        walked.push(reported_devices(case, &answer));
        token = next_token(&answer);
        if token.is_none() {
            return walked;
        }
    }
    panic!("case {case:?}: the walk must end within {} pages, got {walked:?}", DEVICES.len() + 1);
}

#[tokio::test]
async fn every_device_is_reported_once_in_device_id_order_whatever_the_page_size() {
    let router = seeded().await;
    let expected: Vec<String> = DEVICES
        .iter()
        .map(|(device, _)| (*device).to_string())
        .collect();

    // The page sizes span the absent member, every divisor and non-divisor of the
    // device count, the count itself and one past it.
    for size in [None, Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)] {
        let case = format!("MaxResults {size:?}");
        let mut request = json!({});
        if let Some(limit) = size {
            request["MaxResults"] = json!(limit);
        }
        let walked = pages(&case, &router, TRACKER, &request).await;

        let reported: Vec<String> = walked.iter().flatten().cloned().collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: every device must be reported once, in DeviceId order, got {walked:?}"
        );
        let limit = size.unwrap_or(100) as usize;
        for (index, page) in walked.iter().enumerate() {
            assert!(
                page.len() <= limit,
                "case {case:?}: page {index} must hold at most {limit} entries, got {page:?}"
            );
        }
        // A page is only ever short on the LAST page: the cursor resumes at the next
        // device rather than skipping or repeating one.
        let full_pages = expected.len() / limit;
        let expected_pages = if expected.len().is_multiple_of(limit) {
            full_pages
        } else {
            full_pages + 1
        };
        assert_eq!(
            walked.len(),
            expected_pages,
            "case {case:?}: expected {expected_pages} page(s) for {} devices, got {walked:?}",
            expected.len()
        );
    }
}

#[tokio::test]
async fn an_entry_carries_the_devices_last_known_position_and_only_the_modelled_members() {
    let router = seeded().await;
    let answer = list(&router, TRACKER, json!({})).await;
    let reported = entries("the seeded tracker", &answer);
    assert_eq!(
        reported.len(),
        DEVICES.len(),
        "case \"the seeded tracker\": one entry per device, got {reported:?}"
    );

    for (entry, (device, position)) in reported.iter().zip(DEVICES.iter()) {
        let case = format!("device {device:?}");
        // The device holds a sample at both instants, so the entry must carry the
        // LATER one: "details about each device's last known position".
        let sampled = millis_of(entry, "SampleTime");
        assert_eq!(
            sampled,
            iso_millis(LATER),
            "case {case:?}: expected the latest sample {LATER}, got {sampled}"
        );
        let found = reported_position(&case, entry);
        assert_eq!(
            found, *position,
            "case {case:?}: expected the stored position {position:?}, got {found:?}"
        );
        // `ListDevicePositionsResponseEntry` models no received instant, so an entry
        // carries none however the sample was stored.
        assert!(
            entry.get("ReceivedTime").is_none(),
            "case {case:?}: the entry models no ReceivedTime, got {entry}"
        );
        // Neither update carried an accuracy or any properties, so both optional
        // members are absent rather than empty.
        for absent in ["Accuracy", "PositionProperties"] {
            assert!(
                entry.get(absent).is_none(),
                "case {case:?}: {absent} must be absent when nothing was stored, got {entry}"
            );
        }
    }
}

#[tokio::test]
async fn an_entry_reports_the_accuracy_and_properties_the_sample_was_stored_with() {
    let router = emulator();
    create_tracker(&router, "projection", "TimeBased").await;
    let written = batch_update(
        &router,
        "projection",
        json!([{
            "DeviceId": "probe-1",
            "SampleTime": wire_time(EARLIER),
            "Position": [4.5, -7.25],
            "Accuracy": { "Horizontal": 12.5 },
            "PositionProperties": { "floor": "3", "driver": "ada" },
        }]),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "the update must be served, got {} {}",
        written.status, written.body
    );

    let answer = list(&router, "projection", json!({})).await;
    let reported = entries("a sample with accuracy and properties", &answer);
    assert_eq!(
        reported.len(),
        1,
        "one device was written, so one entry is reported, got {reported:?}"
    );
    let entry = &reported[0];
    assert_eq!(
        entry.get("Accuracy"),
        Some(&json!({ "Horizontal": 12.5 })),
        "the stored accuracy must be reported, got {entry}"
    );
    assert_eq!(
        entry.get("PositionProperties"),
        Some(&json!({ "floor": "3", "driver": "ada" })),
        "the stored properties must be reported, got {entry}"
    );
}

#[tokio::test]
async fn the_reported_entry_follows_the_newest_sample_the_device_holds() {
    let router = emulator();
    create_tracker(&router, "moving", "TimeBased").await;

    /// One step of the device's life: the sample written, and the sample time the
    /// list must report for it afterwards.
    struct Step {
        case: &'static str,
        sample_time: &'static str,
        position: [f64; 2],
        latest: &'static str,
    }

    // The rows differ in whether the sample written is newer than everything the
    // device holds (so the entry follows it) or older than it (so the entry stays).
    let steps = [
        Step {
            case: "the first sample",
            sample_time: "2024-05-01T09:00:00Z",
            position: [1.0, 1.0],
            latest: "2024-05-01T09:00:00Z",
        },
        Step {
            case: "a newer sample",
            sample_time: "2024-05-01T09:01:00Z",
            position: [2.0, 2.0],
            latest: "2024-05-01T09:01:00Z",
        },
        Step {
            case: "an older sample arriving late",
            sample_time: "2024-05-01T08:30:00Z",
            position: [3.0, 3.0],
            latest: "2024-05-01T09:01:00Z",
        },
        Step {
            case: "a newer sample again",
            sample_time: "2024-05-01T09:02:00Z",
            position: [4.0, 4.0],
            latest: "2024-05-01T09:02:00Z",
        },
    ];

    let mut expected_position = [0.0, 0.0];
    for step in steps {
        let written = batch_update(
            &router,
            "moving",
            json!([{
                "DeviceId": "rover",
                "SampleTime": wire_time(step.sample_time),
                "Position": [step.position[0], step.position[1]],
            }]),
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {:?}: the update must be served, got {} {}",
            step.case, written.status, written.body
        );
        if step.sample_time == step.latest {
            expected_position = step.position;
        }

        let answer = list(&router, "moving", json!({})).await;
        let reported = entries(step.case, &answer);
        assert_eq!(
            reported.len(),
            1,
            "case {:?}: one device holds positions, so one entry is reported, got {reported:?}",
            step.case
        );
        let sampled = millis_of(&reported[0], "SampleTime");
        assert_eq!(
            sampled,
            iso_millis(step.latest),
            "case {:?}: expected the entry at {}, got {sampled}",
            step.case,
            step.latest
        );
        let found = reported_position(step.case, &reported[0]);
        assert_eq!(
            found, expected_position,
            "case {:?}: expected the position {expected_position:?}, got {found:?}",
            step.case
        );
    }
}

/// A square's ring, as a list request carries it: the filter geometry's polygon is a
/// list of linear rings.
fn square(longitude: f64, latitude: f64, half: f64) -> Value {
    counter_clockwise_ring(longitude, latitude, half)
}

/// A closed, counter-clockwise RECTANGLE, for the rows whose region spans most of the
/// globe: the WGS 84 latitude domain is half as wide as the longitude one, so a square
/// wide enough to hold every seeded device would reach past the poles.
fn rectangle(half_longitude: f64, half_latitude: f64) -> Value {
    json!([
        [-half_longitude, -half_latitude],
        [half_longitude, -half_latitude],
        [half_longitude, half_latitude],
        [-half_longitude, half_latitude],
        [-half_longitude, -half_latitude],
    ])
}

#[tokio::test]
async fn a_filter_polygon_selects_the_devices_whose_position_it_encloses() {
    let router = seeded().await;

    // The rows differ in which region the polygon encloses and how it is drawn: a
    // small square, the same square listed the other way round (a region is the
    // region it encloses, whichever sequence its vertices are in), a square with a
    // hole cut out of it, a square holding every device, and one holding none.
    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "a square around the two devices near (10, 10)",
            json!([square(10.005, 10.005, 0.05)]),
            vec!["alpha", "bravo"],
        ),
        (
            "the same square listed clockwise",
            json!([clockwise_ring(10.005, 10.005, 0.05)]),
            vec!["alpha", "bravo"],
        ),
        (
            "that square with a hole cut around the second device",
            json!([square(10.005, 10.005, 0.05), square(10.01, 10.01, 0.002)]),
            vec!["alpha"],
        ),
        (
            "a rectangle holding every seeded device",
            json!([rectangle(170.0, 80.0)]),
            vec!["alpha", "bravo", "charlie", "delta", "echo"],
        ),
        (
            "a square holding none of them",
            json!([square(50.0, 50.0, 0.5)]),
            vec![],
        ),
        (
            "a square around the one device in the southern hemisphere",
            json!([square(-20.0, -20.0, 1.0)]),
            vec!["charlie"],
        ),
    ];

    for (case, polygon, expected) in cases {
        let answer = list(
            &router,
            TRACKER,
            json!({ "FilterGeometry": { "Polygon": polygon } }),
        )
        .await;
        let reported = reported_devices(case, &answer);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
        assert_eq!(
            next_token(&answer),
            None,
            "case {case:?}: one page holds the whole selection, so no cursor is minted, got {}",
            answer.body
        );
    }
}

#[tokio::test]
async fn a_filtered_page_paginates_over_the_selection_alone() {
    let router = seeded().await;
    let request = json!({
        "MaxResults": 2,
        "FilterGeometry": { "Polygon": [rectangle(170.0, 80.0)] },
    });
    let walked = pages("a filtered walk of page size 2", &router, TRACKER, &request).await;
    let reported: Vec<String> = walked.iter().flatten().cloned().collect();
    let expected: Vec<String> = DEVICES
        .iter()
        .map(|(device, _)| (*device).to_string())
        .collect();
    assert_eq!(
        reported, expected,
        "a filtered walk must report every selected device once, got {walked:?}"
    );
    assert_eq!(
        walked.len(),
        3,
        "5 selected devices at 2 per page is 3 pages, got {walked:?}"
    );

    // A filter that selects a subset pages over that subset: the devices it excludes
    // take no place in a page.
    let request = json!({
        "MaxResults": 1,
        "FilterGeometry": { "Polygon": [square(10.005, 10.005, 0.05)] },
    });
    let walked = pages("a filtered walk of page size 1", &router, TRACKER, &request).await;
    assert_eq!(
        walked,
        vec![vec!["alpha".to_string()], vec!["bravo".to_string()]],
        "the two selected devices must be paged one each, got {walked:?}"
    );
}

#[tokio::test]
async fn a_cursor_this_service_did_not_mint_is_refused() {
    let router = seeded().await;

    // A real cursor of this read, as the control every refused form is read against.
    let first = list(&router, TRACKER, json!({ "MaxResults": 1 })).await;
    let minted = next_token(&first).expect("a page short of the devices mints a cursor");
    let served = list(
        &router,
        TRACKER,
        json!({ "MaxResults": 1, "NextToken": minted }),
    )
    .await;
    assert_eq!(
        reported_devices("the minted cursor", &served),
        vec!["bravo".to_string()],
        "the service's own cursor must resume at the next device, got {}",
        served.body
    );

    // A real cursor of the position-HISTORY read, which pages a different kind of
    // thing: a device's samples by instant rather than a tracker's devices by id.
    let history = call(
        &router,
        "POST",
        &format!("/tracking/v0/trackers/{TRACKER}/devices/alpha/list-positions"),
        Some(json!({
            "StartTimeInclusive": wire_time(EARLIER),
            "EndTimeExclusive": wire_time("2024-05-01T09:00:00Z"),
            "MaxResults": 1,
        })),
    )
    .await;
    let history_cursor = next_token(&history).expect("a short history page mints a cursor");

    // The rows differ in the form the cursor is wrong in: another read's cursor, a
    // client-invented string, this read's tag with no key, this read's key with no
    // tag, and a page key carrying the tag of a sibling list.
    let refused = [
        ("another read's cursor", history_cursor.clone()),
        ("a client-invented string", "page-2".to_string()),
        ("this read's tag with no key", "device-positions-list:".to_string()),
        ("this read's key with no tag", "alpha".to_string()),
        ("a sibling list's tag", "trackers:alpha".to_string()),
    ];
    for (case, token) in refused {
        let answer = list(&router, TRACKER, json!({ "NextToken": token })).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: an unissued cursor must be refused, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {}",
            answer.body
        );
        let message = answer.message();
        assert_eq!(
            message, "'NextToken' must be a valid token.",
            "case {case:?}: expected the cursor sentence, got {message:?}"
        );
        assert_field_list(case, &answer, "NextToken", &message);
    }
}

/// The modelled `ValidationException` members a member refusal of this service
/// carries beside its message: the reason naming the failure's class, and one
/// `fieldList` entry naming the member and repeating the sentence.
fn assert_field_list(case: &str, answer: &Answer, member: &str, message: &str) {
    let body = answer.json();
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some(FIELD_VALIDATION_FAILED),
        "case {case:?}: expected reason {FIELD_VALIDATION_FAILED:?}, got {body}"
    );
    assert_eq!(
        body.get("fieldList"),
        Some(&json!([{ "name": member, "message": message }])),
        "case {case:?}: expected one fieldList entry for {member:?}, got {body}"
    );
}

#[tokio::test]
async fn a_filter_geometry_that_names_no_region_is_refused() {
    let router = seeded().await;

    // The rows differ in how the geometry fails to name a region: no polygon member
    // at all, a ring left open on either axis or on both, a ring of five vertices
    // left open, and a vertex outside each WGS 84 axis.
    let cases: Vec<(&str, Value, &str, &str)> = vec![
        (
            "a filter geometry carrying no polygon",
            json!({}),
            "FilterGeometry",
            "'FilterGeometry' must specify one of [Polygon].",
        ),
        (
            "a four-vertex ring whose last position differs in longitude",
            json!({ "Polygon": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.5, 0.0]]] }),
            "FilterGeometry.Polygon",
            "'FilterGeometry.Polygon' contains an open ring. Close the ring by ensuring the \
             first and last positions are equal.",
        ),
        (
            "a four-vertex ring whose last position differs in latitude",
            json!({ "Polygon": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.5]]] }),
            "FilterGeometry.Polygon",
            "'FilterGeometry.Polygon' contains an open ring. Close the ring by ensuring the \
             first and last positions are equal.",
        ),
        (
            "a five-vertex ring whose last position differs on both axes",
            json!({ "Polygon": [[
                [10.0, 10.0],
                [10.1, 10.0],
                [10.1, 10.1],
                [10.0, 10.1],
                [10.05, 10.05],
            ]] }),
            "FilterGeometry.Polygon",
            "'FilterGeometry.Polygon' contains an open ring. Close the ring by ensuring the \
             first and last positions are equal.",
        ),
        (
            "a closed exterior ring with an open hole behind it",
            json!({ "Polygon": [
                square(10.005, 10.005, 0.05),
                json!([[10.0, 10.0], [10.0, 10.01], [10.01, 10.01], [10.005, 10.0]]),
            ] }),
            "FilterGeometry.Polygon",
            "'FilterGeometry.Polygon' contains an open ring. Close the ring by ensuring the \
             first and last positions are equal.",
        ),
        (
            "a vertex past the longitude domain",
            json!({ "Polygon": [[[200.0, 0.0], [1.0, 0.0], [1.0, 1.0], [200.0, 0.0]]] }),
            "FilterGeometry.Polygon",
            "longitude must be between -180 and 180 degrees",
        ),
        (
            "a vertex past the latitude domain",
            json!({ "Polygon": [[[0.0, 95.0], [1.0, 0.0], [1.0, 1.0], [0.0, 95.0]]] }),
            "FilterGeometry.Polygon",
            "latitude must be between -90 and 90 degrees",
        ),
    ];

    for (case, geometry, member, expected) in cases {
        let answer = list(&router, TRACKER, json!({ "FilterGeometry": geometry })).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: the filter must be refused, got {} {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {}",
            answer.body
        );
        let message = answer.message();
        assert_eq!(
            message, expected,
            "case {case:?}: expected the sentence {expected:?}, got {message:?}"
        );
        assert_field_list(case, &answer, member, &message);
        // The sentence names the member and the requirement, and echoes no position:
        // `Position` is `@sensitive`.
        for echoed in ["0.5", "10.05", "95", "200"] {
            assert!(
                !message.contains(echoed),
                "case {case:?}: the sentence must echo no submitted coordinate, \
                 found {echoed:?} in {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_read_leaves_the_stored_positions_exactly_as_the_next_caller_finds_them() {
    let router = seeded().await;
    let before = list(&router, TRACKER, json!({})).await.json();

    // A page, a filtered page and a refused page in between: none of them is a write.
    let _ = list(&router, TRACKER, json!({ "MaxResults": 1 })).await;
    let _ = list(
        &router,
        TRACKER,
        json!({ "FilterGeometry": { "Polygon": [square(10.005, 10.005, 0.05)] } }),
    )
    .await;
    let _ = list(&router, TRACKER, json!({ "NextToken": "page-2" })).await;

    let after = list(&router, TRACKER, json!({})).await.json();
    assert_eq!(
        before, after,
        "reading a page must change nothing a later caller sees, got {after} after {before}"
    );

    // The same positions are still readable through the single-device read, so the
    // list reported what the store holds rather than consuming it.
    for (device, position) in DEVICES {
        let read = call(
            &router,
            "GET",
            &format!("/tracking/v0/trackers/{TRACKER}/devices/{device}/positions/latest"),
            None,
        )
        .await;
        assert_eq!(
            read.status, 200,
            "case {device:?}: the device's latest position must still be readable, got {} {}",
            read.status, read.body
        );
        let found = reported_position(device, &read.json());
        assert_eq!(
            found, position,
            "case {device:?}: expected the stored position {position:?}, got {found:?}"
        );
    }
}

#[tokio::test]
async fn a_tracker_holding_no_device_position_reports_an_empty_page() {
    let router = emulator();
    create_tracker(&router, "empty", "TimeBased").await;

    // A tracker nothing was ever written to.
    let answer = list(&router, "empty", json!({})).await;
    assert_eq!(
        reported_devices("a tracker with no devices", &answer),
        Vec::<String>::new(),
        "an empty tracker reports an empty page, got {}",
        answer.body
    );
    assert_eq!(
        next_token(&answer),
        None,
        "an empty page mints no cursor, got {}",
        answer.body
    );

    // A device whose samples were all deleted is no longer a device of the tracker,
    // so it leaves the page with them.
    let written = batch_update(
        &router,
        "empty",
        json!([{ "DeviceId": "ghost", "SampleTime": wire_time(EARLIER), "Position": [1.0, 2.0] }]),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "the update must be served, got {} {}",
        written.status, written.body
    );
    assert_eq!(
        reported_devices("a device with a sample", &list(&router, "empty", json!({})).await),
        vec!["ghost".to_string()],
        "a device holding a sample is reported"
    );
    let deleted = call(
        &router,
        "POST",
        "/tracking/v0/trackers/empty/delete-positions",
        Some(json!({ "DeviceIds": ["ghost"] })),
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "the deletion must be served, got {} {}",
        deleted.status, deleted.body
    );
    let answer = list(&router, "empty", json!({})).await;
    assert_eq!(
        reported_devices("a device whose samples were deleted", &answer),
        Vec::<String>::new(),
        "a device with no stored sample is not reported, got {}",
        answer.body
    );
}
