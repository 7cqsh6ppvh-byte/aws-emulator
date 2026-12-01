// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Glue schema-registry VERSION BOOKKEEPING a read reports: what the
//! metadata writes say about the version a request addressed, and what `GetSchema` says about
//! the schema set's checkpoint.
//!
//! The rule under test: these answers carry the version a request NAMED, never the schema
//! set's current head.
//!
//! 1. `PutSchemaVersionMetadata` and `RemoveSchemaVersionMetadata` both answer with a
//!    `LatestVersion` (`LatestSchemaVersionBoolean`, `@default false`) and a `VersionNumber`
//!    (`VersionLongNumber`, `@range` 1..100000) filled from the `SchemaVersionNumber` the
//!    REQUEST carried — `smithy_query shape=PutSchemaVersionMetadataResponse,
//!    RemoveSchemaVersionMetadataResponse,SchemaVersionNumber` — so a request that addresses
//!    the version by its own `SchemaVersionId`, or by a wrapper naming only "the latest
//!    version available for the schema", is answered with each member at its primitive default
//!    (the flag `false`, the number `0`, which the member's own range does not otherwise
//!    admit). The `SchemaVersionId` the same answer carries is the version the write landed on,
//!    read off the store.
//! 2. `GetSchemaResponse$SchemaCheckpoint` is "the version number of the checkpoint (the last
//!    time the compatibility mode was changed)", a value distinct from `LatestSchemaVersion`:
//!    registering further versions moves the latest-version counters and leaves the checkpoint
//!    where the create set it, and only an `UpdateSchema` carrying a `VersionNumber` moves it
//!    ("if the value for the VersionNumber (checkpoint) is provided … this can be used to
//!    set/reset a checkpoint for the schema").
//!
//! The suites are TABLES whose rows differ along what the rule generalises over: the FORM the
//! version is addressed by, WHICH version of the set that is (its head and a version below the
//! head), which of the two metadata writes is driven, and how many versions the schema set
//! holds when its checkpoint is read.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::{DEFAULT_REGISTRY_NAME, FIRST_SCHEMA_VERSION};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok};

/// The first version every schema set here is created with: the smallest Avro record the
/// `AVRO` data format accepts.
const BASE: &str = r#"{"type":"record","name":"User","fields":[{"name":"id","type":"string"}]}"#;

/// An Avro record carrying `fields` many optional fields, so every registration below stores a
/// definition no other registration of the same set stored.
fn avro_with_fields(fields: usize) -> String {
    let declared: Vec<String> = (0..fields)
        .map(|index| format!(r#"{{"name":"f{index}","type":["null","string"],"default":null}}"#))
        .collect();
    format!(
        r#"{{"type":"record","name":"User","fields":[{{"name":"id","type":"string"}}{}{}]}}"#,
        if declared.is_empty() { "" } else { "," },
        declared.join(",")
    )
}

/// Create the schema set `schema` holding [`BASE`] as its first version, and report the
/// create's answer.
///
/// `Compatibility` is `NONE` — "any new version added will be accepted without undergoing a
/// compatibility check" — so what the rows vary is the version bookkeeping and not the
/// compatibility verdict of each definition.
async fn given_schema(router: &MultiServiceRouter, schema: &str) -> Value {
    ok(
        router,
        "CreateSchema",
        &json!({
            "SchemaName": schema,
            "DataFormat": "AVRO",
            "Compatibility": "NONE",
            "SchemaDefinition": BASE,
        }),
    )
    .await
}

/// Register `definition` as a further version of `schema`, and report its answer.
async fn register(router: &MultiServiceRouter, schema: &str, definition: &str) -> Value {
    ok(
        router,
        "RegisterSchemaVersion",
        &json!({
            "SchemaId": { "SchemaName": schema },
            "SchemaDefinition": definition,
        }),
    )
    .await
}

/// The `GetSchema` answer for the schema set `schema` of the default registry.
async fn schema_read(router: &MultiServiceRouter, schema: &str) -> Value {
    ok(
        router,
        "GetSchema",
        &json!({
            "SchemaId": { "SchemaName": schema, "RegistryName": DEFAULT_REGISTRY_NAME },
        }),
    )
    .await
}

/// A string member of a response body.
fn text(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: {member} must be a string, got {body}"))
        .to_string()
}

/// A numeric member of a response body.
fn number(case: &str, body: &Value, member: &str) -> i64 {
    body.get(member)
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case}: {member} must be a number, got {body}"))
}

/// The `VersionNumber` an answer carries, which the service reports even when it is the
/// primitive default the modelled range does not admit.
fn version_number(case: &str, body: &Value) -> i64 {
    number(case, body, "VersionNumber")
}

/// The `LatestVersion` flag an answer carries, defaulted the way the model defaults it.
fn latest_flag(body: &Value) -> bool {
    body.get("LatestVersion")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// One row of the metadata-write table: the form the version is addressed by, and the two
/// members the answer must echo off that address.
struct Address {
    case: &'static str,
    /// The request members addressing the version.
    members: Value,
    /// `VersionNumber` as the answer must report it.
    echoed_number: i64,
    /// `LatestVersion` as the answer must report it.
    echoed_latest: bool,
    /// The version the write must land on, as an index into the ids the staging registered.
    lands_on: usize,
}

/// The metadata writes report the version ADDRESS the request carried — not the schema set's
/// head — while the `SchemaVersionId` beside it names the version the write actually landed on.
///
/// The rows address a schema set holding three versions: its head and the two below it, by the
/// version's own id, by the schema set plus an explicit version number, and by the schema set
/// plus "the latest version available for the schema". Each row drives BOTH writes, since the
/// two share this projection.
#[tokio::test]
async fn a_metadata_write_reports_the_version_address_it_was_given() {
    let router = emulator();
    let schema = "metadata-address-echo";
    let created = given_schema(&router, schema).await;

    // Three versions, so a row can address a version well below the head.
    let mut ids = vec![text("staging", &created, "SchemaVersionId")];
    for fields in 1..=2 {
        let registered = register(&router, schema, &avro_with_fields(fields)).await;
        ids.push(text("staging", &registered, "SchemaVersionId"));
    }
    let head = ids.len() - 1;

    let rows: Vec<Address> = vec![
        Address {
            case: "the head version, by its own id",
            members: json!({ "SchemaVersionId": ids[head] }),
            echoed_number: 0,
            echoed_latest: false,
            lands_on: head,
        },
        Address {
            case: "the version the create registered, by its own id",
            members: json!({ "SchemaVersionId": ids[0] }),
            echoed_number: 0,
            echoed_latest: false,
            lands_on: 0,
        },
        Address {
            case: "a version below the head, by its own id",
            members: json!({ "SchemaVersionId": ids[1] }),
            echoed_number: 0,
            echoed_latest: false,
            lands_on: 1,
        },
        Address {
            case: "a version below the head, by the schema set and its number",
            members: json!({
                "SchemaId": { "SchemaName": schema, "RegistryName": DEFAULT_REGISTRY_NAME },
                "SchemaVersionNumber": { "VersionNumber": 2 },
            }),
            echoed_number: 2,
            echoed_latest: false,
            lands_on: 1,
        },
        Address {
            case: "the head version, by the schema set and its number",
            members: json!({
                "SchemaId": { "SchemaName": schema, "RegistryName": DEFAULT_REGISTRY_NAME },
                "SchemaVersionNumber": { "VersionNumber": 3 },
            }),
            echoed_number: 3,
            echoed_latest: false,
            lands_on: head,
        },
        Address {
            case: "the latest version available for the schema",
            members: json!({
                "SchemaId": { "SchemaName": schema, "RegistryName": DEFAULT_REGISTRY_NAME },
                "SchemaVersionNumber": { "LatestVersion": true },
            }),
            echoed_number: 0,
            echoed_latest: true,
            lands_on: head,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // One key per row, so no row's pair collides with another's on the same version.
        let key = format!("owner-{index}");
        let value = "data.platform@example.com";
        let mut body = row.members.clone();
        body["MetadataKeyValue"] = json!({ "MetadataKey": key, "MetadataValue": value });

        let put = ok(&router, "PutSchemaVersionMetadata", &body).await;
        assert_eq!(
            (version_number(case, &put), latest_flag(&put)),
            (row.echoed_number, row.echoed_latest),
            "case {case}: the put must report the address it was given, expected \
             VersionNumber {} / LatestVersion {}, got {put}",
            row.echoed_number,
            row.echoed_latest
        );
        assert_eq!(
            text(case, &put, "SchemaVersionId"),
            ids[row.lands_on],
            "case {case}: the put must name the version it wrote to, got {put}"
        );

        // The pair really is on that version: the read addressed by that version's own id
        // reports it, so the echoed address is not the version the write chose.
        let read = ok(
            &router,
            "QuerySchemaVersionMetadata",
            &json!({ "SchemaVersionId": ids[row.lands_on] }),
        )
        .await;
        assert!(
            read.get("MetadataInfoMap")
                .and_then(Value::as_object)
                .is_some_and(|map| map.contains_key(&key)),
            "case {case}: the pair must be held by the version the put named, got {read}"
        );

        let removed = ok(&router, "RemoveSchemaVersionMetadata", &body).await;
        assert_eq!(
            (version_number(case, &removed), latest_flag(&removed)),
            (row.echoed_number, row.echoed_latest),
            "case {case}: the remove must report the address it was given, expected \
             VersionNumber {} / LatestVersion {}, got {removed}",
            row.echoed_number,
            row.echoed_latest
        );
        assert_eq!(
            text(case, &removed, "SchemaVersionId"),
            ids[row.lands_on],
            "case {case}: the remove must name the version it took the pair off, got {removed}"
        );
    }
}

/// A schema set's `SchemaCheckpoint` is not its head version: the create check-points the
/// version it registered, further registrations move the latest-version counters and leave the
/// checkpoint there, and an update moves it only when it carries a version NUMBER.
///
/// The rows differ along how many versions the set holds when its checkpoint is read.
#[tokio::test]
async fn the_checkpoint_is_not_the_latest_registered_version() {
    // (case, how many versions to register after the create)
    let rows: Vec<(&str, usize)> = vec![
        ("the version the create registered alone", 0),
        ("one further version", 1),
        ("two further versions", 2),
        ("four further versions", 4),
    ];

    for (index, (case, registered)) in rows.into_iter().enumerate() {
        let router = emulator();
        let schema = format!("checkpoint-vs-head-{index}");
        given_schema(&router, &schema).await;
        for fields in 1..=registered {
            register(&router, &schema, &avro_with_fields(fields)).await;
        }
        let head = FIRST_SCHEMA_VERSION + i64::try_from(registered).expect("a row registers few");

        // "When the schema set is created, a version checkpoint will be set to the first
        // version", and nothing a registration does moves it.
        let read = schema_read(&router, &schema).await;
        assert_eq!(
            number(case, &read, "LatestSchemaVersion"),
            head,
            "case {case}: the latest version counts the registrations, got {read}"
        );
        assert_eq!(
            number(case, &read, "SchemaCheckpoint"),
            FIRST_SCHEMA_VERSION,
            "case {case}: a registration must not move the checkpoint, got {read}"
        );

        // An update naming "the latest version available for the schema" carries no version
        // number, so it check-points nothing either.
        ok(
            &router,
            "UpdateSchema",
            &json!({
                "SchemaId": { "SchemaName": schema },
                "SchemaVersionNumber": { "LatestVersion": true },
            }),
        )
        .await;
        let read = schema_read(&router, &schema).await;
        assert_eq!(
            number(case, &read, "SchemaCheckpoint"),
            FIRST_SCHEMA_VERSION,
            "case {case}: an update carrying no version number must leave the checkpoint \
             where it was, got {read}"
        );

        // The number a request DOES carry is the one the set is check-pointed at, whether or
        // not it is the head.
        ok(
            &router,
            "UpdateSchema",
            &json!({
                "SchemaId": { "SchemaName": schema },
                "SchemaVersionNumber": { "VersionNumber": head },
            }),
        )
        .await;
        let read = schema_read(&router, &schema).await;
        assert_eq!(
            number(case, &read, "SchemaCheckpoint"),
            head,
            "case {case}: the update check-points the set at the number it named, got {read}"
        );

        // A registration after the checkpoint moves the head past it and leaves it alone, so
        // the two members are reported independently.
        register(&router, &schema, &avro_with_fields(registered + 5)).await;
        let read = schema_read(&router, &schema).await;
        assert_eq!(
            (
                number(case, &read, "LatestSchemaVersion"),
                number(case, &read, "SchemaCheckpoint"),
            ),
            (head + 1, head),
            "case {case}: a registration moves the head and not the checkpoint, got {read}"
        );
    }
}
