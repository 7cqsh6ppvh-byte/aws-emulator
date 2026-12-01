// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DeleteRegistry`: the delete of a schema registry, what it
//! deactivates while it drains, and the removal of the whole subtree the clock owes it.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is the HTTP behaviour and not a direct call into a handler.
//!
//! The suites are tables: each row is one registry along the axes the rule generalises over
//! — how the delete addresses it (by name, by ARN, by both), how much it holds (nothing, one
//! schema set, three of them, one carrying several versions), and the name's length at each
//! published bound and the character classes its pattern admits. The recorded workflow's own
//! case, a named registry holding one schema set and deleted by name, is one row among them.

use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::messages::{
    registry_is_being_deleted, registry_not_found_at, registry_not_found_for_schema,
    SCHEMA_NOT_FOUND,
};
use service_com_amazonaws_glue_awsglue::state::{
    ComAmazonawsGlueAwsglueState, REGISTRY_DELETE_SETTLES_AFTER, REGISTRY_STATUS_AVAILABLE,
    REGISTRY_STATUS_DELETING,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator_on, error_code, error_message, ok, ACCOUNT_ID};

/// The Region every request from this harness is scoped to, which is the Region the ARNs a
/// response carries are minted for.
const REGION: &str = "us-east-1";

/// The longest name `SchemaRegistryNameString` admits.
///
/// Source: `smithy_query operation=DeleteRegistry` — `RegistryName` targets
/// `SchemaRegistryNameString`, length 1..255, pattern `^[a-zA-Z0-9-_$#.]+$`.
const MAX_NAME_LENGTH: usize = 255;

/// The `Compatibility` every schema set here is created with, so a row may register further
/// versions against it without the mode deciding whether the registration is admitted: of the
/// modelled `Compatibility` values, the one that checks nothing.
const NO_COMPATIBILITY_CHECK: &str = "NONE";

/// The Avro definition the first version of every schema set here carries.
const AVRO_BASE: &str = concat!(
    r#"{"type":"record","name":"Payment","namespace":"com.example","fields":"#,
    r#"[{"name":"id","type":"string"}]}"#
);

/// One further Avro definition per extra version a row registers, so each version of a set
/// carries a definition of its own.
fn avro_version(index: usize) -> String {
    format!(
        concat!(
            r#"{{"type":"record","name":"Payment","namespace":"com.example","fields":"#,
            r#"[{{"name":"id","type":"string"}},{{"name":"field_{index}","type":"long"}}]}}"#
        ),
        index = index
    )
}

/// The ARN of registry `name` as this endpoint mints it.
fn registry_arn(name: &str) -> String {
    format!("arn:aws:glue:{REGION}:{ACCOUNT_ID}:registry/{name}")
}

/// The string member `member` of `body`.
fn text(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: {member} must be a string, got {body}"))
        .to_string()
}

/// How one row's delete addresses its registry — every form a `RegistryId` can take.
#[derive(Debug, Clone, Copy)]
enum Addressing {
    /// `RegistryName` alone.
    Name,
    /// `RegistryArn` alone.
    Arn,
    /// Both members, naming the same registry.
    Both,
}

impl Addressing {
    /// The `RegistryId` wrapper this addressing sends for registry `name`.
    fn registry_id(self, name: &str) -> Value {
        match self {
            Self::Name => json!({ "RegistryName": name }),
            Self::Arn => json!({ "RegistryArn": registry_arn(name) }),
            Self::Both => json!({
                "RegistryName": name,
                "RegistryArn": registry_arn(name),
            }),
        }
    }

    /// The registry miss a request addressed this way is refused with: the fixed sentence and
    /// the two members AS SENT, which is what the service renders back.
    fn expected_miss(self, name: &str) -> String {
        let arn = registry_arn(name);
        match self {
            Self::Name => registry_not_found_at(Some(name), None),
            Self::Arn => registry_not_found_at(None, Some(&arn)),
            Self::Both => registry_not_found_at(Some(name), Some(&arn)),
        }
    }
}

/// One row of the delete table.
struct Case {
    /// What this row varies, named in every assertion.
    label: &'static str,
    /// The registry the delete addresses.
    name: String,
    /// The `Description` the registry was created with, which the delete must leave alone.
    description: Option<&'static str>,
    /// The schema sets created inside it, in create order.
    schemas: &'static [&'static str],
    /// How many further versions are registered against the FIRST schema set.
    extra_versions: usize,
    /// How this row's delete addresses the registry.
    addressing: Addressing,
}

/// The table: one row per registry along the axes the rule generalises over.
fn cases() -> Vec<Case> {
    vec![
        Case {
            // The recorded workflow's own shape: a named registry holding one schema set,
            // deleted by name.
            label: "one schema set, deleted by name",
            name: "compatibility-registry".to_string(),
            description: Some("schemas whose compatibility is enforced across versions"),
            schemas: &["payments"],
            extra_versions: 0,
            addressing: Addressing::Name,
        },
        Case {
            label: "a registry holding nothing, deleted by ARN",
            name: "empty-registry".to_string(),
            description: None,
            schemas: &[],
            extra_versions: 0,
            addressing: Addressing::Arn,
        },
        Case {
            label: "three schema sets, deleted by both members",
            name: "wide-registry".to_string(),
            description: Some("several schema sets under one registry"),
            schemas: &["orders", "payments", "shipments"],
            extra_versions: 0,
            addressing: Addressing::Both,
        },
        Case {
            label: "one schema set of three versions, deleted by name",
            name: "versioned-registry".to_string(),
            description: Some("a schema set with a version history"),
            schemas: &["payments"],
            extra_versions: 2,
            addressing: Addressing::Name,
        },
        Case {
            label: "a name of the shortest admitted length",
            name: "r".to_string(),
            description: None,
            schemas: &["payments"],
            extra_versions: 0,
            addressing: Addressing::Arn,
        },
        Case {
            label: "a name of the longest admitted length",
            name: "z".repeat(MAX_NAME_LENGTH),
            description: Some("sitting on the published name-length bound"),
            schemas: &["payments"],
            extra_versions: 0,
            addressing: Addressing::Name,
        },
        Case {
            label: "every character class the name pattern admits",
            name: "ops_registry-01$dev#north.east".to_string(),
            description: Some("punctuation the pattern admits"),
            schemas: &["payments"],
            extra_versions: 1,
            addressing: Addressing::Both,
        },
    ]
}

/// What one row's setup left behind: the router it was staged on, the engine under it and the
/// `SchemaVersionId` of the first version of the row's first schema set, if it has one.
struct Staged {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    first_version_id: Option<String>,
}

/// Create the row's registry, the schema sets it holds and the further versions it carries,
/// all over the wire — so what the delete acts on is state the service itself wrote.
async fn stage(case: &Case) -> Staged {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(engine.clone());
    let label = case.label;

    let mut body = json!({ "RegistryName": case.name });
    if let Some(description) = case.description {
        body["Description"] = json!(description);
    }
    ok(&router, "CreateRegistry", &body).await;

    let mut first_version_id = None;
    for schema in case.schemas {
        let created = ok(
            &router,
            "CreateSchema",
            &json!({
                "RegistryId": { "RegistryName": case.name },
                "SchemaName": schema,
                "DataFormat": "AVRO",
                "Compatibility": NO_COMPATIBILITY_CHECK,
                "SchemaDefinition": AVRO_BASE,
            }),
        )
        .await;
        if first_version_id.is_none() {
            first_version_id = Some(text(label, &created, "SchemaVersionId"));
        }
    }
    if let Some(first) = case.schemas.first() {
        for index in 0..case.extra_versions {
            ok(
                &router,
                "RegisterSchemaVersion",
                &json!({
                    "SchemaId": { "RegistryName": case.name, "SchemaName": first },
                    "SchemaDefinition": avro_version(index),
                }),
            )
            .await;
        }
    }

    Staged {
        router,
        engine,
        first_version_id,
    }
}

/// The names `ListRegistries` reports, in the order it reported them.
async fn listed_registries(router: &MultiServiceRouter) -> Vec<String> {
    let listing = ok(router, "ListRegistries", &json!({})).await;
    listing
        .get("Registries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("ListRegistries must report a Registries list, got {listing}"))
        .iter()
        .map(|entry| {
            entry
                .get("RegistryName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every listed registry carries a name, got {entry}"))
                .to_string()
        })
        .collect()
}

/// Bring the removal the clock owes registry `name` into the PAST, so the next call
/// materialises it: the due instant is what decides the removal, and a test drives that
/// instant rather than waiting for it.
fn reach_the_removal_instant(engine: &Arc<engine::InMemoryEngine>, case: &str, name: &str) {
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let mut store = state.lock();
    let registry = store
        .registry_mut(name)
        .unwrap_or_else(|| panic!("case {case}: the registry is still stored while it drains"));
    registry.removed_at = Some(SystemTime::UNIX_EPOCH);
}

// ---------------------------------------------------------------------------
// The delete is accepted, and the registry drains
// ---------------------------------------------------------------------------

/// A delete of a registry this endpoint holds is ACCEPTED: it answers the registry's name and
/// ARN with the `DELETING` status, the registry reports that status to the read its own
/// documentation points a caller at, a listing leaves it out, and the removal it owes is a
/// span away rather than immediate — so what it holds is still stored while it drains.
#[tokio::test]
async fn a_delete_is_accepted_and_the_registry_reports_that_it_is_being_deleted() {
    for case in cases() {
        let label = case.label;
        let staged = stage(&case).await;
        let router = &staged.router;

        let before = SystemTime::now();
        let deleted = ok(
            router,
            "DeleteRegistry",
            &json!({ "RegistryId": case.addressing.registry_id(&case.name) }),
        )
        .await;
        assert_eq!(
            text(label, &deleted, "RegistryName"),
            case.name,
            "case {label}: expected RegistryName {}, got {deleted}",
            case.name
        );
        assert_eq!(
            text(label, &deleted, "RegistryArn"),
            registry_arn(&case.name),
            "case {label}: expected the registry's ARN, got {deleted}"
        );
        assert_eq!(
            text(label, &deleted, "Status"),
            REGISTRY_STATUS_DELETING,
            "case {label}: a successful delete returns the Deleting status, got {deleted}"
        );

        // "To get the status of the delete operation, you can call the GetRegistry API after
        // the asynchronous call": the record is still read, in the status the delete put it
        // in, with the description its own create carried.
        let read_body = json!({ "RegistryId": { "RegistryName": case.name } });
        let read = ok(router, "GetRegistry", &read_body).await;
        assert_eq!(
            text(label, &read, "Status"),
            REGISTRY_STATUS_DELETING,
            "case {label}: a draining registry reports the Deleting status, got {read}"
        );
        assert_eq!(
            read.get("Description").cloned(),
            case.description.map(|description| json!(description)),
            "case {label}: the delete left the stored Description alone, got {read}"
        );
        let again = ok(router, "GetRegistry", &read_body).await;
        assert_eq!(
            read, again,
            "case {label}: two reads of one draining registry must answer the same thing, got \
             {read} then {again}"
        );

        // "Registries in the Deleting status will not be included in the results."
        let listed = listed_registries(router).await;
        assert!(
            !listed.contains(&case.name),
            "case {label}: a draining registry is left out of the listing, got {listed:?}"
        );

        // The removal is owed at an instant AHEAD of the call that accepted the delete, which
        // is why the caller above still observed the registry draining; until then the
        // registry and everything it holds are still stored.
        let state = staged.engine.state::<ComAmazonawsGlueAwsglueState>();
        let store = state.lock();
        let stored = store
            .registry(&case.name)
            .unwrap_or_else(|| panic!("case {label}: the record stays until its removal is due"));
        assert!(
            stored.removed_at.is_some(),
            "case {label}: an accepted delete records the instant the removal is due"
        );
        let removed_at = stored.removed_at.expect("the removal instant was recorded");
        assert!(
            removed_at >= before + REGISTRY_DELETE_SETTLES_AFTER,
            "case {label}: the removal falls due a span after the delete, got {removed_at:?} \
             against a call made no earlier than {before:?}"
        );
        let held: Vec<&str> = stored.schemas.keys().map(String::as_str).collect();
        let mut expected = case.schemas.to_vec();
        expected.sort_unstable();
        assert_eq!(
            held, expected,
            "case {label}: what the registry holds is still stored while it drains, got \
             {held:?}"
        );
    }
}

/// A registry whose delete has been accepted serves no online operation: "deleting a registry
/// will deactivate all online operations for the registry such as the UpdateRegistry,
/// CreateSchema, UpdateSchema, and RegisterSchemaVersion APIs", and every read of a schema set
/// it held is answered the same way — the registry names nothing.
#[tokio::test]
async fn a_draining_registry_serves_no_online_operation() {
    for case in cases() {
        let label = case.label;
        let staged = stage(&case).await;
        let router = &staged.router;
        ok(
            router,
            "DeleteRegistry",
            &json!({ "RegistryId": case.addressing.registry_id(&case.name) }),
        )
        .await;

        let registry_miss = registry_not_found_at(Some(&case.name), None);
        let mut deactivated: Vec<(String, &str, Value, String)> = vec![
            (
                "UpdateRegistry".to_string(),
                "EntityNotFoundException",
                json!({
                    "RegistryId": { "RegistryName": case.name },
                    "Description": "an update of a registry that is draining",
                }),
                registry_miss.clone(),
            ),
            (
                "CreateSchema".to_string(),
                "EntityNotFoundException",
                json!({
                    "RegistryId": { "RegistryName": case.name },
                    "SchemaName": "a-schema-created-while-draining",
                    "DataFormat": "AVRO",
                    "Compatibility": NO_COMPATIBILITY_CHECK,
                    "SchemaDefinition": AVRO_BASE,
                }),
                registry_miss.clone(),
            ),
            (
                "DeleteRegistry".to_string(),
                "ConcurrentModificationException",
                json!({ "RegistryId": case.addressing.registry_id(&case.name) }),
                registry_is_being_deleted(&case.name),
            ),
        ];
        if let Some(schema) = case.schemas.first() {
            let schema_id = json!({ "RegistryName": case.name, "SchemaName": schema });
            deactivated.push((
                "GetSchema".to_string(),
                "EntityNotFoundException",
                json!({ "SchemaId": schema_id.clone() }),
                registry_not_found_for_schema(&case.name),
            ));
            deactivated.push((
                "RegisterSchemaVersion".to_string(),
                "EntityNotFoundException",
                json!({ "SchemaId": schema_id, "SchemaDefinition": avro_version(99) }),
                SCHEMA_NOT_FOUND.to_string(),
            ));
        }

        for (operation, expected_code, body, expected_message) in deactivated {
            let (status, refusal) = call(router, &operation, &body).await;
            assert_eq!(
                status, 400,
                "case {label} {operation}: expected 400, got {status} with {refusal}"
            );
            assert!(
                error_code(&refusal).contains(expected_code),
                "case {label} {operation}: expected {expected_code}, got {refusal}"
            );
            assert_eq!(
                error_message(&refusal),
                expected_message,
                "case {label} {operation}: expected the refusal to state the registry, got \
                 {refusal}"
            );
        }

        // A version is addressed by the id its registration minted, with no registry named at
        // all, and that address resolves nothing inside a draining registry either.
        if let Some(version_id) = staged.first_version_id.as_deref() {
            let (status, refusal) = call(
                router,
                "GetSchemaVersion",
                &json!({ "SchemaVersionId": version_id }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {label} GetSchemaVersion: expected 400, got {status} with {refusal}"
            );
            assert!(
                error_code(&refusal).contains("EntityNotFoundException"),
                "case {label} GetSchemaVersion: expected EntityNotFoundException, got {refusal}"
            );
        }

        // The tag surface resolves the same registry by its ARN, so a draining registry
        // carries no tag set for it to read either.
        let (status, refusal) = call(
            router,
            "GetTags",
            &json!({ "ResourceArn": registry_arn(&case.name) }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {label} GetTags: expected 400, got {status} with {refusal}"
        );
        assert!(
            error_code(&refusal).contains("EntityNotFoundException"),
            "case {label} GetTags: expected EntityNotFoundException, got {refusal}"
        );
    }
}

// ---------------------------------------------------------------------------
// The removal the clock owes
// ---------------------------------------------------------------------------

/// From the instant the removal falls due the registry is gone, and so is everything it held:
/// "delete the entire registry including schema and all of its versions". The read of the
/// registry and of any schema set it held is a miss, the listing holds none of it, the store
/// holds no record, and the name is free for a create again — which brings back an empty
/// registry and none of the subtree.
#[tokio::test]
async fn the_removal_the_clock_owes_takes_the_registry_and_everything_it_held() {
    for case in cases() {
        let label = case.label;
        let staged = stage(&case).await;
        let router = &staged.router;
        ok(
            router,
            "DeleteRegistry",
            &json!({ "RegistryId": case.addressing.registry_id(&case.name) }),
        )
        .await;
        reach_the_removal_instant(&staged.engine, label, &case.name);

        let (status, refusal) = call(
            router,
            "GetRegistry",
            &json!({ "RegistryId": case.addressing.registry_id(&case.name) }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {label}: expected 400 once the removal is due, got {status} with {refusal}"
        );
        assert!(
            error_code(&refusal).contains("EntityNotFoundException"),
            "case {label}: expected EntityNotFoundException, got {refusal}"
        );
        assert_eq!(
            error_message(&refusal),
            case.addressing.expected_miss(&case.name),
            "case {label}: expected the registry miss wording, got {refusal}"
        );

        for schema in case.schemas {
            let (status, refusal) = call(
                router,
                "GetSchema",
                &json!({ "SchemaId": { "RegistryName": case.name, "SchemaName": schema } }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {label} schema {schema}: expected 400, got {status} with {refusal}"
            );
            assert!(
                error_code(&refusal).contains("EntityNotFoundException"),
                "case {label} schema {schema}: expected EntityNotFoundException, got {refusal}"
            );
        }

        let listed = listed_registries(router).await;
        assert!(
            !listed.contains(&case.name),
            "case {label}: a removed registry is in no listing, got {listed:?}"
        );
        {
            let state = staged.engine.state::<ComAmazonawsGlueAwsglueState>();
            let store = state.lock();
            assert!(
                store.registry(&case.name).is_none(),
                "case {label}: the store holds no record of a removed registry, got {:?}",
                store.registries.keys().collect::<Vec<_>>()
            );
            assert_eq!(
                store.stored_schemas(),
                0,
                "case {label}: the schema sets the registry held went with it"
            );
        }

        // The name is free again, and what comes back is an EMPTY registry: the subtree the
        // removal took does not return with it.
        let recreated = ok(
            router,
            "CreateRegistry",
            &json!({ "RegistryName": case.name }),
        )
        .await;
        assert_eq!(
            text(label, &recreated, "RegistryName"),
            case.name,
            "case {label}: the name a removed registry held is free again, got {recreated}"
        );
        let read = ok(
            router,
            "GetRegistry",
            &json!({ "RegistryId": { "RegistryName": case.name } }),
        )
        .await;
        assert_eq!(
            text(label, &read, "Status"),
            REGISTRY_STATUS_AVAILABLE,
            "case {label}: the recreated registry is available, got {read}"
        );
        assert_eq!(
            read.get("Description").cloned(),
            None,
            "case {label}: the recreated registry carries nothing of the removed one, got {read}"
        );
        for schema in case.schemas {
            let (status, refusal) = call(
                router,
                "GetSchema",
                &json!({ "SchemaId": { "RegistryName": case.name, "SchemaName": schema } }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {label} schema {schema}: the removed subtree does not come back with the \
                 name, got {status} with {refusal}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Refusals of the delete itself
// ---------------------------------------------------------------------------

/// A `RegistryId` that resolves to a registry this endpoint holds none of is refused with 400
/// `EntityNotFoundException` naming what was looked for, and a `RegistryId` that names no
/// registry at all is a bad parameter — 400 `InvalidInputException`. Neither touches the
/// registry this endpoint does hold.
#[tokio::test]
async fn a_delete_this_endpoint_cannot_serve_changes_nothing() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_on(engine.clone());
    ok(
        &router,
        "CreateRegistry",
        &json!({ "RegistryName": "present-registry" }),
    )
    .await;

    let misses = [
        (
            "a name no create has taken",
            json!({ "RegistryName": "absent-registry" }),
        ),
        (
            "an ARN of a registry no create has taken",
            json!({ "RegistryArn": registry_arn("absent-registry") }),
        ),
        (
            "an ARN of another Region",
            json!({
                "RegistryArn": format!("arn:aws:glue:eu-west-1:{ACCOUNT_ID}:registry/present-registry"),
            }),
        ),
        (
            "an ARN of another account",
            json!({ "RegistryArn": "arn:aws:glue:us-east-1:210987654321:registry/present-registry" }),
        ),
    ];
    for (label, registry_id) in misses {
        // The refusal states the address the request SENT, member for member, so the
        // expectation is read off the row's own `RegistryId`.
        let expected = registry_not_found_at(
            registry_id.get("RegistryName").and_then(Value::as_str),
            registry_id.get("RegistryArn").and_then(Value::as_str),
        );
        let (status, refusal) =
            call(&router, "DeleteRegistry", &json!({ "RegistryId": registry_id })).await;
        assert_eq!(
            status, 400,
            "case {label}: expected 400, got {status} with {refusal}"
        );
        assert!(
            error_code(&refusal).contains("EntityNotFoundException"),
            "case {label}: expected EntityNotFoundException, got {refusal}"
        );
        assert_eq!(
            error_message(&refusal),
            expected,
            "case {label}: the refusal states the address the request sent, got {refusal}"
        );
    }

    let bad_parameters = [
        ("neither member", json!({})),
        (
            "two members naming different registries",
            json!({
                "RegistryName": "present-registry",
                "RegistryArn": registry_arn("another-registry"),
            }),
        ),
        (
            "an ARN of another kind of Glue resource",
            json!({ "RegistryArn": format!("arn:aws:glue:{REGION}:{ACCOUNT_ID}:database/sales") }),
        ),
        (
            "an ARN whose registry segment carries a deeper resource path",
            json!({
                "RegistryArn": format!("arn:aws:glue:{REGION}:{ACCOUNT_ID}:registry/outer/inner"),
            }),
        ),
    ];
    for (label, registry_id) in bad_parameters {
        let (status, refusal) =
            call(&router, "DeleteRegistry", &json!({ "RegistryId": registry_id })).await;
        assert_eq!(
            status, 400,
            "case {label}: expected 400, got {status} with {refusal}"
        );
        assert!(
            error_code(&refusal).contains("InvalidInputException"),
            "case {label}: expected InvalidInputException, got {refusal}"
        );
    }

    // Every refusal above left the one registry this endpoint holds exactly as it was.
    let read = ok(
        &router,
        "GetRegistry",
        &json!({ "RegistryId": { "RegistryName": "present-registry" } }),
    )
    .await;
    assert_eq!(
        text("a refused delete", &read, "Status"),
        REGISTRY_STATUS_AVAILABLE,
        "case every refused row: the stored registry is untouched, got {read}"
    );
    let state = engine.state::<ComAmazonawsGlueAwsglueState>();
    let store = state.lock();
    let stored: Vec<&String> = store.registries.keys().collect();
    assert_eq!(
        stored,
        vec!["present-registry"],
        "case every refused row: the store holds exactly the created registry, got {stored:?}"
    );
}
