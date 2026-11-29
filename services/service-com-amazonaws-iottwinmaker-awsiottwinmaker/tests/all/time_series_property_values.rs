// SPDX-License-Identifier: CC0-1.0

//! The time-series data plane — `BatchPutPropertyValues` and
//! `GetPropertyValueHistory` — end to end over HTTP.
//!
//! RULE under test: `BatchPutPropertyValues` stores each entry's values in the
//! series of the TIME SERIES property its `entityPropertyReference` resolves
//! to, under the instant each value is written for; a reference it cannot
//! resolve refuses the whole call, while an entry whose VALUES it cannot record
//! comes back in `errorEntries` — one error per failed entry, carrying that
//! entry — beside the entries it applied. `GetPropertyValueHistory` reads those
//! values back: the ones its window (both bounds inclusive) and its
//! `propertyFilters` select, in the direction `orderByTime` names, a
//! `maxResults` page at a time, resampled when `interpolation` asks for it. A
//! property that is not a time series property has no history, so naming one is
//! refused rather than answered.
//!
//! The rows of each table below differ along what the rule generalises over:
//! the DATA TYPE the value travels in (`STRING`, `DOUBLE`, `INTEGER`, `LONG`,
//! `BOOLEAN`), the FORM the instant arrives in (an ISO 8601 `Z` instant, one
//! carrying a numeric UTC offset, one carrying a fractional second, and the
//! deprecated `timestamp`), WHICH component carries the property (a top-level
//! one addressed by `componentName` and a composite one addressed by its
//! `componentPath`), how many values and entries one call carries, and every
//! shape of entry the service cannot serve.

use serde_json::{json, Value};

use crate::harness::{connector_functions, data_writer_functions, Emulator};

/// The workspace every case below reads and writes.
const WORKSPACE: &str = "timeseries";

/// The component type whose property definitions mark one property of each data
/// type as a time series property, beside one (`Label`) that is not — the case
/// the data plane serves no value of.
const SENSOR: &str = "com.example.sensor";
/// A component type declaring a COMPOSITE component type of [`SENSOR`], so an
/// entity component of this type carries a composite component addressed by the
/// path `Rig/inner`.
const RIG: &str = "com.example.rig";

/// Instants one minute apart, as the ISO 8601 `Time` a write carries. Written
/// out rather than computed so a failing assertion names the instant it is
/// about.
const T0: &str = "2026-01-01T00:00:00Z";
/// See [`T0`].
const T1: &str = "2026-01-01T00:01:00Z";
/// See [`T0`].
const T2: &str = "2026-01-01T00:02:00Z";
/// See [`T0`].
const T3: &str = "2026-01-01T00:03:00Z";
/// See [`T0`].
const T4: &str = "2026-01-01T00:04:00Z";

/// The workspace, component types and entities every case below uses: one
/// entity carrying a top-level component of [`SENSOR`], and one carrying a
/// component of [`RIG`] with a composite component of [`SENSOR`] inside it.
async fn seed(emulator: &Emulator) {
    let created = emulator.create_workspace(WORKSPACE).await;
    assert_eq!(
        created.status, 200,
        "CreateWorkspace: expected 200, got {created:?}"
    );

    let component_types: Vec<(&str, Value)> = vec![
        (
            SENSOR,
            json!({
                "propertyDefinitions": {
                    "Temp": {"dataType": {"type": "DOUBLE"}, "isTimeSeries": true},
                    "Count": {"dataType": {"type": "INTEGER"}, "isTimeSeries": true},
                    "Ticks": {"dataType": {"type": "LONG"}, "isTimeSeries": true},
                    "Status": {"dataType": {"type": "STRING"}, "isTimeSeries": true},
                    "Online": {"dataType": {"type": "BOOLEAN"}, "isTimeSeries": true},
                    "Label": {"dataType": {"type": "STRING"}},
                    "Tag": {"dataType": {"type": "STRING"}, "isExternalId": true},
                },
                // The write connector a value is set THROUGH: without it no
                // write to this component type's properties is accepted.
                "functions": data_writer_functions(),
            }),
        ),
        (
            RIG,
            json!({"compositeComponentTypes": {"inner": {"componentTypeId": SENSOR}}}),
        ),
    ];
    for (component_type_id, body) in component_types {
        let created = emulator
            .create_component_type(WORKSPACE, component_type_id, body)
            .await;
        assert_eq!(
            created.status, 200,
            "CreateComponentType {component_type_id:?}: expected 200, got {created:?}"
        );
    }

    let entities: Vec<Value> = vec![
        json!({
            "entityId": "unit-1",
            "entityName": "unit-1",
            "components": {"Sensor": {
                "componentTypeId": SENSOR,
                // The external id this component is addressed by where a
                // reference names no entityId.
                "properties": {"Tag": {"value": {"stringValue": "sensor-tag"}}},
            }},
        }),
        json!({
            "entityId": "rig-1",
            "entityName": "rig-1",
            "components": {"Rig": {"componentTypeId": RIG}},
            "compositeComponents": {"Rig/inner": {}},
        }),
    ];
    for body in entities {
        let created = emulator.create_entity(WORKSPACE, body.clone()).await;
        assert_eq!(
            created.status, 200,
            "CreateEntity {body:?}: expected 200, got {created:?}"
        );
    }
}

/// One entry writing `values` to the property `property` of `unit-1`'s
/// top-level `Sensor` component.
fn sensor_entry(property: &str, values: Value) -> Value {
    json!({
        "entityPropertyReference": {
            "entityId": "unit-1",
            "componentName": "Sensor",
            "propertyName": property,
        },
        "propertyValues": values,
    })
}

/// The whole history of one property of `unit-1`'s `Sensor` component, with
/// `extra` merged into the request so a case can add a window, a filter or a
/// page size.
async fn sensor_history(emulator: &Emulator, property: &str, extra: Value) -> crate::harness::Resp {
    let mut body = json!({
        "entityId": "unit-1",
        "componentName": "Sensor",
        "selectedProperties": [property],
    });
    if let Some(extra) = extra.as_object() {
        for (member, value) in extra {
            body[member] = value.clone();
        }
    }
    emulator.get_property_value_history(WORKSPACE, body).await
}

/// Every `(time, value)` pair a history answer reports, series by series, in
/// the order it reports them.
fn reported(response: &crate::harness::Resp) -> Vec<(String, Value)> {
    response
        .member("propertyValues")
        .as_array()
        .map(|series| {
            series
                .iter()
                .flat_map(|one| {
                    one["values"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                })
                .map(|value| {
                    (
                        value["time"].as_str().unwrap_or_default().to_string(),
                        value["value"].clone(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the round-trip table: a value of one data type, written with one
/// form of instant, read back as the value and the instant text the write
/// carried.
#[derive(Debug)]
struct RoundTrip {
    case: &'static str,
    property: &'static str,
    /// The whole modelled `PropertyValue` the entry carries.
    written: fn() -> Value,
    /// The `time` the read reports: the text the write carried, or the
    /// rendering of the instant for a write that carried only the deprecated
    /// `timestamp`.
    expected_time: &'static str,
    /// The `DataValue` the read reports.
    expected_value: fn() -> Value,
    /// A window that holds the value, so the instant the write was READ as is
    /// asserted and not only the text it was echoed with.
    window: fn() -> Value,
}

/// RULE: a value written to a time series property is read back by
/// `GetPropertyValueHistory` as the value and the instant it was written with,
/// whatever data type the value travels in and whatever form the instant
/// arrived in.
#[tokio::test]
async fn a_written_value_reads_back_for_every_data_type_and_instant_form() {
    let emulator = Emulator::new();
    seed(&emulator).await;

    let rows: [RoundTrip; 5] = [
        RoundTrip {
            case: "a STRING value at a Z instant",
            property: "Status",
            written: || json!({"time": T0, "value": {"stringValue": "idle"}}),
            expected_time: T0,
            expected_value: || json!({"stringValue": "idle"}),
            window: || json!({"startTime": T0, "endTime": T0}),
        },
        RoundTrip {
            case: "a DOUBLE value at an instant carrying a fractional second",
            property: "Temp",
            written: || json!({"time": "2026-01-01T00:00:00.250Z", "value": {"doubleValue": 21.5}}),
            expected_time: "2026-01-01T00:00:00.250Z",
            expected_value: || json!({"doubleValue": 21.5}),
            window: || json!({"startTime": T0, "endTime": T1}),
        },
        RoundTrip {
            // The instant is T0 expressed in a +02:00 zone, so a window of
            // exactly T0 holding it is what proves the offset was read.
            case: "an INTEGER value at an instant carrying a numeric UTC offset",
            property: "Count",
            written: || json!({"time": "2026-01-01T02:00:00+02:00", "value": {"integerValue": 7}}),
            expected_time: "2026-01-01T02:00:00+02:00",
            expected_value: || json!({"integerValue": 7}),
            window: || json!({"startTime": T0, "endTime": T0}),
        },
        RoundTrip {
            // 1767312000 is 2026-01-02T00:00:00Z: the deprecated member
            // carries the instant as epoch seconds, and the read reports it as
            // the `time` that replaced it.
            case: "a LONG value at an instant carried by the deprecated timestamp member",
            property: "Ticks",
            written: || json!({"timestamp": 1_767_312_000, "value": {"longValue": 90}}),
            expected_time: "2026-01-02T00:00:00Z",
            expected_value: || json!({"longValue": 90}),
            window: || json!({"startTime": "2026-01-02T00:00:00Z", "endTime": "2026-01-02T00:00:00Z"}),
        },
        RoundTrip {
            case: "a BOOLEAN value at a Z instant",
            property: "Online",
            written: || json!({"time": T1, "value": {"booleanValue": true}}),
            expected_time: T1,
            expected_value: || json!({"booleanValue": true}),
            window: || json!({"startTime": T1, "endTime": T1}),
        },
    ];

    for row in &rows {
        let written = emulator
            .batch_put_property_values(
                WORKSPACE,
                json!([sensor_entry(row.property, json!([(row.written)()]))]),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case {:?}: expected 200, got {written:?}",
            row.case
        );
        assert_eq!(
            written.member("errorEntries"),
            &json!([]),
            "case {:?}: a servable entry earns no error, got {written:?}",
            row.case
        );

        let read = sensor_history(&emulator, row.property, (row.window)()).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected 200 from the history, got {read:?}",
            row.case
        );
        let values = reported(&read);
        assert_eq!(
            values,
            vec![(row.expected_time.to_string(), (row.expected_value)())],
            "case {:?}: expected the written value back, got {read:?}",
            row.case
        );
    }
}

/// One entry of the partial-failure batch: what it writes, and the error code
/// it earns — `None` for an entry the service serves.
#[derive(Debug)]
struct BatchCase {
    case: &'static str,
    entry: fn() -> Value,
    expected_code: Option<&'static str>,
}

/// RULE: once an entry's reference has resolved, what is wrong with that entry's
/// VALUES is that entry's own failure — so a batch mixing entries whose values
/// this service can record with entries whose values it cannot stores the former
/// and reports the latter in `errorEntries`, one `ValidationException` per failed
/// entry, carrying the entry.
#[tokio::test]
async fn a_batch_applies_the_servable_entries_and_reports_the_rest() {
    let emulator = Emulator::new();
    seed(&emulator).await;

    let cases: [BatchCase; 6] = [
        BatchCase {
            case: "a servable write to a top-level component",
            entry: || sensor_entry("Temp", json!([{"time": T0, "value": {"doubleValue": 1.5}}])),
            expected_code: None,
        },
        BatchCase {
            case: "a servable write to a composite component",
            entry: || {
                json!({
                    "entityPropertyReference": {
                        "entityId": "rig-1",
                        "componentPath": "Rig/inner",
                        "propertyName": "Temp",
                    },
                    "propertyValues": [{"time": T0, "value": {"doubleValue": 2.5}}],
                })
            },
            expected_code: None,
        },
        BatchCase {
            case: "a value of another data type than the property's",
            entry: || sensor_entry("Count", json!([{"time": T0, "value": {"stringValue": "seven"}}])),
            expected_code: Some("ValidationException"),
        },
        BatchCase {
            case: "a value carrying neither time nor timestamp",
            entry: || sensor_entry("Ticks", json!([{"value": {"longValue": 6}}])),
            expected_code: Some("ValidationException"),
        },
        BatchCase {
            case: "a value whose time is not an ISO8601 DateTime",
            entry: || {
                sensor_entry(
                    "Status",
                    json!([{"time": "not-a-timestamp-at-all", "value": {"stringValue": "x"}}]),
                )
            },
            expected_code: Some("ValidationException"),
        },
        BatchCase {
            case: "an entry carrying no propertyValues member at all",
            entry: || {
                json!({
                    "entityPropertyReference": {
                        "entityId": "unit-1",
                        "componentName": "Sensor",
                        "propertyName": "Online",
                    },
                })
            },
            expected_code: Some("ValidationException"),
        },
    ];

    let entries: Vec<Value> = cases.iter().map(|case| (case.entry)()).collect();
    let written = emulator
        .batch_put_property_values(WORKSPACE, json!(entries))
        .await;
    assert_eq!(
        written.status, 200,
        "a partially servable batch is answered, not refused: got {written:?}"
    );

    // Every reported error, as the entry it is about and the code it carries.
    let reported_errors: Vec<(Value, String)> = written
        .member("errorEntries")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .flat_map(|entry| entry["errors"].as_array().cloned().unwrap_or_default())
        .map(|error| {
            (
                error["entry"].clone(),
                error["errorCode"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();

    for case in &cases {
        let entry = (case.entry)();
        let found = reported_errors
            .iter()
            .find(|(reported, _)| reported == &entry)
            .map(|(_, code)| code.as_str());
        assert_eq!(
            found, case.expected_code,
            "case {:?}: expected the error code {:?}, got {found:?} in {written:?}",
            case.case, case.expected_code
        );
    }
    let expected_errors = cases
        .iter()
        .filter(|case| case.expected_code.is_some())
        .count();
    assert_eq!(
        reported_errors.len(),
        expected_errors,
        "expected {expected_errors} errors, got {written:?}"
    );

    // The servable entries were applied...
    let temp = sensor_history(&emulator, "Temp", json!({})).await;
    assert_eq!(
        reported(&temp),
        vec![(T0.to_string(), json!({"doubleValue": 1.5}))],
        "the servable top-level write is readable back, got {temp:?}"
    );
    let composite = emulator
        .get_property_value_history(
            WORKSPACE,
            json!({
                "entityId": "rig-1",
                "componentPath": "Rig/inner",
                "selectedProperties": ["Temp"],
            }),
        )
        .await;
    assert_eq!(
        reported(&composite),
        vec![(T0.to_string(), json!({"doubleValue": 2.5}))],
        "the servable composite write is readable back, got {composite:?}"
    );
    // ...and the unservable ones stored nothing.
    for property in ["Count", "Ticks", "Status", "Online"] {
        let read = sensor_history(&emulator, property, json!({})).await;
        assert_eq!(
            reported(&read),
            Vec::new(),
            "property {property:?}: an unservable entry stores nothing, got {read:?}"
        );
    }
}

/// RULE: the instant is the value's identity, so a value written for an instant
/// the series already holds replaces it rather than being appended beside it.
#[tokio::test]
async fn a_value_written_for_a_held_instant_replaces_it() {
    let emulator = Emulator::new();
    seed(&emulator).await;

    let first = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([sensor_entry(
                "Temp",
                json!([{"time": T0, "value": {"doubleValue": 10.0}}])
            )]),
        )
        .await;
    assert_eq!(first.status, 200, "the first write: got {first:?}");

    let second = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([sensor_entry(
                "Temp",
                json!([
                    {"time": T0, "value": {"doubleValue": 20.0}},
                    {"time": T1, "value": {"doubleValue": 30.0}},
                ])
            )]),
        )
        .await;
    assert_eq!(second.status, 200, "the second write: got {second:?}");

    let read = sensor_history(&emulator, "Temp", json!({})).await;
    assert_eq!(
        reported(&read),
        vec![
            (T0.to_string(), json!({"doubleValue": 20.0})),
            (T1.to_string(), json!({"doubleValue": 30.0})),
        ],
        "the instant written twice holds one value, got {read:?}"
    );
}

/// One row of the selection table: what the read asks for beside the property,
/// and the values it reports.
#[derive(Debug)]
struct Selection {
    case: &'static str,
    request: fn() -> Value,
    expected: fn() -> Vec<(String, Value)>,
}

/// One value of the seeded series, as the pair a read reports.
fn seeded(time: &str, value: f64) -> (String, Value) {
    (time.to_string(), json!({"doubleValue": value}))
}

/// RULE: a history read reports the values its window (both bounds inclusive)
/// and its `propertyFilters` select, in the direction `orderByTime` names.
#[tokio::test]
async fn the_window_the_filters_and_the_order_select_what_a_history_reports() {
    let emulator = Emulator::new();
    seed(&emulator).await;
    let written = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([sensor_entry(
                "Temp",
                json!([
                    {"time": T0, "value": {"doubleValue": 10.0}},
                    {"time": T1, "value": {"doubleValue": 20.0}},
                    {"time": T2, "value": {"doubleValue": 30.0}},
                    {"time": T3, "value": {"doubleValue": 40.0}},
                    {"time": T4, "value": {"doubleValue": 50.0}},
                ])
            )]),
        )
        .await;
    assert_eq!(written.status, 200, "seeding the series: got {written:?}");

    let rows: [Selection; 7] = [
        Selection {
            case: "no window at all",
            request: || json!({}),
            expected: || {
                vec![
                    seeded(T0, 10.0),
                    seeded(T1, 20.0),
                    seeded(T2, 30.0),
                    seeded(T3, 40.0),
                    seeded(T4, 50.0),
                ]
            },
        },
        Selection {
            case: "a window whose bounds are values of the series",
            request: || json!({"startTime": T1, "endTime": T3}),
            expected: || vec![seeded(T1, 20.0), seeded(T2, 30.0), seeded(T3, 40.0)],
        },
        Selection {
            case: "a window open at its earlier end",
            request: || json!({"endTime": T1}),
            expected: || vec![seeded(T0, 10.0), seeded(T1, 20.0)],
        },
        Selection {
            // 1767225660 is T1 as epoch seconds: the deprecated member bounds
            // the window the same way the ISO 8601 one does.
            case: "a window bounded by the deprecated startDateTime",
            request: || json!({"startDateTime": 1_767_225_660i64}),
            expected: || {
                vec![
                    seeded(T1, 20.0),
                    seeded(T2, 30.0),
                    seeded(T3, 40.0),
                    seeded(T4, 50.0),
                ]
            },
        },
        Selection {
            case: "newest first",
            request: || json!({"orderByTime": "DESCENDING"}),
            expected: || {
                vec![
                    seeded(T4, 50.0),
                    seeded(T3, 40.0),
                    seeded(T2, 30.0),
                    seeded(T1, 20.0),
                    seeded(T0, 10.0),
                ]
            },
        },
        Selection {
            case: "a filter on the value",
            request: || {
                json!({"propertyFilters": [
                    {"propertyName": "Temp", "operator": ">", "value": {"doubleValue": 30.0}},
                ]})
            },
            expected: || vec![seeded(T3, 40.0), seeded(T4, 50.0)],
        },
        Selection {
            case: "a filter naming no operator, which compares for equality",
            request: || {
                json!({"propertyFilters": [
                    {"propertyName": "Temp", "value": {"doubleValue": 30.0}},
                ]})
            },
            expected: || vec![seeded(T2, 30.0)],
        },
    ];

    for row in &rows {
        let read = sensor_history(&emulator, "Temp", (row.request)()).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected 200, got {read:?}",
            row.case
        );
        assert_eq!(
            reported(&read),
            (row.expected)(),
            "case {:?}: the wrong values came back, got {read:?}",
            row.case
        );
        assert!(
            read.member("nextToken").is_null(),
            "case {:?}: a whole answer carries no nextToken, got {read:?}",
            row.case
        );
    }
}

/// RULE: `maxResults` caps how many values one answer carries and `nextToken`
/// resumes at the next one, so paging a history walks every value exactly once.
#[tokio::test]
async fn a_history_pages_through_every_value_once() {
    let emulator = Emulator::new();
    seed(&emulator).await;
    let written = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([sensor_entry(
                "Temp",
                json!([
                    {"time": T0, "value": {"doubleValue": 10.0}},
                    {"time": T1, "value": {"doubleValue": 20.0}},
                    {"time": T2, "value": {"doubleValue": 30.0}},
                    {"time": T3, "value": {"doubleValue": 40.0}},
                    {"time": T4, "value": {"doubleValue": 50.0}},
                ])
            )]),
        )
        .await;
    assert_eq!(written.status, 200, "seeding the series: got {written:?}");

    let mut walked = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..5 {
        let mut request = json!({"maxResults": 2});
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let read = sensor_history(&emulator, "Temp", request).await;
        assert_eq!(
            read.status, 200,
            "page {page}: expected 200, got {read:?}"
        );
        let values = reported(&read);
        assert!(
            values.len() <= 2,
            "page {page}: expected at most 2 values, got {read:?}"
        );
        walked.extend(values);
        token = read
            .member("nextToken")
            .as_str()
            .map(std::string::ToString::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(token, None, "the walk ends with no further page: {walked:?}");
    assert_eq!(
        walked,
        vec![
            seeded(T0, 10.0),
            seeded(T1, 20.0),
            seeded(T2, 30.0),
            seeded(T3, 40.0),
            seeded(T4, 50.0),
        ],
        "paging walks every value once, in time order"
    );
}

/// RULE: `interpolation` reports the series resampled at a fixed interval
/// across the window — a point where a value was written carries that value and
/// a point between two of them carries the value `LINEAR` interpolation puts
/// there.
#[tokio::test]
async fn linear_interpolation_resamples_the_window() {
    let emulator = Emulator::new();
    seed(&emulator).await;
    let written = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([sensor_entry(
                "Temp",
                json!([
                    {"time": T0, "value": {"doubleValue": 10.0}},
                    {"time": T2, "value": {"doubleValue": 30.0}},
                ])
            )]),
        )
        .await;
    assert_eq!(written.status, 200, "seeding the series: got {written:?}");

    let read = sensor_history(
        &emulator,
        "Temp",
        json!({
            "startTime": T0,
            "endTime": T2,
            "interpolation": {"interpolationType": "LINEAR", "intervalInSeconds": 60},
        }),
    )
    .await;
    assert_eq!(read.status, 200, "an interpolated read: got {read:?}");
    assert_eq!(
        reported(&read),
        vec![
            (T0.to_string(), json!({"doubleValue": 10.0})),
            // Halfway between the two written values, one minute after the
            // first: the point `LINEAR` interpolation puts there.
            (T1.to_string(), json!({"doubleValue": 20.0})),
            (T2.to_string(), json!({"doubleValue": 30.0})),
        ],
        "expected the series resampled every 60 seconds, got {read:?}"
    );
}

/// RULE: a cross-entity read — one naming a `componentTypeId` and no entity —
/// reports one series per INSTANCE of that component type, each carrying the
/// reference that names the component it came out of.
#[tokio::test]
async fn a_component_type_read_reports_every_instance_of_it() {
    let emulator = Emulator::new();
    seed(&emulator).await;
    let written = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([
                sensor_entry("Temp", json!([{"time": T0, "value": {"doubleValue": 11.0}}])),
                {
                    "entityPropertyReference": {
                        "entityId": "rig-1",
                        "componentPath": "Rig/inner",
                        "propertyName": "Temp",
                    },
                    "propertyValues": [{"time": T1, "value": {"doubleValue": 22.0}}],
                },
            ]),
        )
        .await;
    assert_eq!(written.status, 200, "seeding both instances: got {written:?}");
    assert_eq!(
        written.member("errorEntries"),
        &json!([]),
        "both entries are servable, got {written:?}"
    );

    let read = emulator
        .get_property_value_history(
            WORKSPACE,
            json!({"componentTypeId": SENSOR, "selectedProperties": ["Temp"]}),
        )
        .await;
    assert_eq!(read.status, 200, "a cross-entity read: got {read:?}");

    // One series per instance, each named by its own reference: the composite
    // one by its `componentPath`, the top-level one by its `componentName`.
    let series: Vec<(Value, Vec<(String, Value)>)> = read
        .member("propertyValues")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|one| {
            let values = one["values"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|value| {
                    (
                        value["time"].as_str().unwrap_or_default().to_string(),
                        value["value"].clone(),
                    )
                })
                .collect();
            (one["entityPropertyReference"].clone(), values)
        })
        .collect();
    assert_eq!(
        series,
        vec![
            (
                json!({
                    "entityId": "rig-1",
                    "componentName": "inner",
                    "componentPath": "Rig/inner",
                    "propertyName": "Temp",
                }),
                vec![(T1.to_string(), json!({"doubleValue": 22.0}))],
            ),
            (
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "propertyName": "Temp",
                }),
                vec![(T0.to_string(), json!({"doubleValue": 11.0}))],
            ),
        ],
        "expected one series per instance of {SENSOR}, got {read:?}"
    );
}

/// One refused request: what it asks for, and the status and error code it has
/// to be answered with.
#[derive(Debug)]
struct Refusal {
    case: &'static str,
    workspace_id: &'static str,
    request: fn() -> Value,
    status: u16,
    error: &'static str,
}

/// RULE: a history read that addresses nothing readable is refused, naming what
/// about it cannot be served — a property that is not a time series property,
/// or is none of the addressed component's, and an unreadable window, order,
/// interpolation, page size or token are `ValidationException`s; a workspace,
/// entity, component or component type the store does not hold is a
/// `ResourceNotFoundException`.
#[tokio::test]
async fn a_history_read_refuses_what_it_cannot_serve() {
    let emulator = Emulator::new();
    seed(&emulator).await;

    let refusals: [Refusal; 14] = [
        Refusal {
            case: "a window whose start comes after its end",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Temp"],
                    "startTime": T3,
                    "endTime": T1,
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "a property that is not a time series property",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Label"],
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "a property the component does not have",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Nowhere"],
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "an entity the workspace does not hold",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "ghost-9",
                    "componentName": "Sensor",
                    "selectedProperties": ["Temp"],
                })
            },
            status: 404,
            error: "ResourceNotFoundException",
        },
        Refusal {
            case: "a component the entity does not have",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Absent",
                    "selectedProperties": ["Temp"],
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "a componentPath no component of the entity sits at",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "rig-1",
                    "componentPath": "Rig/elsewhere",
                    "selectedProperties": ["Temp"],
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "a workspace the store does not hold",
            workspace_id: "nosuchworkspace",
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Temp"],
                })
            },
            status: 404,
            error: "ResourceNotFoundException",
        },
        Refusal {
            case: "a componentType the workspace does not hold",
            workspace_id: WORKSPACE,
            request: || json!({"componentTypeId": "com.example.absent", "selectedProperties": ["Temp"]}),
            status: 404,
            error: "ResourceNotFoundException",
        },
        Refusal {
            case: "a request addressing neither an entity nor a component type",
            workspace_id: WORKSPACE,
            request: || json!({"selectedProperties": ["Temp"]}),
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "an entity with no component named",
            workspace_id: WORKSPACE,
            request: || json!({"entityId": "unit-1", "selectedProperties": ["Temp"]}),
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "a time direction the model does not define",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Temp"],
                    "orderByTime": "SIDEWAYS",
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "a startTime that is not an ISO8601 DateTime",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Temp"],
                    "startTime": "this-is-not-a-time!!",
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "an interpolation with no window to space its points across",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Temp"],
                    "interpolation": {"interpolationType": "LINEAR", "intervalInSeconds": 60},
                })
            },
            status: 400,
            error: "ValidationException",
        },
        Refusal {
            case: "a page size of zero, which the member's minimum of 1 refuses",
            workspace_id: WORKSPACE,
            request: || {
                json!({
                    "entityId": "unit-1",
                    "componentName": "Sensor",
                    "selectedProperties": ["Temp"],
                    "maxResults": 0,
                })
            },
            status: 400,
            error: "ValidationException",
        },
    ];

    for refusal in &refusals {
        let read = emulator
            .get_property_value_history(refusal.workspace_id, (refusal.request)())
            .await;
        assert_eq!(
            read.status, refusal.status,
            "case {:?}: expected status {}, got {read:?}",
            refusal.case, refusal.status
        );
        assert_eq!(
            read.error_type.as_deref(),
            Some(refusal.error),
            "case {:?}: expected the error code {}, got {read:?}",
            refusal.case,
            refusal.error
        );
    }
}

/// RULE: a reference carrying no `entityId` names the component by the EXTERNAL
/// ID one of its properties is, so the write lands on the component carrying
/// that id — and an id no component of the workspace carries resolves to no
/// component at all, which refuses the whole request.
#[tokio::test]
async fn an_external_id_reference_addresses_the_component_carrying_it() {
    let emulator = Emulator::new();
    seed(&emulator).await;

    let written = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([
                {
                    "entityPropertyReference": {
                        "externalIdProperty": {"Tag": "sensor-tag"},
                        "propertyName": "Temp",
                    },
                    "propertyValues": [{"time": T0, "value": {"doubleValue": 12.0}}],
                },
            ]),
        )
        .await;
    assert_eq!(written.status, 200, "an external-id write: got {written:?}");
    assert_eq!(
        written.member("errorEntries"),
        &json!([]),
        "the carried id earns no error, got {written:?}"
    );

    let read = sensor_history(&emulator, "Temp", json!({})).await;
    assert_eq!(
        reported(&read),
        vec![(T0.to_string(), json!({"doubleValue": 12.0}))],
        "the external-id write lands on the component carrying the id, got {read:?}"
    );

    // An id nothing carries is an unresolvable reference, so the request is
    // refused as a whole and the entry beside it stores nothing either.
    let refused = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([
                {
                    "entityPropertyReference": {
                        "externalIdProperty": {"Tag": "carried-by-nobody"},
                        "propertyName": "Temp",
                    },
                    "propertyValues": [{"time": T1, "value": {"doubleValue": 13.0}}],
                },
                sensor_entry("Temp", json!([{"time": T2, "value": {"doubleValue": 14.0}}])),
            ]),
        )
        .await;
    assert_eq!(
        (refused.status, refused.error_type.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "an id nothing carries: expected 404 ResourceNotFoundException, got {refused:?}"
    );
    let unchanged = sensor_history(&emulator, "Temp", json!({})).await;
    assert_eq!(
        reported(&unchanged),
        vec![(T0.to_string(), json!({"doubleValue": 12.0}))],
        "a refused request stores nothing, got {unchanged:?}"
    );
}

/// RULE: the interpolated points one ANSWER carries are capped across every
/// series in it, so a request whose scope multiplies a window that is fine for
/// one series past that ceiling is refused rather than computed.
#[tokio::test]
async fn an_interpolation_too_large_for_one_answer_is_refused() {
    let emulator = Emulator::new();
    seed(&emulator).await;
    let written = emulator
        .batch_put_property_values(
            WORKSPACE,
            json!([
                sensor_entry("Temp", json!([{"time": T0, "value": {"doubleValue": 1.0}}])),
                {
                    "entityPropertyReference": {
                        "entityId": "rig-1",
                        "componentPath": "Rig/inner",
                        "propertyName": "Temp",
                    },
                    "propertyValues": [{"time": T0, "value": {"doubleValue": 2.0}}],
                },
            ]),
        )
        .await;
    assert_eq!(written.status, 200, "seeding both instances: got {written:?}");

    // 6001 points per series — inside the ceiling on its own — times the two
    // instances of the component type is past it.
    let read = emulator
        .get_property_value_history(
            WORKSPACE,
            json!({
                "componentTypeId": SENSOR,
                "selectedProperties": ["Temp"],
                "startTime": T0,
                "endTime": "2026-01-01T01:40:00Z",
                "interpolation": {"interpolationType": "LINEAR", "intervalInSeconds": 1},
            }),
        )
        .await;
    assert_eq!(
        read.status, 400,
        "an answer-wide interpolation past the ceiling: expected 400, got {read:?}"
    );
    assert_eq!(
        read.error_type.as_deref(),
        Some("ValidationException"),
        "an answer-wide interpolation past the ceiling: expected ValidationException, got {read:?}"
    );
}

/// RULE: the workspace is the resource the request is addressed to, so a write
/// to one the store does not hold is the operation's own
/// `ResourceNotFoundException` rather than a per-entry error.
#[tokio::test]
async fn a_write_to_an_unheld_workspace_is_refused_whole() {
    let emulator = Emulator::new();
    seed(&emulator).await;

    let written = emulator
        .batch_put_property_values(
            "nosuchworkspace",
            json!([sensor_entry(
                "Temp",
                json!([{"time": T0, "value": {"doubleValue": 1.0}}])
            )]),
        )
        .await;
    assert_eq!(
        written.status, 404,
        "a write to an unheld workspace: expected 404, got {written:?}"
    );
    assert_eq!(
        written.error_type.as_deref(),
        Some("ResourceNotFoundException"),
        "a write to an unheld workspace: expected ResourceNotFoundException, got {written:?}"
    );
}

// ---------------------------------------------------------------------------
// The DATA CONNECTORS: an externally stored property's values are the
// connector's, not this service's.
// ---------------------------------------------------------------------------

/// The workspace the connector-backed cases below read and write. A second
/// workspace, so the suite's own fixtures cannot be confused with these.
const CONNECTED: &str = "connected";
/// The entity the connector-backed component sits on, and the component itself.
const CONNECTED_ENTITY: &str = "unit-c";
const CONNECTED_COMPONENT: &str = "Climate";

/// The names the service resolves a component type's data connectors under,
/// read off the service's own catalogue rather than spelled here.
fn writer_name() -> &'static str {
    service_com_amazonaws_iottwinmaker_awsiottwinmaker::state::DATA_WRITER_FUNCTION
}
/// See [`writer_name`].
fn reader_name() -> &'static str {
    service_com_amazonaws_iottwinmaker_awsiottwinmaker::state::DATA_READER_FUNCTION
}

/// A connector handler that REFUSES any value below zero and accepts the rest —
/// a domain rule only the external store knows — answering the `errorEntries`
/// the data-connector interface defines, each error carrying the entry it
/// refused.
const REFUSING_WRITER: &str = r#"
def lambda_handler(event, context):
    refusals = []
    for entry in event["entries"]:
        name = entry["entityPropertyReference"]["propertyName"]
        for value in entry.get("propertyValues", []):
            number = value.get("value", {}).get("doubleValue")
            if number is not None and number < 0:
                refusals.append({"errors": [{
                    "errorCode": "NegativeReading",
                    "errorMessage": "%s reading %s is below zero" % (name, number),
                    "entry": entry,
                }]})
                break
    return {"errorEntries": refusals}
"#;

/// A connector handler that raises, which is a connector that FAILED.
const FAILING_CONNECTOR: &str = r#"
def lambda_handler(event, context):
    raise RuntimeError("the external store is unreachable")
"#;

/// A reader connector handler serving `points` values spaced `step` seconds
/// apart from the window's start, paged by a continuation of its OWN making (a
/// plain decimal offset) — the shape the data-connector interface defines, with
/// the instant on the epoch-second member it admits.
fn serving_reader(points: usize, step: i64) -> String {
    format!(
        r#"
POINTS = {points}
STEP = {step}


def lambda_handler(event, context):
    start = int(event["startDateTime"])
    offset = 0
    token = event.get("nextToken")
    if token:
        offset = int(token.split("-")[1])
    limit = int(event.get("maxResults", 100))
    end = min(offset + limit, POINTS)
    values = []
    for index in range(offset, end):
        values.append({{
            "timestamp": start + (index + 1) * STEP,
            "value": {{"doubleValue": float(index)}},
        }})
    answer = {{"propertyValues": [{{
        "entityPropertyReference": {{
            "entityId": event.get("entityId"),
            "componentName": event.get("componentName"),
            "propertyName": event["selectedProperties"][0],
        }},
        "values": values,
    }}]}}
    if end < POINTS:
        answer["nextToken"] = "offset-%d" % end
    return answer
"#
    )
}

/// A workspace holding one component type whose two DOUBLE properties are
/// `isStoredExternally` time series properties, with the connectors
/// `function_names` all implemented by the Lambda function whose handler is
/// `source`, and one entity carrying a component of it.
///
/// The function is created through AWS Lambda's own wire, so the connector a
/// case asserts about is a function that service holds and runs.
async fn connected(function_names: &[&str], source: &str) -> Emulator {
    let emulator = Emulator::with_lambda();
    let arn = emulator
        .create_lambda_function("twinmaker-connector", source)
        .await;
    let created = emulator.create_workspace(CONNECTED).await;
    assert_eq!(
        created.status, 200,
        "CreateWorkspace {CONNECTED:?}: expected 200, got {created:?}"
    );
    let external = json!({
        "dataType": {"type": "DOUBLE"},
        "isTimeSeries": true,
        "isStoredExternally": true,
    });
    let created = emulator
        .create_component_type(
            CONNECTED,
            "com.example.connected",
            json!({
                "propertyDefinitions": {
                    "Temperature": external,
                    "Humidity": external,
                    // One property this service stores itself, so a case can
                    // tell the two halves of a read apart.
                    "Local": {"dataType": {"type": "DOUBLE"}, "isTimeSeries": true},
                },
                "functions": connector_functions(function_names, &arn),
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "CreateComponentType: expected 200, got {created:?}"
    );
    let created = emulator
        .create_entity(
            CONNECTED,
            json!({
                "entityId": CONNECTED_ENTITY,
                "entityName": CONNECTED_ENTITY,
                "components": {CONNECTED_COMPONENT: {"componentTypeId": "com.example.connected"}},
            }),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "CreateEntity: expected 200, got {created:?}"
    );
    emulator
}

/// One entry writing one DOUBLE value to `property` of the connector-backed
/// component.
fn connected_entry(property: &str, number: f64) -> Value {
    json!({
        "entityPropertyReference": {
            "entityId": CONNECTED_ENTITY,
            "componentName": CONNECTED_COMPONENT,
            "propertyName": property,
        },
        "propertyValues": [{"time": T0, "value": {"doubleValue": number}}],
    })
}

/// Every reported error of a batch write as `(propertyName, the doubleValues the
/// refused entry carried, errorCode, errorMessage)`, in the order it reported
/// them — the whole of what a client matching a refusal to what it sent reads.
fn refusals(response: &crate::harness::Resp) -> Vec<(String, Vec<f64>, String, String)> {
    response
        .member("errorEntries")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .flat_map(|entry| entry["errors"].as_array().cloned().unwrap_or_default())
        .map(|error| {
            let entry = &error["entry"];
            (
                entry["entityPropertyReference"]["propertyName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                entry["propertyValues"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|value| value["value"]["doubleValue"].as_f64())
                    .collect(),
                error["errorCode"].as_str().unwrap_or_default().to_string(),
                error["errorMessage"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// One row of the write table: the entries the batch carries, and the values the
/// connector refuses out of them.
struct WriteCase {
    case: &'static str,
    /// The `(propertyName, value)` pairs the batch writes, in request order.
    entries: Vec<(&'static str, f64)>,
    /// The positions in that batch the connector refuses.
    refused: Vec<usize>,
}

/// RULE: a property whose definition says its values are stored EXTERNALLY is
/// written through the component type's `dataWriter` connector, so that Lambda's
/// verdict is what the entry comes to — every entry it refuses comes back as one
/// `ErrorEntry` carrying its own `errorCode`, its own `errorMessage` and the
/// REQUEST entry it refused, the call still answers HTTP 200, and only what the
/// connector accepted is readable afterwards.
///
/// The rows differ along what the rule generalises over: how many of the batch's
/// entries the connector refuses (all of them, one of two, none at all, one
/// inside a longer batch), WHICH property each entry writes, and WHERE the
/// refused entry sits in the request.
#[tokio::test]
async fn an_externally_stored_write_comes_to_what_its_connector_decides() {
    let rows: Vec<WriteCase> = vec![
        WriteCase {
            case: "every entry refused",
            entries: vec![("Temperature", -1.25), ("Humidity", -7.5)],
            refused: vec![0, 1],
        },
        WriteCase {
            case: "one refused entry beside an accepted one",
            entries: vec![("Temperature", -3.5), ("Humidity", 41.0)],
            refused: vec![0],
        },
        WriteCase {
            case: "nothing refused",
            entries: vec![("Temperature", 21.5), ("Humidity", 40.0)],
            refused: vec![],
        },
        WriteCase {
            case: "a refusal in the middle of a longer batch",
            entries: vec![
                ("Temperature", 1.0),
                ("Humidity", -6.75),
                ("Temperature", 2.0),
            ],
            refused: vec![1],
        },
    ];

    for row in rows {
        let case = row.case;
        // Only the WRITE connector is declared, so what the service holds
        // afterwards is what the read reports.
        let emulator = connected(&[writer_name()], REFUSING_WRITER).await;
        let written = emulator
            .batch_put_property_values(
                CONNECTED,
                Value::Array(
                    row.entries
                        .iter()
                        .map(|(property, number)| connected_entry(property, *number))
                        .collect(),
                ),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: a connector's verdict is reported in errorEntries, not by status, \
             got {written:?}"
        );
        let expected: Vec<(String, Vec<f64>, String, String)> = row
            .refused
            .iter()
            .map(|position| {
                let (property, number) = row.entries[*position];
                (
                    property.to_string(),
                    vec![number],
                    "NegativeReading".to_string(),
                    format!("{property} reading {number} is below zero"),
                )
            })
            .collect();
        let reported = refusals(&written);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the connector's refusals against the entries it refused, \
             got {reported:?}"
        );

        // Only the accepted entries are readable: the connector refused the
        // rest, so this service holds no value for them.
        for property in ["Temperature", "Humidity"] {
            let accepted: Vec<f64> = row
                .entries
                .iter()
                .enumerate()
                .filter(|(position, (name, _))| {
                    *name == property && !row.refused.contains(position)
                })
                .map(|(_, (_, number))| *number)
                .collect();
            let read = emulator
                .get_property_value_history(
                    CONNECTED,
                    json!({
                        "entityId": CONNECTED_ENTITY,
                        "componentName": CONNECTED_COMPONENT,
                        "selectedProperties": [property],
                    }),
                )
                .await;
            assert_eq!(
                read.status, 200,
                "case {case:?}/{property}: expected 200 from the read back, got {read:?}"
            );
            let held: Vec<f64> = reported_values(&read);
            // One instant per entry, so a property written twice reads back as
            // the LAST value accepted for it.
            let expected: Vec<f64> = accepted.into_iter().next_back().into_iter().collect();
            assert_eq!(
                held, expected,
                "case {case:?}/{property}: expected only what the connector accepted to be \
                 readable, got {read:?}"
            );
        }
    }
}

/// Every `doubleValue` a history answer reports, in the order it reports them.
fn reported_values(response: &crate::harness::Resp) -> Vec<f64> {
    reported(response)
        .into_iter()
        .filter_map(|(_, value)| value["doubleValue"].as_f64())
        .collect()
}

/// RULE: a `dataWriter` connector that served no verdict wrote nothing, so every
/// entry it was to write comes back as that failure and none of the values is
/// readable afterwards.
#[tokio::test]
async fn a_write_through_a_connector_that_failed_reports_every_entry() {
    let emulator = connected(&[writer_name()], FAILING_CONNECTOR).await;
    let written = emulator
        .batch_put_property_values(
            CONNECTED,
            json!([
                connected_entry("Temperature", 21.5),
                connected_entry("Humidity", 40.0),
            ]),
        )
        .await;
    assert_eq!(
        written.status, 200,
        "a connector that failed is reported per entry, not by status, got {written:?}"
    );
    let reported = refusals(&written);
    let codes: Vec<&str> = reported
        .iter()
        .map(|(_, _, code, _)| code.as_str())
        .collect();
    assert_eq!(
        codes,
        vec!["ConnectorFailureException", "ConnectorFailureException"],
        "expected every entry the connector was to write to be reported, got {reported:?}"
    );
    let properties: Vec<&str> = reported
        .iter()
        .map(|(property, _, _, _)| property.as_str())
        .collect();
    assert_eq!(
        properties,
        vec!["Temperature", "Humidity"],
        "expected each report to carry the entry it is about, got {reported:?}"
    );

    for property in ["Temperature", "Humidity"] {
        let read = emulator
            .get_property_value_history(
                CONNECTED,
                json!({
                    "entityId": CONNECTED_ENTITY,
                    "componentName": CONNECTED_COMPONENT,
                    "selectedProperties": [property],
                }),
            )
            .await;
        assert_eq!(
            read.status, 200,
            "{property}: expected 200 from the read back, got {read:?}"
        );
        assert!(
            reported_values(&read).is_empty(),
            "{property}: a write nothing performed leaves nothing readable, got {read:?}"
        );
    }
}

/// One row of the paging table: how many points the connector serves and the
/// page size the read asks for.
struct PageCase {
    case: &'static str,
    points: usize,
    max_results: usize,
    /// The sizes of the pages the walk reports, in order.
    sizes: Vec<usize>,
}

/// The instants a reader connector serving `points` values spaced
/// [`CONNECTOR_STEP_SECONDS`] apart from [`T0`] reports them at, as the `time` a
/// read renders.
///
/// Built from the service's own rendering of an instant rather than written out,
/// so the row states where the points are and not how a timestamp is spelled.
fn connector_times(points: usize) -> Vec<String> {
    let start = service_com_amazonaws_iottwinmaker_awsiottwinmaker::state::instant_of_time(T0)
        .expect("the window start is an instant");
    (0..points)
        .map(|index| {
            let at = start
                + i128::from(CONNECTOR_STEP_SECONDS)
                    * (index as i128 + 1)
                    * service_com_amazonaws_iottwinmaker_awsiottwinmaker::state::NANOS_PER_SECOND;
            service_com_amazonaws_iottwinmaker_awsiottwinmaker::state::time_of_instant(at)
                .expect("the point is an instant")
        })
        .collect()
}

/// How far apart the reader connector below spaces the points it serves.
const CONNECTOR_STEP_SECONDS: i64 = 60;

/// RULE: a property whose values are stored EXTERNALLY is read through the
/// component type's `dataReader` connector, so the series the answer reports is
/// the connector's own — paged by `maxResults`, with a `nextToken` of the
/// SERVICE's minting over the connector's continuation (never the connector's
/// raw token), and a walk that ends with no token and with every point reported
/// exactly once.
///
/// The rows differ along what the rule generalises over: how many points the
/// connector serves and the page size the read asks for — a walk of several
/// pages with a short last one, one of exactly full pages, one page that holds
/// the whole series, and a series with no points at all.
#[tokio::test]
async fn an_externally_stored_history_is_the_series_its_connector_serves() {
    let rows: Vec<PageCase> = vec![
        PageCase {
            case: "seven points at a page size of three",
            points: 7,
            max_results: 3,
            sizes: vec![3, 3, 1],
        },
        PageCase {
            case: "four points at a page size of two",
            points: 4,
            max_results: 2,
            sizes: vec![2, 2],
        },
        PageCase {
            case: "one page holding the whole series",
            points: 5,
            max_results: 5,
            sizes: vec![5],
        },
        PageCase {
            case: "a page size larger than the series",
            points: 2,
            max_results: 10,
            sizes: vec![2],
        },
        PageCase {
            case: "a connector serving no points at all",
            points: 0,
            max_results: 3,
            sizes: vec![],
        },
    ];

    for row in rows {
        let case = row.case;
        let emulator = connected(
            &[reader_name()],
            &serving_reader(row.points, CONNECTOR_STEP_SECONDS),
        )
        .await;

        let mut sizes: Vec<usize> = Vec::new();
        let mut walked: Vec<String> = Vec::new();
        let mut values: Vec<f64> = Vec::new();
        let mut next_token: Option<String> = None;
        loop {
            let mut body = json!({
                "entityId": CONNECTED_ENTITY,
                "componentName": CONNECTED_COMPONENT,
                "selectedProperties": ["Temperature"],
                "startTime": T0,
                "orderByTime": "ASCENDING",
                "maxResults": row.max_results,
            });
            if let Some(token) = &next_token {
                body["nextToken"] = json!(token);
            }
            let page = emulator.get_property_value_history(CONNECTED, body).await;
            assert_eq!(
                page.status, 200,
                "case {case:?}: expected 200 from a page of the walk, got {page:?}"
            );
            let reported = reported(&page);
            if !reported.is_empty() {
                sizes.push(reported.len());
            }
            walked.extend(reported.iter().map(|(time, _)| time.clone()));
            values.extend(
                reported
                    .iter()
                    .filter_map(|(_, value)| value["doubleValue"].as_f64()),
            );

            next_token = page.member("nextToken").as_str().map(str::to_string);
            let Some(token) = next_token.clone() else {
                break;
            };
            // The token is the SERVICE's own, not the connector's offset.
            assert!(
                !token.starts_with("offset-"),
                "case {case:?}: the page token must be the service's own, got {token:?}"
            );
            assert!(
                sizes.len() < row.sizes.len() + 2,
                "case {case:?}: the walk must end, got pages {sizes:?}"
            );
        }

        assert_eq!(
            sizes, row.sizes,
            "case {case:?}: expected the pages {:?}, got {sizes:?}",
            row.sizes
        );
        assert_eq!(
            walked,
            connector_times(row.points),
            "case {case:?}: expected every point of the connector's series exactly once, got \
             {walked:?}"
        );
        let expected: Vec<f64> = (0..row.points).map(|index| index as f64).collect();
        assert_eq!(
            values, expected,
            "case {case:?}: expected the values the connector served, got {values:?}"
        );
    }
}

/// RULE: a `nextToken` the history read did not issue is refused 400
/// `ValidationException` naming the token — including the connector's OWN
/// continuation, which is the service's to carry and never a caller's to
/// present.
#[tokio::test]
async fn a_history_read_refuses_a_token_it_did_not_issue() {
    let emulator = connected(&[reader_name()], &serving_reader(7, CONNECTOR_STEP_SECONDS)).await;
    let first = emulator
        .get_property_value_history(
            CONNECTED,
            json!({
                "entityId": CONNECTED_ENTITY,
                "componentName": CONNECTED_COMPONENT,
                "selectedProperties": ["Temperature"],
                "startTime": T0,
                "maxResults": 3,
            }),
        )
        .await;
    assert_eq!(first.status, 200, "the first page: got {first:?}");
    let issued = first
        .member("nextToken")
        .as_str()
        .unwrap_or_else(|| panic!("the first page left points over, so it mints a token: {first:?}"))
        .to_string();

    // The rows differ along what the forged token IS: the connector's own
    // continuation, a position inside it, text of no envelope at all, and the
    // token this read DID issue with one digit re-rendered.
    let forged: Vec<(&str, String)> = vec![
        ("the connector's own continuation", "offset-3".to_string()),
        ("a plain decimal", "3".to_string()),
        ("text of no envelope", "not-a-token".to_string()),
        ("the issued token, re-rendered", issued.to_uppercase()),
    ];
    for (what, token) in forged {
        assert_ne!(
            token, issued,
            "case {what:?}: a row must differ from the token that was issued"
        );
        let refused = emulator
            .get_property_value_history(
                CONNECTED,
                json!({
                    "entityId": CONNECTED_ENTITY,
                    "componentName": CONNECTED_COMPONENT,
                    "selectedProperties": ["Temperature"],
                    "startTime": T0,
                    "maxResults": 3,
                    "nextToken": token,
                }),
            )
            .await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (400, Some("ValidationException")),
            "case {what:?}: expected the modelled refusal, got {refused:?}"
        );
        let expected = format!("Pagination token provided is invalid: {token}");
        assert_eq!(
            refused.member("message").as_str(),
            Some(expected.as_str()),
            "case {what:?}: expected the refusal to read {expected:?}, got {refused:?}"
        );
    }

    // The other side of the rule: the token the read DID issue resumes, and the
    // page it serves is the one the first page left over.
    let resumed = emulator
        .get_property_value_history(
            CONNECTED,
            json!({
                "entityId": CONNECTED_ENTITY,
                "componentName": CONNECTED_COMPONENT,
                "selectedProperties": ["Temperature"],
                "startTime": T0,
                "maxResults": 3,
                "nextToken": issued,
            }),
        )
        .await;
    assert_eq!(resumed.status, 200, "the resumed page: got {resumed:?}");
    assert_eq!(
        reported_values(&resumed),
        vec![3.0, 4.0, 5.0],
        "expected the resumed page to report what the first left over, got {resumed:?}"
    );
}

/// RULE: a `dataReader` connector that served no answer is the modelled 424
/// `ConnectorFailureException` the operation declares for exactly that — not an
/// empty history, which would report the external store as holding nothing.
#[tokio::test]
async fn a_history_read_through_a_connector_that_failed_is_the_modelled_424() {
    let emulator = connected(&[reader_name()], FAILING_CONNECTOR).await;
    let read = emulator
        .get_property_value_history(
            CONNECTED,
            json!({
                "entityId": CONNECTED_ENTITY,
                "componentName": CONNECTED_COMPONENT,
                "selectedProperties": ["Temperature"],
                "startTime": T0,
            }),
        )
        .await;
    assert_eq!(
        (read.status, read.error_type.as_deref()),
        (424, Some("ConnectorFailureException")),
        "a reader connector that failed: expected the modelled 424, got {read:?}"
    );
}

/// RULE: the connector serves the properties stored EXTERNALLY and this service
/// the rest, so a read selecting both reports the connector's series and the
/// stored one — and a property this service stores is read out of the store even
/// where the component type declares a reader.
#[tokio::test]
async fn a_read_mixing_an_external_and_a_stored_property_reports_both() {
    let emulator = connected(
        &[reader_name(), writer_name()],
        &serving_reader(2, CONNECTOR_STEP_SECONDS),
    )
    .await;
    // The stored property is written through the data plane as any other is:
    // its definition says nothing about an external store, so the connector is
    // not asked to write it.
    let written = emulator
        .batch_put_property_values(
            CONNECTED,
            json!([{
                "entityPropertyReference": {
                    "entityId": CONNECTED_ENTITY,
                    "componentName": CONNECTED_COMPONENT,
                    "propertyName": "Local",
                },
                "propertyValues": [{"time": T1, "value": {"doubleValue": 99.0}}],
            }]),
        )
        .await;
    assert_eq!(
        written.status, 200,
        "the stored property's write: got {written:?}"
    );
    assert_eq!(
        refusals(&written),
        Vec::new(),
        "a property this service stores is not the connector's to refuse, got {written:?}"
    );

    let read = emulator
        .get_property_value_history(
            CONNECTED,
            json!({
                "entityId": CONNECTED_ENTITY,
                "componentName": CONNECTED_COMPONENT,
                "selectedProperties": ["Temperature", "Local"],
                "startTime": T0,
            }),
        )
        .await;
    assert_eq!(read.status, 200, "the mixed read: got {read:?}");
    assert_eq!(
        reported_values(&read),
        vec![0.0, 1.0, 99.0],
        "expected the connector's series and the stored value, got {read:?}"
    );
    assert_eq!(
        read.member("nextToken"),
        &Value::Null,
        "the whole of both halves fits one page, so the walk is over, got {read:?}"
    );
}
