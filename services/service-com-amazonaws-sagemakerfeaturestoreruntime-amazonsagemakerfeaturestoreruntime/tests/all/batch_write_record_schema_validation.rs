// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for a posted record held against the SCHEMA of the feature group
//! it is written to: the `FeatureDefinitions` the control plane created the group with, and
//! the two feature names its definition fixes.
//!
//! Four rules, each asserted over a TABLE spanning the class it generalises over rather
//! than over the one record that showed it:
//!
//! * a record that states no value for a feature the group requires — its
//!   `RecordIdentifierFeatureName` or its `EventTimeFeatureName` — is refused, and
//! * so is a record naming a feature the group's schema does not declare, and
//! * so is a value stated anywhere but in `ValueAsString` for a feature the group declares
//!   with no `CollectionType` ("The value in string format associated with a feature. Used
//!   when your CollectionType is None", `FeatureValue$ValueAsString`).
//!   Each of the three is ONE RECORD's defect: `BatchWriteRecord` answers 200 and reports it
//!   in `Errors` as that entry's failure, with the refused `Entry` echoed back unchanged,
//!   while the entries beside it are written; `PutRecord` answers the same statement as its
//!   modelled `ValidationError` (HTTP 400).
//! * a value the declared `FeatureType` of its feature cannot hold is a malformed value in
//!   the REQUEST: the whole call answers HTTP 400 `ValidationError` and NOT ONE entry of it
//!   is written, including the entries whose values were sound.
//!
//! Every case goes through the real front door — the router, the restJson1 protocol and the
//! modelled constraint validation — so what is asserted is the wire behaviour a client sees.

use std::sync::Arc;

use serde_json::{json, Value};
use service_common::feature_store_groups::{
    FeatureDefinitionRecord, FeatureGroupDirectory, FeatureGroupRecord,
};
use smithy_server_runtime::{http, MultiServiceRouter};

use service_com_amazonaws_sagemakerfeaturestoreruntime_amazonsagemakerfeaturestoreruntime::EmulatedService;

/// The feature group most rows write to, with its two key feature names as its definition
/// fixes them.
const GROUP: &str = "orders";
const IDENTIFIER_FEATURE: &str = "sku";
const EVENT_TIME_FEATURE: &str = "placed";

/// A SECOND feature group, whose definition fixes two OTHER feature names and whose
/// event-time feature is declared `Fractional`: no rule below can be served by reading one
/// group's definition twice, or by assuming an event time is a `String` feature.
const OTHER_GROUP: &str = "sightings";
const OTHER_IDENTIFIER_FEATURE: &str = "event_id";
const OTHER_EVENT_TIME_FEATURE: &str = "seen_at";

/// The event time every sound record below states, well in the future so no stored record
/// expires while the case reads it back.
const EVENT_TIME: &str = "2035-01-01T00:00:00Z";

/// The same instant in epoch seconds, the spelling a `Fractional` event-time feature takes
/// ("Fractional: EventTime feature values must be a Unix timestamp in seconds",
/// `EventTimeFeatureName`).
const EVENT_TIME_SECS: &str = "2051222400";

/// A booted emulator holding this service, with the two feature groups above created.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        let emulator = Self { engine, router };
        emulator.create_feature_group(
            GROUP,
            IDENTIFIER_FEATURE,
            EVENT_TIME_FEATURE,
            vec![
                scalar(IDENTIFIER_FEATURE, "String"),
                scalar(EVENT_TIME_FEATURE, "String"),
                // One feature of each `FeatureType` the model declares (Integral,
                // Fractional, String), scalar…
                scalar("units", "Integral"),
                scalar("ratio", "Fractional"),
                scalar("label", "String"),
                // …and one of each `CollectionType`, which holds its values in
                // `ValueAsStringList` instead.
                collection("tags", "String", "List"),
                collection("counts", "Integral", "Set"),
            ],
        );
        emulator.create_feature_group(
            OTHER_GROUP,
            OTHER_IDENTIFIER_FEATURE,
            OTHER_EVENT_TIME_FEATURE,
            vec![
                scalar(OTHER_IDENTIFIER_FEATURE, "String"),
                scalar(OTHER_EVENT_TIME_FEATURE, "Fractional"),
                scalar("weight", "Fractional"),
            ],
        );
        emulator
    }

    /// Create a feature group the way the SageMaker control plane's `CreateFeatureGroup`
    /// does: by registering its definition — the two feature names it fixes and the
    /// `FeatureDefinitions` it was created with — in the ONE shared feature-group directory
    /// this data plane resolves names against.
    fn create_feature_group(
        &self,
        name: &str,
        identifier_feature: &str,
        event_time_feature: &str,
        feature_definitions: Vec<FeatureDefinitionRecord>,
    ) {
        self.engine
            .state::<FeatureGroupDirectory>()
            .lock()
            .register(FeatureGroupRecord {
                name: name.to_owned(),
                arn: format!("arn:aws:sagemaker:us-east-1:123456789012:feature-group/{name}"),
                record_identifier_feature_name: identifier_feature.to_owned(),
                event_time_feature_name: event_time_feature.to_owned(),
                feature_definitions,
                online_store_enabled: true,
                offline_store: None,
                default_ttl_seconds: None,
                creation_failed: false,
            });
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20240101/us-east-1/sagemaker/aws4_request, \
                 SignedHeaders=host, Signature=0000",
            )
            .header("host", "featurestore-runtime.sagemaker.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            .body(
                body.map(|value| bytes::Bytes::from(value.to_string()))
                    .unwrap_or_default(),
            )
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice::<Value>(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    async fn batch_write_record(&self, body: Value) -> (u16, Value) {
        self.send("POST", "/BatchWriteRecord", Some(body)).await
    }

    async fn put_record(&self, group: &str, record: &Value) -> (u16, Value) {
        self.send(
            "PUT",
            &format!("/FeatureGroup/{group}"),
            Some(json!({ "Record": record })),
        )
        .await
    }

    /// `UpdateRecord` of the record `identifier` of `group`, with the `Features` given: the
    /// PARTIAL write of this data plane, which states values for a subset of the schema.
    async fn update_record(
        &self,
        group: &str,
        identifier: &str,
        features: &Value,
    ) -> (u16, Value) {
        self.send(
            "POST",
            &format!("/FeatureGroup/{group}/Record"),
            Some(json!({
                "RecordIdentifierValueAsString": identifier,
                "Features": features
            })),
        )
        .await
    }

    /// Whether the OnlineStore of `group` holds a record under `identifier`: `GetRecord`
    /// "returns no Record" for one it does not hold.
    async fn record_is_served(&self, group: &str, identifier: &str) -> bool {
        !self.served_record(group, identifier).await.is_empty()
    }

    /// The `(FeatureName, value)` pairs `GetRecord` serves for `identifier`, empty for a
    /// record the store does not hold.
    async fn served_record(&self, group: &str, identifier: &str) -> Vec<(String, Value)> {
        let (status, body) = self
            .send(
                "GET",
                &format!("/FeatureGroup/{group}?RecordIdentifierValueAsString={identifier}"),
                None,
            )
            .await;
        if status != 200 {
            return Vec::new();
        }
        body.get("Record")
            .and_then(Value::as_array)
            .map(|record| {
                record
                    .iter()
                    .map(|held| {
                        let name = held["FeatureName"].as_str().unwrap_or_default().to_owned();
                        let value = held
                            .get("ValueAsString")
                            .or_else(|| held.get("ValueAsStringList"))
                            .cloned()
                            .unwrap_or(Value::Null);
                        (name, value)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The value the served record holds for `name`, or `Value::Null` for one it does not
    /// hold a value for.
    async fn served_value(&self, group: &str, identifier: &str, name: &str) -> Value {
        self.served_record(group, identifier)
            .await
            .into_iter()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value)
            .unwrap_or(Value::Null)
    }
}

/// One `FeatureDefinition` of a group's schema holding ONE value of `feature_type`.
fn scalar(name: &str, feature_type: &str) -> FeatureDefinitionRecord {
    FeatureDefinitionRecord {
        feature_name: name.to_owned(),
        feature_type: feature_type.to_owned(),
        collection_type: None,
    }
}

/// One `FeatureDefinition` of a group's schema holding a COLLECTION of `feature_type`
/// values — `List`, `Set` or `Vector`.
fn collection(name: &str, feature_type: &str, collection_type: &str) -> FeatureDefinitionRecord {
    FeatureDefinitionRecord {
        feature_name: name.to_owned(),
        feature_type: feature_type.to_owned(),
        collection_type: Some(collection_type.to_owned()),
    }
}

/// One `FeatureValue` whose value is in `ValueAsString`.
fn feature(name: &str, value: &str) -> Value {
    json!({ "FeatureName": name, "ValueAsString": value })
}

/// One `FeatureValue` whose value is in `ValueAsStringList`.
fn list_feature(name: &str, values: &[&str]) -> Value {
    json!({ "FeatureName": name, "ValueAsStringList": values })
}

/// One `FeatureValue` carrying neither value member.
fn feature_without_value(name: &str) -> Value {
    json!({ "FeatureName": name })
}

/// A sound record of [`GROUP`]: both features its definition fixes, and one value of each
/// declared kind.
fn sound_record(identifier: &str) -> Value {
    json!([
        feature(IDENTIFIER_FEATURE, identifier),
        feature(EVENT_TIME_FEATURE, EVENT_TIME),
        feature("units", "3"),
        feature("ratio", "0.5"),
        feature("label", "gold"),
        list_feature("tags", &["new", "eu"]),
        list_feature("counts", &["1", "2"])
    ])
}

/// One `BatchWriteRecordEntry`.
fn entry(group: &str, record: &Value) -> Value {
    json!({ "FeatureGroupName": group, "Record": record })
}

/// The wire error code of an error response: restJson1 carries it as the body's `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// The message an error response carries.
fn error_message(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The `Errors` a `BatchWriteRecord` response reports, as
/// `(ErrorCode, ErrorMessage, the Entry it blames)`.
fn reported_errors(body: &Value) -> Vec<(String, String, Value)> {
    body.get("Errors")
        .and_then(Value::as_array)
        .map(|errors| {
            errors
                .iter()
                .map(|error| {
                    (
                        error["ErrorCode"].as_str().unwrap_or_default().to_owned(),
                        error["ErrorMessage"].as_str().unwrap_or_default().to_owned(),
                        error.get("Entry").cloned().unwrap_or(Value::Null),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The statement a record that does not state a value for a feature its group requires
/// earns, naming that feature.
fn required_missing(feature_name: &str) -> String {
    format!(
        "Validation Error: Provided Record doesn't contain a required FeatureValue. Provide \
         a FeatureValue with the name [{feature_name}]."
    )
}

/// The statement a record naming a feature its group's schema does not declare earns,
/// naming the group.
fn undefined_features(group: &str) -> String {
    format!(
        "Validation Error: Provided values for Feature(s) contain invalid entries which \
         don't exist in FeatureGroup [{group}]."
    )
}

/// The statement a value stated anywhere but in `ValueAsString` for a feature that holds
/// ONE value earns, naming that feature.
fn value_as_string_required(feature_name: &str) -> String {
    format!("Validation Error: ValueAsString required for feature [{feature_name}].")
}

/// The statement a value the declared `FeatureType` of its feature cannot hold earns.
fn unparseable(feature_name: &str, feature_type: &str, range: &str) -> String {
    format!(
        "Validation Error: Attempted to parse the feature value for the feature named \
         [{feature_name}] into a FeatureValue of type {feature_type}. The provided value \
         must be within the range of a {range}."
    )
}

/// One row of the per-record table: the case, the feature group the entry names, the
/// defective record, the identifier no store may end up holding, and the statement the
/// refusal must make.
type RecordCase<'a> = (&'a str, &'a str, Value, &'a str, String);

#[tokio::test]
async fn a_record_that_does_not_hold_against_its_groups_schema_is_refused_per_record() {
    // The class the rules span: WHICH rule the record breaks (a required feature not
    // stated, a feature the schema does not declare, a value in the wrong value member),
    // WHICH feature carries the defect — a key feature, an ordinary scalar of each declared
    // `FeatureType`, a collection feature — and WHICH feature group the record is written
    // to, since the two groups fix different feature names.
    let rows: Vec<RecordCase> = vec![
        (
            "the group's event-time feature not stated",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "D1"),
                feature("label", "gold")
            ]),
            "D1",
            required_missing(EVENT_TIME_FEATURE),
        ),
        (
            "the event-time feature of the OTHER group not stated",
            OTHER_GROUP,
            json!([
                feature(OTHER_IDENTIFIER_FEATURE, "D1"),
                feature("weight", "1.5")
            ]),
            "D1",
            required_missing(OTHER_EVENT_TIME_FEATURE),
        ),
        (
            "the group's record-identifier feature not stated",
            GROUP,
            json!([
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                feature("label", "gold")
            ]),
            "D1",
            required_missing(IDENTIFIER_FEATURE),
        ),
        (
            "a feature the schema does not declare, beside sound values",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "D1"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                feature("colour", "teal")
            ]),
            "D1",
            undefined_features(GROUP),
        ),
        (
            "two features the schema does not declare",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "D1"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                feature("colour", "teal"),
                feature("size", "XL")
            ]),
            "D1",
            undefined_features(GROUP),
        ),
        (
            // The refusal names the group the record was written to, so the same stray
            // feature is reported against the OTHER group when it is written there.
            "a feature the OTHER group's schema does not declare",
            OTHER_GROUP,
            json!([
                feature(OTHER_IDENTIFIER_FEATURE, "D1"),
                feature(OTHER_EVENT_TIME_FEATURE, EVENT_TIME_SECS),
                feature("units", "3")
            ]),
            "D1",
            undefined_features(OTHER_GROUP),
        ),
        (
            // A feature of the declared schema that holds one value: its value is in
            // `ValueAsString`, whatever else the request puts it in.
            "an Integral scalar feature given a list",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "D1"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                list_feature("units", &["3"])
            ]),
            "D1",
            value_as_string_required("units"),
        ),
        (
            "a String scalar feature given a list of three",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "D1"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                list_feature("label", &["gold", "beta", "eu"])
            ]),
            "D1",
            value_as_string_required("label"),
        ),
        (
            "a Fractional scalar feature given neither value member",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "D1"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                feature_without_value("ratio")
            ]),
            "D1",
            value_as_string_required("ratio"),
        ),
        (
            "the record-identifier feature given a list",
            GROUP,
            json!([
                list_feature(IDENTIFIER_FEATURE, &["D1"]),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                feature("label", "gold")
            ]),
            "D1",
            value_as_string_required(IDENTIFIER_FEATURE),
        ),
        (
            "the event-time feature given a list",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "D1"),
                list_feature(EVENT_TIME_FEATURE, &[EVENT_TIME]),
                feature("label", "gold")
            ]),
            "D1",
            value_as_string_required(EVENT_TIME_FEATURE),
        ),
    ];

    for (case, group, defective, unstored, expected_message) in rows {
        let emulator = Emulator::new();

        // ONE entry of a batch: the batch answers 200, reports that entry's own failure
        // with the Entry echoed back UNCHANGED, and writes the sound entries beside it.
        let defective_entry = entry(group, &defective);
        let (status, reply) = emulator
            .batch_write_record(json!({ "Entries": [
                entry(GROUP, &sound_record("S1")),
                defective_entry.clone(),
                entry(GROUP, &sound_record("S2"))
            ] }))
            .await;
        assert_eq!(
            (status, error_code(&reply).as_str()),
            (200, ""),
            "case {case:?}: expected HTTP 200 with the failure reported per entry, got \
             {status} with body {reply:?}"
        );
        let errors = reported_errors(&reply);
        assert_eq!(
            errors,
            vec![(
                "ValidationError".to_owned(),
                expected_message.clone(),
                defective_entry.clone()
            )],
            "case {case:?}: expected exactly one Errors row stating the rule and echoing \
             the refused Entry, got {errors:?}"
        );
        assert_eq!(
            reply["UnprocessedEntries"],
            json!([]),
            "case {case:?}: expected no unprocessed entry, got {reply:?}"
        );
        for sound in ["S1", "S2"] {
            assert!(
                emulator.record_is_served(GROUP, sound).await,
                "case {case:?}: expected the sound entry {sound} beside the refused one to \
                 be written"
            );
        }
        assert!(
            !emulator.record_is_served(group, unstored).await,
            "case {case:?}: expected the refused entry to store no record"
        );

        // The SAME record through the single-record writer: one record is the whole
        // request, so the statement is this operation's modelled ValidationError.
        let emulator = Emulator::new();
        let (status, body) = emulator.put_record(group, &defective).await;
        let code = error_code(&body);
        let text = error_message(&body);
        assert_eq!(
            (status, code.as_str(), text.as_str()),
            (400, "ValidationError", expected_message.as_str()),
            "case {case:?}: expected PutRecord to answer HTTP 400 ValidationError stating \
             the same rule, got {status} {code:?} with message {text:?}"
        );
        assert!(
            !emulator.record_is_served(group, unstored).await,
            "case {case:?}: expected the refused PutRecord to store no record"
        );
    }
}

#[tokio::test]
async fn a_record_the_schema_does_hold_is_written_whatever_form_its_declared_values_take() {
    // The control for the rules above, over the same class: every declared feature in the
    // member its `CollectionType` states is accepted and read back, in either group and in
    // both spellings an event time takes. Nothing here must be refused, so these rows are
    // what keeps the refusals above from being "refuse everything".
    //
    // (case, the group, the record, the identifier it is stored under)
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "every declared feature, scalars and collections",
            GROUP,
            sound_record("A1"),
            "A1",
        ),
        (
            // A record states values for a SUBSET of the schema: a feature it does not
            // name is simply not held for that record.
            "only the two features the definition fixes",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "A2"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME)
            ]),
            "A2",
        ),
        (
            "a collection feature holding one value, and another holding none",
            GROUP,
            json!([
                feature(IDENTIFIER_FEATURE, "A3"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
                list_feature("tags", &["solo"]),
                list_feature("counts", &[])
            ]),
            "A3",
        ),
        (
            // The event-time feature is declared `Fractional` in this group, and the
            // event time is read by the event-time rule: "Fractional: EventTime feature
            // values must be a Unix timestamp in seconds."
            "a Fractional event-time feature in epoch seconds",
            OTHER_GROUP,
            json!([
                feature(OTHER_IDENTIFIER_FEATURE, "A4"),
                feature(OTHER_EVENT_TIME_FEATURE, EVENT_TIME_SECS),
                feature("weight", "70.5")
            ]),
            "A4",
        ),
        (
            // …and the ISO-8601 spelling of the same instant is read by that same rule,
            // never parsed into the feature's declared type.
            "a Fractional event-time feature as an ISO-8601 string",
            OTHER_GROUP,
            json!([
                feature(OTHER_IDENTIFIER_FEATURE, "A5"),
                feature(OTHER_EVENT_TIME_FEATURE, EVENT_TIME),
                feature("weight", "70.5")
            ]),
            "A5",
        ),
    ];

    for (case, group, record, identifier) in rows {
        let emulator = Emulator::new();
        let (status, reply) = emulator
            .batch_write_record(json!({ "Entries": [entry(group, &record)] }))
            .await;
        let errors = reported_errors(&reply);
        assert_eq!(
            (status, errors.clone()),
            (200, Vec::new()),
            "case {case:?}: expected HTTP 200 reporting no failure, got {status} with body \
             {reply:?}"
        );
        assert!(
            emulator.record_is_served(group, identifier).await,
            "case {case:?}: expected the record to be written and served"
        );

        let (status, body) = emulator.put_record(group, &record).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutRecord to accept the same record, got {status} with \
             body {body:?}"
        );
    }
}

#[tokio::test]
async fn a_batch_whose_every_entry_is_refused_answers_errors_and_no_unprocessed_entry() {
    // Each entry of the batch breaks a DIFFERENT rule, so the response has to carry one row
    // per refused entry rather than the first failure it met — and each row has to carry its
    // OWN entry, which is how a client matches a failure back to the request it sent.
    let orphan = entry(
        "nosuchgroup",
        &json!([
            feature(IDENTIFIER_FEATURE, "E1"),
            feature(EVENT_TIME_FEATURE, EVENT_TIME)
        ]),
    );
    let stray = entry(
        GROUP,
        &json!([
            feature(IDENTIFIER_FEATURE, "E2"),
            feature(EVENT_TIME_FEATURE, EVENT_TIME),
            feature("colour", "teal")
        ]),
    );
    let untimed = entry(
        GROUP,
        &json!([
            feature(IDENTIFIER_FEATURE, "E3"),
            feature("label", "gold")
        ]),
    );
    let listed = entry(
        OTHER_GROUP,
        &json!([
            feature(OTHER_IDENTIFIER_FEATURE, "E4"),
            feature(OTHER_EVENT_TIME_FEATURE, EVENT_TIME_SECS),
            list_feature("weight", &["70.5"])
        ]),
    );

    let emulator = Emulator::new();
    let (status, reply) = emulator
        .batch_write_record(json!({ "Entries": [
            orphan.clone(),
            stray.clone(),
            untimed.clone(),
            listed.clone()
        ] }))
        .await;
    let case = "a batch whose every entry is refused";
    assert_eq!(
        (status, error_code(&reply).as_str()),
        (200, ""),
        "case {case:?}: expected HTTP 200 \u{2014} every failure concerns one entry \u{2014} got \
         {status} with body {reply:?}"
    );
    let errors = reported_errors(&reply);
    let entries: Vec<Value> = errors.iter().map(|(_, _, entry)| entry.clone()).collect();
    assert_eq!(
        entries,
        vec![orphan, stray, untimed.clone(), listed],
        "case {case:?}: expected one Errors row per entry, each echoing its own Entry, got \
         {errors:?}"
    );
    let codes: Vec<String> = errors.iter().map(|(code, _, _)| code.clone()).collect();
    assert_eq!(
        codes,
        vec!["ValidationError"; 4],
        "case {case:?}: expected every row to carry the ValidationError code, got {codes:?}"
    );
    let messages: Vec<String> = errors
        .iter()
        .map(|(_, message, _)| message.clone())
        .collect();
    assert_eq!(
        messages[1..],
        [
            undefined_features(GROUP),
            required_missing(EVENT_TIME_FEATURE),
            value_as_string_required("weight"),
        ],
        "case {case:?}: expected each row to state its own entry's rule, got {messages:?}"
    );
    // The entry naming a feature group that was never created is reported as that entry's
    // failure too, naming the group it could not find.
    assert!(
        messages[0].contains("nosuchgroup"),
        "case {case:?}: expected the first row to state the feature group it could not \
         find, got {:?}",
        messages[0]
    );
    assert_eq!(
        reply["UnprocessedEntries"],
        json!([]),
        "case {case:?}: expected no entry to be reported as unprocessed \u{2014} a refused entry \
         is an error, not one that can be retried \u{2014} got {reply:?}"
    );
    for (group, identifier) in [
        (GROUP, "E1"),
        (GROUP, "E2"),
        (GROUP, "E3"),
        (OTHER_GROUP, "E4"),
    ] {
        assert!(
            !emulator.record_is_served(group, identifier).await,
            "case {case:?}: expected {group}/{identifier} to be stored nowhere"
        );
    }

    // The corrected entry — the same record with the defect removed — is accepted and
    // readable, so what was refused was the record and not the request's shape.
    let corrected = json!([
        feature(IDENTIFIER_FEATURE, "E3"),
        feature(EVENT_TIME_FEATURE, EVENT_TIME),
        feature("label", "gold")
    ]);
    let (status, reply) = emulator
        .batch_write_record(json!({ "Entries": [entry(GROUP, &corrected)] }))
        .await;
    let errors = reported_errors(&reply);
    assert_eq!(
        (status, errors.clone()),
        (200, Vec::new()),
        "case {case:?}: expected the corrected entry to be accepted, got {status} with body \
         {reply:?}"
    );
    assert!(
        emulator.record_is_served(GROUP, "E3").await,
        "case {case:?}: expected the corrected entry to be written"
    );
}

/// One row of the unparseable-value table: the case, the feature the value is stated for,
/// the value itself, and the `(FeatureType, range)` the refusal must state.
type ParseCase<'a> = (&'a str, &'a str, Value, &'a str, &'a str);

/// The range of each numeric `FeatureType`, as its refusal states it.
const INTEGRAL_RANGE: &str = "64 bit signed integer";
const FRACTIONAL_RANGE: &str = "64 bit floating point number";

#[tokio::test]
async fn a_value_no_declared_feature_type_can_hold_refuses_the_whole_request() {
    // The class the rule spans: which declared `FeatureType` the value was stated for
    // (Integral, Fractional), HOW the value fails to be one (not a number at all, a
    // fraction where a whole number is declared, past the type's own range, not finite),
    // and WHERE the value sits (in `ValueAsString`, in one element of a collection
    // feature's `ValueAsStringList`).
    //
    // The bounds are the type's published ones: an Integral is a 64-bit signed integer, so
    // each end of that range holds and one past either end does not.
    let rows: Vec<ParseCase> = vec![
        (
            "a word where an Integral is declared",
            "units",
            json!(feature("units", "five")),
            "Integral",
            INTEGRAL_RANGE,
        ),
        (
            "an empty value where an Integral is declared",
            "units",
            json!(feature("units", "")),
            "Integral",
            INTEGRAL_RANGE,
        ),
        (
            "a fraction where an Integral is declared",
            "units",
            json!(feature("units", "1.5")),
            "Integral",
            INTEGRAL_RANGE,
        ),
        (
            "one past the largest 64-bit signed integer",
            "units",
            json!(feature("units", "9223372036854775808")),
            "Integral",
            INTEGRAL_RANGE,
        ),
        (
            "one past the smallest 64-bit signed integer",
            "units",
            json!(feature("units", "-9223372036854775809")),
            "Integral",
            INTEGRAL_RANGE,
        ),
        (
            "a word where a Fractional is declared",
            "ratio",
            json!(feature("ratio", "forty")),
            "Fractional",
            FRACTIONAL_RANGE,
        ),
        (
            "an infinity where a Fractional is declared",
            "ratio",
            json!(feature("ratio", "inf")),
            "Fractional",
            FRACTIONAL_RANGE,
        ),
        (
            // A collection feature's values are of its own `FeatureType` too — "each
            // element within the collection must have the same feature type" — so one
            // element that is not holds the same.
            "one element of an Integral collection",
            "counts",
            list_feature("counts", &["1", "two", "3"]),
            "Integral",
            INTEGRAL_RANGE,
        ),
    ];

    // Where the malformed value sits in the batch, so no position is the one that gets
    // noticed: the whole request is refused and no entry of it is written, including the
    // entries whose values were sound.
    let positions: [(&str, usize); 3] = [("first", 0), ("in the middle", 1), ("last", 2)];

    for (case, feature_name, value, feature_type, range) in rows {
        let expected_message = unparseable(feature_name, feature_type, range);
        for (position, at) in positions {
            let case = format!("{case}, {position} of three entries");
            let emulator = Emulator::new();

            let mut record = vec![
                feature(IDENTIFIER_FEATURE, "P2"),
                feature(EVENT_TIME_FEATURE, EVENT_TIME),
            ];
            record.push(value.clone());
            let mut entries = vec![
                entry(GROUP, &sound_record("P1")),
                entry(GROUP, &sound_record("P3")),
            ];
            entries.insert(at, entry(GROUP, &Value::Array(record.clone())));

            let (status, body) = emulator
                .batch_write_record(json!({ "Entries": entries }))
                .await;
            let code = error_code(&body);
            let text = error_message(&body);
            assert_eq!(
                (status, code.as_str(), text.as_str()),
                (400, "ValidationError", expected_message.as_str()),
                "case {case:?}: expected the whole batch to be refused with HTTP 400 \
                 ValidationError stating the rule, got {status} {code:?} with message \
                 {text:?} and body {body:?}"
            );
            for identifier in ["P1", "P2", "P3"] {
                assert!(
                    !emulator.record_is_served(GROUP, identifier).await,
                    "case {case:?}: expected {identifier} to be stored nowhere \u{2014} a refused \
                     request writes no entry of itself"
                );
            }

            // The single-record writer refuses the same value the same way.
            let (status, body) = emulator.put_record(GROUP, &Value::Array(record)).await;
            let code = error_code(&body);
            let text = error_message(&body);
            assert_eq!(
                (status, code.as_str(), text.as_str()),
                (400, "ValidationError", expected_message.as_str()),
                "case {case:?}: expected PutRecord to refuse the same value, got {status} \
                 {code:?} with message {text:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_value_its_declared_feature_type_holds_is_accepted_at_either_end_of_the_range() {
    // The control for the rule above, on each published bound of each numeric type: the
    // value is stated, parsed and stored, so the refusals above are keyed to the value and
    // not to the feature.
    //
    // (case, the feature, the value stated for it)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("a whole number", "units", json!(feature("units", "3"))),
        (
            "a negative whole number",
            "units",
            json!(feature("units", "-7")),
        ),
        ("zero", "units", json!(feature("units", "0"))),
        (
            "the largest 64-bit signed integer",
            "units",
            json!(feature("units", "9223372036854775807")),
        ),
        (
            "the smallest 64-bit signed integer",
            "units",
            json!(feature("units", "-9223372036854775808")),
        ),
        (
            "a whole number where a Fractional is declared",
            "ratio",
            json!(feature("ratio", "40")),
        ),
        (
            "a negative fraction",
            "ratio",
            json!(feature("ratio", "-0.125")),
        ),
        (
            "a fraction in exponent notation",
            "ratio",
            json!(feature("ratio", "1.5e-3")),
        ),
        (
            "every element of an Integral collection",
            "counts",
            list_feature("counts", &["1", "-2", "0"]),
        ),
    ];

    for (case, feature_name, value) in rows {
        let emulator = Emulator::new();
        let record = json!([
            feature(IDENTIFIER_FEATURE, "C1"),
            feature(EVENT_TIME_FEATURE, EVENT_TIME),
            value.clone()
        ]);
        let (status, reply) = emulator
            .batch_write_record(json!({ "Entries": [
                entry(GROUP, &sound_record("C0")),
                entry(GROUP, &record)
            ] }))
            .await;
        let errors = reported_errors(&reply);
        assert_eq!(
            (status, errors.clone()),
            (200, Vec::new()),
            "case {case:?} ({feature_name}): expected HTTP 200 reporting no failure, got \
             {status} with body {reply:?}"
        );
        for identifier in ["C0", "C1"] {
            assert!(
                emulator.record_is_served(GROUP, identifier).await,
                "case {case:?} ({feature_name}): expected {identifier} to be written"
            );
        }
    }
}

/// One row of the partial-update table: the case, the `Features` the update posts, and the
/// statement the refusal must make — `None` for an update the schema holds and that must
/// therefore be applied.
type UpdateCase<'a> = (&'a str, Value, Option<String>);

#[tokio::test]
async fn a_partial_update_is_read_by_the_same_value_rules_as_a_whole_record_write() {
    // The member a value belongs in and the type it is parsed into are properties of the
    // FEATURE the value is stated for, not of the call that states it, so a partial update
    // is refused exactly as a whole-record write of the same value is. WHICH features a
    // record carries is not a rule here: "Features that you do not include in the request
    // remain unchanged", so an update naming a subset of the schema is applied.
    let rows: Vec<UpdateCase> = vec![
        (
            "a word where an Integral is declared",
            json!([feature("units", "five")]),
            Some(unparseable("units", "Integral", INTEGRAL_RANGE)),
        ),
        (
            "a word where a Fractional is declared",
            json!([feature("ratio", "forty")]),
            Some(unparseable("ratio", "Fractional", FRACTIONAL_RANGE)),
        ),
        (
            "one element of an Integral collection",
            json!([list_feature("counts", &["1", "two"])]),
            Some(unparseable("counts", "Integral", INTEGRAL_RANGE)),
        ),
        (
            "a String scalar feature given a list",
            json!([list_feature("label", &["gold", "beta"])]),
            Some(value_as_string_required("label")),
        ),
        (
            "a Fractional scalar feature given neither value member",
            json!([feature_without_value("ratio")]),
            Some(value_as_string_required("ratio")),
        ),
        (
            "the event-time feature given a list",
            json!([list_feature(EVENT_TIME_FEATURE, &[EVENT_TIME])]),
            Some(value_as_string_required(EVENT_TIME_FEATURE)),
        ),
        (
            "a value each declared type holds, for one feature of each",
            json!([
                feature("units", "9223372036854775807"),
                feature("ratio", "-0.125"),
                feature("label", "silver")
            ]),
            None,
        ),
        (
            "a collection feature given a list",
            json!([list_feature("tags", &["beta"])]),
            None,
        ),
    ];

    for (case, features, expected_message) in rows {
        let emulator = Emulator::new();
        let (status, body) = emulator.put_record(GROUP, &sound_record("U1")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the seeding PutRecord to be stored, got {status} with \
             body {body:?}"
        );
        let before = emulator.served_record(GROUP, "U1").await;

        let (status, body) = emulator.update_record(GROUP, "U1", &features).await;
        match expected_message {
            Some(expected_message) => {
                let code = error_code(&body);
                let text = error_message(&body);
                assert_eq!(
                    (status, code.as_str(), text.as_str()),
                    (400, "ValidationError", expected_message.as_str()),
                    "case {case:?}: expected HTTP 400 ValidationError stating the rule, got \
                     {status} {code:?} with message {text:?}"
                );
                let after = emulator.served_record(GROUP, "U1").await;
                assert_eq!(
                    after, before,
                    "case {case:?}: expected the refused update to leave the record as it \
                     was ({before:?}), got {after:?}"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the update to be applied, got {status} with \
                     body {body:?}"
                );
                // Every feature the update named holds the value it named, and the ones it
                // did not name are untouched.
                for posted in features.as_array().expect("the posted features") {
                    let name = posted["FeatureName"].as_str().expect("a feature name");
                    let expected = posted
                        .get("ValueAsString")
                        .or_else(|| posted.get("ValueAsStringList"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let actual = emulator.served_value(GROUP, "U1", name).await;
                    assert_eq!(
                        actual, expected,
                        "case {case:?}: expected {name} to hold {expected:?}, got {actual:?}"
                    );
                }
                let identifier = emulator
                    .served_value(GROUP, "U1", IDENTIFIER_FEATURE)
                    .await;
                assert_eq!(
                    identifier,
                    json!("U1"),
                    "case {case:?}: expected the record it was merged into to stand, got \
                     {identifier:?}"
                );
            }
        }
    }
}
