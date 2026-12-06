// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the two things a READ of this data plane holds an
//! `Identifiers` entry to before it serves a record.
//!
//! * The LIST's own shape: every record identifier wanted from one feature group belongs to
//!   that group's own entry ("the name or Amazon Resource Name (ARN) of the FeatureGroup,
//!   the list of names of Features to be retrieved, and the corresponding RecordIdentifier
//!   values as strings", `BatchGetRecord$Identifiers`), so an `Identifiers` list naming one
//!   feature group in more than one element is refused WHOLE — HTTP 400 `ValidationError`,
//!   nothing read — while the legal neighbour, the same record identifiers under ONE entry,
//!   is served.
//! * The PROJECTION: a feature group serves only the features its `FeatureDefinitions`
//!   declare, so a `FeatureNames` entry outside them names no column of that group and is
//!   refused rather than dropped. The batch read reports it per record identifier of the
//!   entry that asked for it — one `Errors` row each, `ErrorCode` `ValidationError`, and
//!   none of that entry's records in `Records`, while the entries beside it are served —
//!   and the single-record read answers the same statement as its modelled
//!   `ValidationError` (HTTP 400).
//!
//! A feature the group DECLARES but the stored record carries no value for stays what it
//! always was: absent from the record, not an error. So does every name asked of a feature
//! group recorded with no schema at all, which declares nothing to hold a name against.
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

/// The feature group most rows read from, with the two feature names its definition fixes.
const GROUP: &str = "orders";
const IDENTIFIER_FEATURE: &str = "sku";
const EVENT_TIME_FEATURE: &str = "placed";

/// A SECOND feature group, whose definition fixes two OTHER feature names: no row below can
/// be served by reading one group's schema twice.
const OTHER_GROUP: &str = "sightings";
const OTHER_IDENTIFIER_FEATURE: &str = "event_id";
const OTHER_EVENT_TIME_FEATURE: &str = "seen_at";

/// A THIRD feature group, recorded with NO `FeatureDefinitions` at all: there is nothing to
/// hold a projection against, so every name asked of it is served.
const SCHEMALESS_GROUP: &str = "legacy";

/// A name no feature group was created under.
const MISSING_GROUP: &str = "ghosts";

/// A feature name none of the groups above declares.
const UNDEFINED_FEATURE: &str = "hue";

/// A second one, so a row can assert how several undefined names are listed.
const OTHER_UNDEFINED_FEATURE: &str = "tint";

/// The event time every stored record below carries, well in the future so no record
/// expires while a case reads it back.
const EVENT_TIME: &str = "2035-01-01T00:00:00Z";

/// The record identifiers this suite stores in [`GROUP`].
const NORTH: &str = "north";
const SOUTH: &str = "south";
const EAST: &str = "east";

/// The record identifier stored in [`OTHER_GROUP`], and the one stored in
/// [`SCHEMALESS_GROUP`].
const SIGHTING: &str = "s-1";
const LEGACY_RECORD: &str = "l-1";

/// The refusal the whole call answers for an `Identifiers` list naming one feature group
/// twice. Fixed text: it names nothing the request supplied.
const DUPLICATE_REFUSAL: &str = "Validation Error: identifier list contains at least two \
                                 identifiers having same feature group name. Remove \
                                 duplicates and try again.";

/// A booted emulator holding this service, with the three feature groups above created and
/// their records ingested.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    async fn new() -> Self {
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
                scalar("label", "String"),
                scalar("units", "Integral"),
            ],
        );
        emulator.create_feature_group(
            OTHER_GROUP,
            OTHER_IDENTIFIER_FEATURE,
            OTHER_EVENT_TIME_FEATURE,
            vec![
                scalar(OTHER_IDENTIFIER_FEATURE, "String"),
                scalar(OTHER_EVENT_TIME_FEATURE, "String"),
                scalar("weight", "Fractional"),
            ],
        );
        // No `FeatureDefinitions` are recorded for this group: a reader knows nothing about
        // its features and holds a projection against nothing.
        emulator.create_feature_group(
            SCHEMALESS_GROUP,
            IDENTIFIER_FEATURE,
            EVENT_TIME_FEATURE,
            Vec::new(),
        );

        for (identifier, label) in [(NORTH, "amber"), (SOUTH, "cobalt")] {
            let (status, body) = emulator
                .put_record(
                    GROUP,
                    json!([
                        feature(IDENTIFIER_FEATURE, identifier),
                        feature(EVENT_TIME_FEATURE, EVENT_TIME),
                        feature("label", label),
                        feature("units", "7")
                    ]),
                )
                .await;
            assert_eq!(
                status, 200,
                "storing {identifier:?}: expected PutRecord 200, got {status} ({body:?})"
            );
        }
        // One record of the same group that states NO value for a feature the group
        // declares, so a projection naming that feature narrows rather than fails.
        let (status, body) = emulator
            .put_record(
                GROUP,
                json!([
                    feature(IDENTIFIER_FEATURE, EAST),
                    feature(EVENT_TIME_FEATURE, EVENT_TIME),
                    feature("label", "jade")
                ]),
            )
            .await;
        assert_eq!(
            status, 200,
            "storing {EAST:?}: expected PutRecord 200, got {status} ({body:?})"
        );

        let (status, body) = emulator
            .put_record(
                OTHER_GROUP,
                json!([
                    feature(OTHER_IDENTIFIER_FEATURE, SIGHTING),
                    feature(OTHER_EVENT_TIME_FEATURE, EVENT_TIME),
                    feature("weight", "1.5")
                ]),
            )
            .await;
        assert_eq!(
            status, 200,
            "storing {SIGHTING:?}: expected PutRecord 200, got {status} ({body:?})"
        );

        let (status, body) = emulator
            .put_record(
                SCHEMALESS_GROUP,
                json!([
                    feature(IDENTIFIER_FEATURE, LEGACY_RECORD),
                    feature(EVENT_TIME_FEATURE, EVENT_TIME),
                    feature(UNDEFINED_FEATURE, "teal")
                ]),
            )
            .await;
        assert_eq!(
            status, 200,
            "storing {LEGACY_RECORD:?}: expected PutRecord 200, got {status} ({body:?})"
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
                arn: group_arn(name),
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

    async fn put_record(&self, group: &str, record: Value) -> (u16, Value) {
        self.send(
            "PUT",
            &format!("/FeatureGroup/{group}"),
            Some(json!({ "Record": record })),
        )
        .await
    }

    async fn batch_get_record(&self, identifiers: Value) -> (u16, Value) {
        self.send(
            "POST",
            "/BatchGetRecord",
            Some(json!({ "Identifiers": identifiers })),
        )
        .await
    }

    async fn get_record(&self, group: &str, query: &str) -> (u16, Value) {
        self.send("GET", &format!("/FeatureGroup/{group}?{query}"), None)
            .await
    }
}

/// The ARN the control plane mints for `name`, in the form the modelled
/// `FeatureGroupNameOrArn` admits beside the bare name.
fn group_arn(name: &str) -> String {
    format!(
        "arn:aws:sagemaker:us-east-1:{}:feature-group/{name}",
        engine::emulator_account_id()
    )
}

/// One `FeatureDefinition` of a group's schema holding ONE value of `feature_type`.
fn scalar(name: &str, feature_type: &str) -> FeatureDefinitionRecord {
    FeatureDefinitionRecord {
        feature_name: name.to_owned(),
        feature_type: feature_type.to_owned(),
        collection_type: None,
    }
}

/// One `FeatureValue` whose value is in `ValueAsString`.
fn feature(name: &str, value: &str) -> Value {
    json!({ "FeatureName": name, "ValueAsString": value })
}

/// One `Identifiers` entry: the feature group, its record identifiers, and the projection
/// when the row states one.
fn entry(group: &str, identifiers: &[&str], feature_names: Option<&[&str]>) -> Value {
    let mut built = json!({
        "FeatureGroupName": group,
        "RecordIdentifiersValueAsString": identifiers
    });
    if let Some(names) = feature_names {
        built["FeatureNames"] = json!(names);
    }
    built
}

/// The refusal a projection naming `names` of `group` is stated with: the undefined names in
/// the order the request stated them, then the feature group as the request named it.
fn undefined_refusal(group: &str, names: &[&str]) -> String {
    format!(
        "Validation Error: Provided FeatureName(s) [{}] doesn't exist in FeatureGroup [{group}].",
        names.join(", ")
    )
}

/// The `(FeatureGroupName, RecordIdentifierValueAsString)` pairs a response serves in
/// `Records`, sorted so a row states a SET.
fn served(body: &Value) -> Vec<(String, String)> {
    let mut served: Vec<(String, String)> = body
        .get("Records")
        .and_then(Value::as_array)
        .map(|records| {
            records
                .iter()
                .map(|detail| {
                    (
                        text(detail, "FeatureGroupName"),
                        text(detail, "RecordIdentifierValueAsString"),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    served.sort();
    served
}

/// The features one served record carries, as `(FeatureName, value)` pairs in the order the
/// response lists them.
fn served_features(body: &Value, group: &str, identifier: &str) -> Vec<(String, Value)> {
    body.get("Records")
        .and_then(Value::as_array)
        .and_then(|records| {
            records.iter().find(|detail| {
                text(detail, "FeatureGroupName") == group
                    && text(detail, "RecordIdentifierValueAsString") == identifier
            })
        })
        .and_then(|detail| detail.get("Record"))
        .and_then(Value::as_array)
        .map(|record| {
            record
                .iter()
                .map(|held| {
                    (
                        text(held, "FeatureName"),
                        held.get("ValueAsString")
                            .or_else(|| held.get("ValueAsStringList"))
                            .cloned()
                            .unwrap_or(Value::Null),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The `Errors` rows a response reports, as
/// `(FeatureGroupName, RecordIdentifierValueAsString, ErrorCode, ErrorMessage)` tuples,
/// sorted so a row states a SET.
fn reported(body: &Value) -> Vec<(String, String, String, String)> {
    let mut rows: Vec<(String, String, String, String)> = body
        .get("Errors")
        .and_then(Value::as_array)
        .map(|errors| {
            errors
                .iter()
                .map(|row| {
                    (
                        text(row, "FeatureGroupName"),
                        text(row, "RecordIdentifierValueAsString"),
                        text(row, "ErrorCode"),
                        text(row, "ErrorMessage"),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort();
    rows
}

/// `member` of `value` as a string, empty when the response carries none.
fn text(value: &Value, member: &str) -> String {
    value
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The `UnprocessedIdentifiers` a response reports, which stays empty: every identifier of
/// the batch is decided before the response is built.
fn unprocessed(body: &Value) -> usize {
    body.get("UnprocessedIdentifiers")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default()
}

/// The error body's `message`, as the restJson1 envelope carries it.
fn message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// One row of a SERVED batch table: the case, the request's `Identifiers`, and the
/// `(FeatureGroupName, RecordIdentifierValueAsString)` pairs the answer must carry.
type ServedCase<'a> = (&'a str, Value, Vec<(&'a str, &'a str)>);

/// One row of a REFUSED-entry table: the case, the request's `Identifiers`, the
/// `(FeatureGroupName, RecordIdentifierValueAsString, ErrorMessage)` rows `Errors` must
/// hold, and the records served beside them.
type ReportedCase<'a> = (
    &'a str,
    Value,
    Vec<(&'a str, &'a str, &'a str)>,
    Vec<(&'a str, &'a str)>,
);

/// One row of a PROJECTION table: the case, the request's `Identifiers`, the feature group
/// and record identifier whose served record is read, and the `(FeatureName, value)` pairs
/// that record must hold.
type ProjectionCase<'a> = (&'a str, Value, &'a str, &'a str, Vec<(&'a str, &'a str)>);

/// One row of a single-record projection table: the case, the feature group, the record
/// identifier, the `FeatureNames` the request states and the feature names the answer must
/// carry.
type SingleReadCase<'a> = (&'a str, &'a str, &'a str, Vec<&'a str>, Vec<&'a str>);

/// One row of a single-record REFUSAL table: the case, the feature group, the record
/// identifier and the `FeatureNames` the request states.
type SingleReadRefusal<'a> = (&'a str, &'a str, &'a str, Vec<&'a str>);

#[tokio::test]
async fn batch_get_record_refuses_an_identifier_list_naming_one_feature_group_twice() {
    let emulator = Emulator::new().await;

    // Rows differ along what the rule generalises over: how many entries name the one
    // group, where in the list they sit, whether their record identifiers differ, and which
    // group is duplicated.
    let cases: Vec<(&str, Value)> = vec![
        (
            "two entries, one group, one identifier each",
            json!([
                entry(GROUP, &[NORTH], None),
                entry(GROUP, &[SOUTH], None)
            ]),
        ),
        (
            "three entries naming the one group",
            json!([
                entry(GROUP, &[NORTH], None),
                entry(GROUP, &[SOUTH], None),
                entry(GROUP, &[EAST], None)
            ]),
        ),
        (
            "the duplicate separated by an entry naming another group",
            json!([
                entry(GROUP, &[NORTH], None),
                entry(OTHER_GROUP, &[SIGHTING], None),
                entry(GROUP, &[SOUTH], None)
            ]),
        ),
        (
            "two entries naming one group and the same record identifier",
            json!([
                entry(GROUP, &[NORTH], None),
                entry(GROUP, &[NORTH], None)
            ]),
        ),
        (
            "two entries naming one group, each with its own projection",
            json!([
                entry(GROUP, &[NORTH], Some(&["label"])),
                entry(GROUP, &[SOUTH], Some(&["units"]))
            ]),
        ),
        (
            "two entries naming a group recorded with no schema",
            json!([
                entry(SCHEMALESS_GROUP, &[LEGACY_RECORD], None),
                entry(SCHEMALESS_GROUP, &[LEGACY_RECORD], None)
            ]),
        ),
        (
            "two entries naming a group that does not exist",
            json!([
                entry(MISSING_GROUP, &["a"], None),
                entry(MISSING_GROUP, &["b"], None)
            ]),
        ),
    ];

    for (case, identifiers) in cases {
        let (status, body) = emulator.batch_get_record(identifiers).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected BatchGetRecord 400, got {status} ({body:?})"
        );
        let stated = message(&body);
        assert_eq!(
            stated, DUPLICATE_REFUSAL,
            "case {case:?}: expected message {DUPLICATE_REFUSAL:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn batch_get_record_serves_the_identifiers_one_entry_per_feature_group_names() {
    let emulator = Emulator::new().await;

    let arn = group_arn(GROUP);
    // The legal neighbours of the rule above: a list in which no feature group is named
    // twice is served, including the one that carries the SAME record identifiers as a
    // refused row under one entry.
    let cases: Vec<ServedCase<'_>> = vec![
        (
            "both record identifiers under one entry",
            json!([entry(GROUP, &[NORTH, SOUTH], None)]),
            vec![(GROUP, NORTH), (GROUP, SOUTH)],
        ),
        (
            "three record identifiers under one entry",
            json!([entry(GROUP, &[NORTH, SOUTH, EAST], None)]),
            vec![(GROUP, EAST), (GROUP, NORTH), (GROUP, SOUTH)],
        ),
        (
            "one entry per feature group",
            json!([
                entry(GROUP, &[NORTH], None),
                entry(OTHER_GROUP, &[SIGHTING], None),
                entry(SCHEMALESS_GROUP, &[LEGACY_RECORD], None)
            ]),
            vec![
                (SCHEMALESS_GROUP, LEGACY_RECORD),
                (GROUP, NORTH),
                (OTHER_GROUP, SIGHTING),
            ],
        ),
        (
            "two groups, one named by its ARN",
            json!([
                entry(&arn, &[NORTH], None),
                entry(OTHER_GROUP, &[SIGHTING], None)
            ]),
            // The response names each feature group the way the CALLER named it.
            vec![(arn.as_str(), NORTH), (OTHER_GROUP, SIGHTING)],
        ),
        (
            // The refusal above is about the `FeatureGroupName` a request STATES, so two
            // entries stating two different names are two entries whatever the names
            // resolve to: each is answered against the group it named.
            "one feature group in both the spellings the model admits",
            json!([
                entry(&arn, &[NORTH], None),
                entry(GROUP, &[SOUTH], None)
            ]),
            vec![(arn.as_str(), NORTH), (GROUP, SOUTH)],
        ),
        (
            "one entry",
            json!([entry(OTHER_GROUP, &[SIGHTING], None)]),
            vec![(OTHER_GROUP, SIGHTING)],
        ),
    ];

    for (case, identifiers, expected) in cases {
        let (status, body) = emulator.batch_get_record(identifiers).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected BatchGetRecord 200, got {status} ({body:?})"
        );
        let actual = served(&body);
        let want: Vec<(String, String)> = expected
            .iter()
            .map(|(group, identifier)| ((*group).to_owned(), (*identifier).to_owned()))
            .collect();
        assert_eq!(
            actual, want,
            "case {case:?}: expected Records {want:?}, got {actual:?}"
        );
        let rows = reported(&body);
        assert!(
            rows.is_empty(),
            "case {case:?}: expected no Errors, got {rows:?}"
        );
    }
}

#[tokio::test]
async fn batch_get_record_reports_undefined_feature_names_per_record_identifier() {
    let emulator = Emulator::new().await;

    let arn = group_arn(GROUP);
    let one_undefined = undefined_refusal(GROUP, &[UNDEFINED_FEATURE]);
    let two_undefined = undefined_refusal(GROUP, &[UNDEFINED_FEATURE, OTHER_UNDEFINED_FEATURE]);
    let other_group_undefined = undefined_refusal(OTHER_GROUP, &[UNDEFINED_FEATURE]);
    let by_arn = undefined_refusal(&arn, &[UNDEFINED_FEATURE]);
    let missing_group = format!(
        "Resource Not Found: Amazon SageMaker can't find a FeatureGroup with name [{}].",
        group_arn(MISSING_GROUP)
    );

    // Rows differ along: how many names of an entry are undefined, how many record
    // identifiers the refused entry carries, which group is asked, how the group is spelled,
    // and whether anything else in the batch is served.
    let cases: Vec<ReportedCase<'_>> = vec![
        (
            "one undefined name beside a defined one, one record identifier",
            json!([
                entry(GROUP, &[NORTH], Some(&["label", UNDEFINED_FEATURE])),
                entry(OTHER_GROUP, &[SIGHTING], Some(&["weight"]))
            ]),
            vec![(GROUP, NORTH, one_undefined.as_str())],
            vec![(OTHER_GROUP, SIGHTING)],
        ),
        (
            "one undefined name, three record identifiers: one row each",
            json!([
                entry(
                    GROUP,
                    &[NORTH, SOUTH, EAST],
                    Some(&["label", UNDEFINED_FEATURE])
                ),
                entry(OTHER_GROUP, &[SIGHTING], None)
            ]),
            vec![
                (GROUP, EAST, one_undefined.as_str()),
                (GROUP, NORTH, one_undefined.as_str()),
                (GROUP, SOUTH, one_undefined.as_str()),
            ],
            vec![(OTHER_GROUP, SIGHTING)],
        ),
        (
            "two undefined names, listed in the order the request stated them",
            json!([entry(
                GROUP,
                &[NORTH],
                Some(&[UNDEFINED_FEATURE, "label", OTHER_UNDEFINED_FEATURE])
            )]),
            vec![(GROUP, NORTH, two_undefined.as_str())],
            vec![],
        ),
        (
            "an undefined name alone",
            json!([entry(GROUP, &[SOUTH], Some(&[UNDEFINED_FEATURE]))]),
            vec![(GROUP, SOUTH, one_undefined.as_str())],
            vec![],
        ),
        (
            "a name undefined in the OTHER group's schema",
            json!([
                entry(OTHER_GROUP, &[SIGHTING], Some(&[UNDEFINED_FEATURE])),
                entry(GROUP, &[NORTH], Some(&["label"]))
            ]),
            vec![(OTHER_GROUP, SIGHTING, other_group_undefined.as_str())],
            vec![(GROUP, NORTH)],
        ),
        (
            "the refused entry named its group by ARN",
            json!([entry(&arn, &[NORTH], Some(&[UNDEFINED_FEATURE]))]),
            vec![(arn.as_str(), NORTH, by_arn.as_str())],
            vec![],
        ),
        (
            "an identifier the group does not hold is refused too",
            json!([entry(GROUP, &["nosuchrecord"], Some(&[UNDEFINED_FEATURE]))]),
            vec![(GROUP, "nosuchrecord", one_undefined.as_str())],
            vec![],
        ),
        (
            "every entry refused: a missing group and an undefined name",
            json!([
                entry(MISSING_GROUP, &["a"], None),
                entry(GROUP, &[NORTH], Some(&[UNDEFINED_FEATURE]))
            ]),
            // Sorted by feature group, which puts the missing group's row first.
            vec![
                (MISSING_GROUP, "a", missing_group.as_str()),
                (GROUP, NORTH, one_undefined.as_str()),
            ],
            vec![],
        ),
    ];

    for (case, identifiers, expected_errors, expected_records) in cases {
        let (status, body) = emulator.batch_get_record(identifiers).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected BatchGetRecord 200, got {status} ({body:?})"
        );
        let rows = reported(&body);
        let want: Vec<(String, String, String, String)> = expected_errors
            .iter()
            .map(|(group, identifier, stated)| {
                (
                    (*group).to_owned(),
                    (*identifier).to_owned(),
                    "ValidationError".to_owned(),
                    (*stated).to_owned(),
                )
            })
            .collect();
        assert_eq!(
            rows, want,
            "case {case:?}: expected Errors {want:?}, got {rows:?}"
        );
        let actual = served(&body);
        let records: Vec<(String, String)> = expected_records
            .iter()
            .map(|(group, identifier)| ((*group).to_owned(), (*identifier).to_owned()))
            .collect();
        assert_eq!(
            actual, records,
            "case {case:?}: expected Records {records:?}, got {actual:?}"
        );
        let left = unprocessed(&body);
        assert_eq!(
            left, 0,
            "case {case:?}: expected no UnprocessedIdentifiers, got {left}"
        );
    }
}

#[tokio::test]
async fn batch_get_record_serves_a_projection_of_features_the_group_declares() {
    let emulator = Emulator::new().await;

    // The legal neighbours of the projection rule: every name the group declares is served,
    // a declared name the stored record carries no value for is simply absent from it, and a
    // group recorded with no schema holds nothing to refuse a name against.
    let cases: Vec<ProjectionCase<'_>> = vec![
        (
            "every name defined, one of them projected",
            json!([entry(GROUP, &[NORTH], Some(&["label"]))]),
            GROUP,
            NORTH,
            vec![("label", "amber")],
        ),
        (
            "the two feature names the group's definition fixes",
            json!([entry(
                GROUP,
                &[NORTH],
                Some(&[IDENTIFIER_FEATURE, EVENT_TIME_FEATURE])
            )]),
            GROUP,
            NORTH,
            vec![(IDENTIFIER_FEATURE, NORTH), (EVENT_TIME_FEATURE, EVENT_TIME)],
        ),
        (
            "a declared feature the stored record carries no value for",
            json!([entry(GROUP, &[EAST], Some(&["label", "units"]))]),
            GROUP,
            EAST,
            vec![("label", "jade")],
        ),
        (
            "no projection at all serves every stored feature",
            json!([entry(GROUP, &[SOUTH], None)]),
            GROUP,
            SOUTH,
            vec![
                (IDENTIFIER_FEATURE, SOUTH),
                (EVENT_TIME_FEATURE, EVENT_TIME),
                ("label", "cobalt"),
                ("units", "7"),
            ],
        ),
        (
            "a group recorded with no schema holds no name against anything",
            json!([entry(
                SCHEMALESS_GROUP,
                &[LEGACY_RECORD],
                Some(&[UNDEFINED_FEATURE])
            )]),
            SCHEMALESS_GROUP,
            LEGACY_RECORD,
            vec![(UNDEFINED_FEATURE, "teal")],
        ),
    ];

    for (case, identifiers, group, identifier, expected) in cases {
        let (status, body) = emulator.batch_get_record(identifiers).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected BatchGetRecord 200, got {status} ({body:?})"
        );
        let rows = reported(&body);
        assert!(
            rows.is_empty(),
            "case {case:?}: expected no Errors, got {rows:?}"
        );
        let actual = served_features(&body, group, identifier);
        let want: Vec<(String, Value)> = expected
            .iter()
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect();
        assert_eq!(
            actual, want,
            "case {case:?}: expected Record {want:?}, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn get_record_refuses_a_projection_naming_features_the_group_does_not_declare() {
    let emulator = Emulator::new().await;

    // The single-record read holds the SAME projection to the same schema, and carries the
    // statement in its modelled `ValidationError` (HTTP 400) because it has no per-identifier
    // error channel to report it in.
    let refused: Vec<SingleReadRefusal<'_>> = vec![
        (
            "one undefined name alone",
            GROUP,
            NORTH,
            vec![UNDEFINED_FEATURE],
        ),
        (
            "an undefined name beside a defined one",
            GROUP,
            NORTH,
            vec!["label", UNDEFINED_FEATURE],
        ),
        (
            "two undefined names",
            GROUP,
            SOUTH,
            vec![UNDEFINED_FEATURE, OTHER_UNDEFINED_FEATURE],
        ),
        (
            "a name undefined in the OTHER group's schema",
            OTHER_GROUP,
            SIGHTING,
            vec![UNDEFINED_FEATURE],
        ),
        (
            "an identifier the group does not hold, with an undefined name",
            GROUP,
            "nosuchrecord",
            vec![UNDEFINED_FEATURE],
        ),
    ];

    for (case, group, identifier, names) in refused {
        let projection: String = names
            .iter()
            .map(|name| format!("&FeatureName={name}"))
            .collect();
        let (status, body) = emulator
            .get_record(
                group,
                &format!("RecordIdentifierValueAsString={identifier}{projection}"),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected GetRecord 400, got {status} ({body:?})"
        );
        let undefined: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| *name == UNDEFINED_FEATURE || *name == OTHER_UNDEFINED_FEATURE)
            .collect();
        let want = undefined_refusal(group, &undefined);
        let stated = message(&body);
        assert_eq!(
            stated, want,
            "case {case:?}: expected message {want:?}, got {stated:?}"
        );
    }

    // The legal neighbours: names the group declares are served, a declared name the record
    // carries no value for narrows the answer, and a group with no recorded schema serves
    // whatever a projection names.
    let accepted: Vec<SingleReadCase<'_>> = vec![
        (
            "a declared name",
            GROUP,
            NORTH,
            vec!["label"],
            vec!["label"],
        ),
        (
            "the two names the group's definition fixes",
            GROUP,
            NORTH,
            vec![IDENTIFIER_FEATURE, EVENT_TIME_FEATURE],
            vec![IDENTIFIER_FEATURE, EVENT_TIME_FEATURE],
        ),
        (
            "a declared name the stored record carries no value for",
            GROUP,
            EAST,
            vec!["label", "units"],
            vec!["label"],
        ),
        (
            "a group recorded with no schema",
            SCHEMALESS_GROUP,
            LEGACY_RECORD,
            vec![UNDEFINED_FEATURE],
            vec![UNDEFINED_FEATURE],
        ),
    ];

    for (case, group, identifier, names, expected) in accepted {
        let projection: String = names
            .iter()
            .map(|name| format!("&FeatureName={name}"))
            .collect();
        let (status, body) = emulator
            .get_record(
                group,
                &format!("RecordIdentifierValueAsString={identifier}{projection}"),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetRecord 200, got {status} ({body:?})"
        );
        let actual: Vec<String> = body
            .get("Record")
            .and_then(Value::as_array)
            .map(|record| record.iter().map(|held| text(held, "FeatureName")).collect())
            .unwrap_or_default();
        let want: Vec<String> = expected.iter().map(|name| (*name).to_owned()).collect();
        assert_eq!(
            actual, want,
            "case {case:?}: expected features {want:?}, got {actual:?}"
        );
    }
}
