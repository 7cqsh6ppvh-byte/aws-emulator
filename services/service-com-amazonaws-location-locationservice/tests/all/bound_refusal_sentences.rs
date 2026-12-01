// SPDX-License-Identifier: CC0-1.0

//! The sentence, reason and `fieldList` a request outside a modelled `@length` or
//! `@range` bound is refused with — asserted on every PLANE of this API and on
//! every kind of bound, not on one operation.
//!
//! RULE: a value outside a bound its model declares is refused 400
//! `ValidationException` whose body states the member as the MODEL spells it in
//! single quotes and the limit the MODEL declares — a string or collection length as
//! "must have length at least/at most <limit>", a number's range as "must not be
//! less/greater than <limit>" — with `reason` "FieldValidationFailed" and one
//! `fieldList` entry naming that member and repeating the sentence. The value the
//! request sent is never echoed, and a value AT a published bound is inside it.
//!
//! The rows below span what the rule generalises over: which bound was broken (list
//! length minimum and maximum, string length maximum, integer range minimum and
//! maximum), which limit the model declares for it (1, 10, 20, 50, 100), where the
//! value arrived (a URI label or a body member), and which plane of the API refused
//! it (geofencing, tracking, places, maps). Each limit is read off the model with
//! `smithy_query(query="operation",operation="<Operation>",
//! model_path="services/service-com-amazonaws-location-locationservice/smithy-model/com-amazonaws-location-locationservice.json")`
//! and cited on its row.
//!
//! Every call goes through the shared harness (`crate::harness`) as a separate HTTP
//! request, so what is asserted is the wire body a client reads.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, counter_clockwise_ring, emulator, wire_time, Answer};

/// The `ValidationExceptionReason` a value that was present and broke a rule is
/// reported under: `smithy_query(query="shape",shape="ValidationExceptionReason")`
/// lists it among the enum's values.
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// The tracker every tracking-plane row addresses. Its name satisfies
/// `ResourceName`, so the only bound a row breaks is the one it means to.
const TRACKER: &str = "BoundTracker";

/// The geofence collection every geofencing-plane row addresses.
const COLLECTION: &str = "BoundCollection";

/// The place index every places-plane row addresses.
const INDEX: &str = "BoundIndex";

/// The map every maps-plane row addresses.
const MAP: &str = "BoundMap";

/// A sample time every position update carries, so the only member a row breaks is
/// the one it means to.
const SAMPLE_TIME: &str = "2024-03-01T10:00:00Z";

/// Create the resources the rows address, each under a well-formed name.
async fn seed(router: &MultiServiceRouter) {
    for (case, path, body) in [
        (
            "tracker",
            "/tracking/v0/trackers",
            json!({ "TrackerName": TRACKER }),
        ),
        (
            "geofence collection",
            "/geofencing/v0/collections",
            json!({ "CollectionName": COLLECTION }),
        ),
        (
            "place index",
            "/places/v0/indexes",
            json!({ "IndexName": INDEX, "DataSource": "Esri" }),
        ),
        (
            "map",
            "/maps/v0/maps",
            json!({ "MapName": MAP, "Configuration": { "Style": "VectorEsriStreets" } }),
        ),
    ] {
        let created = call(router, "POST", path, Some(body)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the {case} must be created, got {} {:?}",
            created.status, created.body
        );
    }
}

/// `count` well-formed `DevicePositionUpdate`s, the element every batch of the
/// tracking and geofencing planes carries: `DeviceId`, `SampleTime` and `Position`
/// are the shape's `required` members
/// (`smithy_query(query="shape",shape="DevicePositionUpdate")`).
fn position_updates(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| {
                json!({
                    "DeviceId": format!("device-{index}"),
                    "SampleTime": wire_time(SAMPLE_TIME),
                    "Position": [-123.1 + index as f64 * 0.01, 49.2],
                })
            })
            .collect(),
    )
}

/// `count` well-formed `BatchPutGeofenceRequestEntry`s: `GeofenceId` and `Geometry`
/// are the shape's `required` members
/// (`smithy_query(query="shape",shape="BatchPutGeofenceRequestEntry")`).
fn geofence_entries(count: usize) -> Value {
    Value::Array(
        (0..count)
            .map(|index| {
                json!({
                    "GeofenceId": format!("fence-{index}"),
                    "Geometry": {
                        "Polygon": [counter_clockwise_ring(-123.1, 49.2, 0.01)]
                    },
                })
            })
            .collect(),
    )
}

/// A well-formed `ForecastGeofenceEvents` device state, so a row that breaks the
/// page-size bound breaks nothing else: `Position` is the shape's one `required`
/// member (`smithy_query(query="shape",shape="ForecastGeofenceEventsDeviceState")`).
fn device_state() -> Value {
    json!({ "Position": [-123.1, 49.2], "Speed": 10.0 })
}

/// One request outside a bound: what it sends, the sentence the refusal states, and
/// the member the body attributes it to.
struct BoundRow {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    sentence: String,
    member: &'static str,
}

/// The `fieldList` of a refusal body, as the pairs a client reads it as.
fn field_list(case: &str, body: &Value) -> Vec<(String, String)> {
    body.get("fieldList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a fieldList, got {body}"))
        .iter()
        .map(|entry| {
            let text = |member: &str| {
                entry
                    .get(member)
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: a fieldList entry must carry {member}, got {entry}")
                    })
                    .to_string()
            };
            (text("name"), text("message"))
        })
        .collect()
}

/// Assert the whole body of one refused row: the status and error code, the
/// sentence, the reason and the single `fieldList` entry.
fn assert_bound_refusal(row: &BoundRow, refused: &Answer) {
    let case = row.case;
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected a 400 refusal, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code(),
        "ValidationException",
        "case {case:?}: expected error code ValidationException, got {:?} ({:?})",
        refused.error_code(),
        refused.body
    );
    assert_eq!(
        refused.message(),
        row.sentence,
        "case {case:?}: expected message {:?}, got {:?}",
        row.sentence,
        refused.message()
    );
    let body = refused.json();
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some(FIELD_VALIDATION_FAILED),
        "case {case:?}: expected reason {FIELD_VALIDATION_FAILED:?}, got {body}"
    );
    assert_eq!(
        field_list(case, &body),
        vec![(row.member.to_string(), row.sentence.clone())],
        "case {case:?}: expected fieldList [({:?}, {:?})], got {body}",
        row.member,
        row.sentence
    );
}

/// Every row: one step outside a bound the model declares, on each plane of the API.
///
/// The limits are the model's own, read with
/// `smithy_query(query="operation",operation=...)`: `BatchPutGeofence$Entries`,
/// `BatchUpdateDevicePosition$Updates` and `BatchEvaluateGeofences$DevicePositionUpdates`
/// are `@length` 1..10; `GetDevicePosition$DeviceId` and `GetGeofence$GeofenceId`
/// target `Id` and `GetMapStyleDescriptor$MapName` targets `ResourceName`, both
/// `@length` 1..100; `ForecastGeofenceEvents$MaxResults` is `@range` 1..20,
/// `ListGeofences$MaxResults` and `ListDevicePositions$MaxResults` are `@range`
/// 1..100, and `SearchPlaceIndexForPosition$MaxResults` targets
/// `PlaceIndexSearchResultLimit`, `@range` 1..50.
fn bound_rows() -> Vec<BoundRow> {
    // One character past the 100 every `Id` and `ResourceName` admits.
    let over_long_name = "n".repeat(101);
    vec![
        BoundRow {
            case: "a required list with no element at all",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/put-geofences"),
            body: Some(json!({ "Entries": geofence_entries(0) })),
            sentence: "'Entries' must have length at least 1".to_string(),
            member: "Entries",
        },
        BoundRow {
            case: "a geofence batch one element past its maximum",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/put-geofences"),
            body: Some(json!({ "Entries": geofence_entries(11) })),
            sentence: "'Entries' must have length at most 10".to_string(),
            member: "Entries",
        },
        BoundRow {
            case: "a position batch one element past its maximum",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/positions"),
            body: Some(json!({ "Updates": position_updates(11) })),
            sentence: "'Updates' must have length at most 10".to_string(),
            member: "Updates",
        },
        BoundRow {
            case: "a position batch with no element at all",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/positions"),
            body: Some(json!({ "Updates": position_updates(0) })),
            sentence: "'Updates' must have length at least 1".to_string(),
            member: "Updates",
        },
        BoundRow {
            case: "an evaluation batch one element past its maximum",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/positions"),
            body: Some(json!({ "DevicePositionUpdates": position_updates(11) })),
            sentence: "'DevicePositionUpdates' must have length at most 10".to_string(),
            member: "DevicePositionUpdates",
        },
        BoundRow {
            case: "a device id one character past its length maximum",
            method: "GET",
            path: format!(
                "/tracking/v0/trackers/{TRACKER}/devices/{over_long_name}/positions/latest"
            ),
            body: None,
            sentence: "'DeviceId' must have length at most 100".to_string(),
            member: "DeviceId",
        },
        BoundRow {
            case: "a geofence id one character past its length maximum",
            method: "GET",
            path: format!("/geofencing/v0/collections/{COLLECTION}/geofences/{over_long_name}"),
            body: None,
            sentence: "'GeofenceId' must have length at most 100".to_string(),
            member: "GeofenceId",
        },
        BoundRow {
            case: "a map name one character past its length maximum",
            method: "GET",
            path: format!("/maps/v0/maps/{over_long_name}/style-descriptor"),
            body: None,
            sentence: "'MapName' must have length at most 100".to_string(),
            member: "MapName",
        },
        BoundRow {
            case: "a forecast page size one past its range maximum",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/forecast-geofence-events"),
            body: Some(json!({ "DeviceState": device_state(), "MaxResults": 21 })),
            sentence: "'MaxResults' must not be greater than 20".to_string(),
            member: "MaxResults",
        },
        BoundRow {
            case: "a forecast page size one below its range minimum",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/forecast-geofence-events"),
            body: Some(json!({ "DeviceState": device_state(), "MaxResults": 0 })),
            sentence: "'MaxResults' must not be less than 1".to_string(),
            member: "MaxResults",
        },
        BoundRow {
            case: "a geofence listing page size one past its range maximum",
            method: "POST",
            path: format!("/geofencing/v0/collections/{COLLECTION}/list-geofences"),
            body: Some(json!({ "MaxResults": 101 })),
            sentence: "'MaxResults' must not be greater than 100".to_string(),
            member: "MaxResults",
        },
        BoundRow {
            case: "a position listing page size one past its range maximum",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/list-positions"),
            body: Some(json!({ "MaxResults": 101 })),
            sentence: "'MaxResults' must not be greater than 100".to_string(),
            member: "MaxResults",
        },
        BoundRow {
            case: "a position listing page size one below its range minimum",
            method: "POST",
            path: format!("/tracking/v0/trackers/{TRACKER}/list-positions"),
            body: Some(json!({ "MaxResults": 0 })),
            sentence: "'MaxResults' must not be less than 1".to_string(),
            member: "MaxResults",
        },
        BoundRow {
            case: "a place search page size one below its range minimum",
            method: "POST",
            path: format!("/places/v0/indexes/{INDEX}/search/position"),
            body: Some(json!({ "Position": [-123.1, 49.2], "MaxResults": 0 })),
            sentence: "'MaxResults' must not be less than 1".to_string(),
            member: "MaxResults",
        },
        BoundRow {
            case: "a place search page size one past its range maximum",
            method: "POST",
            path: format!("/places/v0/indexes/{INDEX}/search/position"),
            body: Some(json!({ "Position": [-123.1, 49.2], "MaxResults": 51 })),
            sentence: "'MaxResults' must not be greater than 50".to_string(),
            member: "MaxResults",
        },
    ]
}

#[tokio::test]
async fn a_value_outside_a_modelled_bound_is_refused_with_the_members_own_sentence() {
    let router = emulator();
    seed(&router).await;

    let over_long_name = "n".repeat(101);
    for row in bound_rows() {
        let refused = call(&router, row.method, &row.path, row.body.clone()).await;
        assert_bound_refusal(&row, &refused);
        // The sentence states the model's limit, never the value the request sent:
        // neither the rejected identifier nor the page size it asked for.
        let case = row.case;
        for echoed in [over_long_name.as_str(), "21", "51", "101", "11 items"] {
            assert!(
                !refused.message().contains(echoed),
                "case {case:?}: the sentence must echo no value the request sent, \
                 but it carries {echoed:?}: {:?}",
                refused.message()
            );
        }
        // Nor does it carry the generic constraint-validator preamble.
        assert!(
            !refused.message().contains("validation error detected"),
            "case {case:?}: expected this service's own sentence, got {:?}",
            refused.message()
        );
    }
}

#[tokio::test]
async fn a_value_at_a_published_bound_is_inside_it() {
    let router = emulator();
    seed(&router).await;

    // The other side of every bound above: the published limit itself is admitted,
    // so a request at it is not refused for that bound. Each row is served by its
    // own operation, and none of them is a 400.
    let longest_name = "n".repeat(100);
    for (case, method, path, body) in [
        (
            "a geofence batch at its length minimum",
            "POST",
            format!("/geofencing/v0/collections/{COLLECTION}/put-geofences"),
            Some(json!({ "Entries": geofence_entries(1) })),
        ),
        (
            "a geofence batch at its length maximum",
            "POST",
            format!("/geofencing/v0/collections/{COLLECTION}/put-geofences"),
            Some(json!({ "Entries": geofence_entries(10) })),
        ),
        (
            "a position batch at its length maximum",
            "POST",
            format!("/tracking/v0/trackers/{TRACKER}/positions"),
            Some(json!({ "Updates": position_updates(10) })),
        ),
        (
            "an evaluation batch at its length maximum",
            "POST",
            format!("/geofencing/v0/collections/{COLLECTION}/positions"),
            Some(json!({ "DevicePositionUpdates": position_updates(10) })),
        ),
        (
            "a device id at its length maximum",
            "GET",
            format!("/tracking/v0/trackers/{TRACKER}/devices/{longest_name}/positions/latest"),
            None,
        ),
        (
            "a forecast page size at its range maximum",
            "POST",
            format!("/geofencing/v0/collections/{COLLECTION}/forecast-geofence-events"),
            Some(json!({ "DeviceState": device_state(), "MaxResults": 20 })),
        ),
        (
            "a forecast page size at its range minimum",
            "POST",
            format!("/geofencing/v0/collections/{COLLECTION}/forecast-geofence-events"),
            Some(json!({ "DeviceState": device_state(), "MaxResults": 1 })),
        ),
        (
            "a position listing page size at its range maximum",
            "POST",
            format!("/tracking/v0/trackers/{TRACKER}/list-positions"),
            Some(json!({ "MaxResults": 100 })),
        ),
        (
            "a place search page size at its range maximum",
            "POST",
            format!("/places/v0/indexes/{INDEX}/search/position"),
            Some(json!({ "Position": [-123.1, 49.2], "MaxResults": 50 })),
        ),
    ] {
        let answered = call(&router, method, &path, body).await;
        assert_ne!(
            answered.status, 400,
            "case {case:?}: a value at its published bound is inside it, got {} {:?}",
            answered.status, answered.body
        );
    }
}
