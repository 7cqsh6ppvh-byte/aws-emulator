// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `DeleteConnectionType`: removing the CUSTOM connection type this
//! account registered under a name.
//!
//! The rule under test: the delete removes the ONE registration stored under the name it
//! addresses — the record a `RegisterConnectionType` wrote — so every later read of that name
//! misses, the tags the registration carried are gone with it, the name is free to register
//! again, and every other registration is left exactly as it was; a name this account
//! registered no connection type under is refused with 400 `EntityNotFoundException` naming
//! the type the request addressed, and removes nothing.
//!
//! The rows of each suite differ along what the rule generalises over: the spelling, case and
//! length of the registered name, whether the registration was described and tagged, how many
//! registrations the store holds beside it and which of them is deleted, and — for the
//! refusals — whether the name was never registered, was already deleted, differs from a
//! registered one only in case or in a suffix, carries no `REST-` prefix at all, or names a
//! connector the service itself SHIPS (which is no registration of this account and so is not
//! deletable, while staying readable).
//!
//! The documentation the suite reads (`DeleteConnectionType`: "deletes a custom connection
//! type in Glue. The connection type must exist and be registered before it can be deleted",
//! and its modelled `EntityNotFoundException`; `RegisterConnectionTypeRequest$ConnectionType`:
//! "must be between 1 and 255 characters and must be prefixed with "REST-"") comes from
//! `smithy_query(query="operation",operation="DeleteConnectionType,RegisterConnectionType")`
//! on this crate's Smithy model.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok, ACCOUNT_ID, REGION};

/// The prefix a custom connection type's name must carry
/// (`RegisterConnectionTypeRequest$ConnectionType`).
const PREFIX: &str = "REST-";

/// The wording a read of a name in the CUSTOM namespace that this account holds no
/// registration under answers: the namespace is the account's own registry, so a type it
/// does not hold does not exist.
const DOES_NOT_EXIST: &str = "The connection type does not exist.";

/// The names of connectors the SERVICE ships, from this crate's shipped catalog
/// (`src/state/connection_type_catalog/entries.rs`, the entries `ListConnectionTypes` serves):
/// none of them is a registration of this account, so none is deletable.
const SHIPPED: [&str; 2] = ["JDBC", "SALESFORCE"];

/// The ARN a connection type registered under `name` is addressed by, as served in this
/// harness's Region.
fn arn_of(name: &str) -> String {
    format!("arn:aws:glue:{REGION}:{ACCOUNT_ID}:connectionType/{name}")
}

/// One registration this suite writes: the name it is stored under and the members that vary
/// between rows.
struct Row {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The name the type is registered under, which is the whole address of it.
    connection_type: &'static str,
    /// Whether the registration carries a `Description`.
    described: bool,
    /// The tags the registration assigns.
    tags: &'static [(&'static str, &'static str)],
    /// The entities the REST configuration declares.
    entities: &'static [&'static str],
}

/// A 255-character name — the longest the member admits ("must be between 1 and 255
/// characters") — so one row sits on the published upper bound.
fn longest_name() -> String {
    format!("{PREFIX}{}", "n".repeat(255 - PREFIX.len()))
}

/// The whole registration request for a name, varying only the members a row varies.
fn registration(
    connection_type: &str,
    described: bool,
    tags: &[(&str, &str)],
    entities: &[&str],
) -> Value {
    let entity_configurations: serde_json::Map<String, Value> = entities
        .iter()
        .map(|entity| {
            (
                (*entity).to_string(),
                json!({
                    "SourceConfiguration": {
                        "RequestMethod": "GET",
                        "RequestPath": format!("/v1/{entity}"),
                        "ResponseConfiguration": { "ResultPath": "$.data" },
                    },
                    "Schema": {
                        "id": { "Name": "id", "FieldDataType": "STRING", "IsQueryable": true },
                    },
                }),
            )
        })
        .collect();
    let mut rest_configuration = json!({
        "GlobalSourceConfiguration": {
            "RequestMethod": "GET",
            "RequestPath": "/v1",
            "ResponseConfiguration": { "ResultPath": "$.records" },
        },
        "ValidationEndpointConfiguration": {
            "RequestMethod": "GET",
            "RequestPath": "/v1/ping",
            "ResponseConfiguration": { "ResultPath": "$.status" },
        },
    });
    if !entity_configurations.is_empty() {
        rest_configuration["EntityConfigurations"] = Value::Object(entity_configurations);
    }

    let mut request = json!({
        "ConnectionType": connection_type,
        "IntegrationType": "REST",
        "ConnectionProperties": {
            "Url": {
                "Name": "Instance URL",
                "Required": true,
                "PropertyType": "USER_INPUT",
                "DefaultValue": "https://api.example.test",
            },
        },
        "ConnectorAuthenticationConfiguration": {
            "AuthenticationTypes": ["BASIC"],
            "BasicAuthenticationProperties": {
                "Username": { "Name": "Username", "Required": true, "PropertyType": "USER_INPUT" },
                "Password": { "Name": "Password", "Required": true, "PropertyType": "SECRET" },
            },
        },
        "RestConfiguration": rest_configuration,
    });
    if described {
        request["Description"] = json!(format!("the {connection_type} data source"));
    }
    if !tags.is_empty() {
        request["Tags"] = Value::Object(
            tags.iter()
                .map(|(key, value)| ((*key).to_string(), json!(value)))
                .collect(),
        );
    }
    request
}

/// The request a row registers.
fn request_for(row: &Row) -> Value {
    registration(row.connection_type, row.described, row.tags, row.entities)
}

/// One row per axis the rule generalises over: how the name is spelled (lower case, mixed
/// case, carrying a space the member's pattern admits, one character past the prefix),
/// whether the registration is described, how many entities it declares, and whether it is
/// tagged.
const ROWS: &[Row] = &[
    Row {
        case: "described and tagged, two entities",
        connection_type: "REST-orders-source",
        described: true,
        tags: &[("owner", "data-eng"), ("stage", "test")],
        entities: &["orders", "customers"],
    },
    Row {
        case: "undescribed and untagged, no entity",
        connection_type: "REST-bare",
        described: false,
        tags: &[],
        entities: &[],
    },
    Row {
        case: "mixed case name, one entity",
        connection_type: "REST-Mixed-Case-Source",
        described: true,
        tags: &[("owner", "analytics")],
        entities: &["invoices"],
    },
    Row {
        case: "name carrying a space",
        connection_type: "REST-two words",
        described: false,
        tags: &[("stage", "prod")],
        entities: &["ledger"],
    },
    Row {
        case: "shortest name past the prefix",
        connection_type: "REST-a",
        described: true,
        tags: &[],
        entities: &[],
    },
];

/// Read one connection type's options.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> (u16, Value) {
    call(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// Delete one connection type.
async fn delete(router: &MultiServiceRouter, connection_type: &str) -> (u16, Value) {
    call(
        router,
        "DeleteConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// Assert that a delete of `connection_type` is the modelled miss: 400
/// `EntityNotFoundException` naming the type the request addressed.
async fn assert_miss(router: &MultiServiceRouter, case: &str, connection_type: &str) {
    let (status, body) = delete(router, connection_type).await;
    assert_eq!(
        status, 400,
        "case {case:?} ({connection_type:?}): a name nothing is registered under must be \
         refused, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("EntityNotFoundException"),
        "case {case:?} ({connection_type:?}): expected EntityNotFoundException, got {:?} in \
         {body}",
        error_code(&body)
    );
    let expected = format!("Connection type {connection_type} does not exist");
    assert_eq!(
        error_message(&body),
        expected,
        "case {case:?} ({connection_type:?}): expected Message {expected:?}, got {:?}",
        error_message(&body)
    );
}

/// A delete removes the registration it addresses and nothing else: the deleted name reads
/// as no connection type the service serves, while every registration not yet deleted still
/// reads back as it was registered.
#[tokio::test]
async fn a_delete_removes_only_the_registration_it_addresses() {
    let router = emulator();

    for row in ROWS {
        ok(&router, "RegisterConnectionType", &request_for(row)).await;
    }

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (status, body) = delete(&router, row.connection_type).await;
        assert_eq!(
            status, 200,
            "case {case}: deleting a registered connection type must succeed, got {status} \
             with {body}"
        );

        // The deleted registration is gone: the name reads as a type of the custom namespace
        // this account holds no registration under, which is what a name nothing ever
        // registered reads as.
        let (read_status, read) = describe(&router, row.connection_type).await;
        assert_eq!(
            read_status, 400,
            "case {case}: a deleted connection type must no longer be readable, got \
             {read_status} with {read}"
        );
        assert_eq!(
            error_message(&read),
            DOES_NOT_EXIST,
            "case {case}: expected Message {DOES_NOT_EXIST:?}, got {:?}",
            error_message(&read)
        );

        // The registrations not yet deleted are untouched, each still reporting the REST
        // configuration its own registration stated.
        for later in &ROWS[index + 1..] {
            let (status, read) = describe(&router, later.connection_type).await;
            assert_eq!(
                status, 200,
                "case {case}: deleting {:?} must leave {:?} registered, got {status} with \
                 {read}",
                row.connection_type, later.connection_type
            );
            assert_eq!(
                read["ConnectionType"].as_str(),
                Some(later.connection_type),
                "case {case}: {:?} must still read back under its own name, got {read}",
                later.connection_type
            );
            assert!(
                read.get("RestConfiguration").is_some(),
                "case {case}: {:?} must still carry the REST configuration it was registered \
                 with, got {read}",
                later.connection_type
            );
        }
    }
}

/// The tags a registration carried go with the record: once the type is deleted, its ARN
/// names no resource this endpoint holds, so the tag read of it is refused rather than
/// answering the tags of a type that no longer exists.
#[tokio::test]
async fn a_delete_takes_the_tags_of_the_registration_with_it() {
    let router = emulator();

    for row in ROWS {
        let case = row.case;
        ok(&router, "RegisterConnectionType", &request_for(row)).await;
        let arn = arn_of(row.connection_type);

        let tags = ok(&router, "GetTags", &json!({ "ResourceArn": arn })).await;
        let expected: Value = Value::Object(
            row.tags
                .iter()
                .map(|(key, value)| ((*key).to_string(), json!(value)))
                .collect(),
        );
        assert_eq!(
            tags["Tags"], expected,
            "case {case}: the tags the registration assigned must be read back before the \
             delete, got {tags}"
        );

        let (status, body) = delete(&router, row.connection_type).await;
        assert_eq!(
            status, 200,
            "case {case}: deleting a registered connection type must succeed, got {status} \
             with {body}"
        );

        let (status, body) = call(&router, "GetTags", &json!({ "ResourceArn": arn })).await;
        assert_eq!(
            status, 400,
            "case {case}: the ARN of a deleted connection type names no resource and its tag \
             read must be refused, got {status} with {body}"
        );
        assert!(
            error_code(&body).ends_with("EntityNotFoundException"),
            "case {case}: expected EntityNotFoundException from the tag read, got {:?} in \
             {body}",
            error_code(&body)
        );
        assert!(
            body.get("Tags").is_none(),
            "case {case}: a refused tag read reports no tags, got {body}"
        );
    }
}

/// The name a delete frees may be registered again, and the second registration is the one
/// the name then reads as: the delete removes a record, it does not reserve the name.
#[tokio::test]
async fn a_deleted_name_may_be_registered_again() {
    let router = emulator();
    let longest = longest_name();
    // The longest name the member admits is registered beside the rows, so the round trip is
    // proven on the published upper bound as well as on the ordinary names.
    let names: Vec<String> = ROWS
        .iter()
        .map(|row| row.connection_type.to_string())
        .chain(std::iter::once(longest))
        .collect();

    for name in &names {
        ok(
            &router,
            "RegisterConnectionType",
            &registration(name, true, &[("stage", "first")], &["orders"]),
        )
        .await;
        let (status, body) = delete(&router, name).await;
        assert_eq!(
            status, 200,
            "case {name:?}: deleting a registered connection type must succeed, got {status} \
             with {body}"
        );

        // Nothing holds the name any more, so the SAME name takes a different registration.
        ok(
            &router,
            "RegisterConnectionType",
            &registration(name, false, &[("stage", "second")], &["ledger", "invoices"]),
        )
        .await;
        let read = ok(
            &router,
            "DescribeConnectionType",
            &json!({ "ConnectionType": name }),
        )
        .await;
        assert_eq!(
            read["ConnectionType"].as_str(),
            Some(name.as_str()),
            "case {name:?}: the re-registered type must read back under that name, got {read}"
        );
        assert!(
            read.get("Description").is_none(),
            "case {name:?}: the re-registration stated no description, so the read must \
             report none, got {read}"
        );
        assert_eq!(
            read["RestConfiguration"]["EntityConfigurations"]
                .as_object()
                .map(|entities| entities.len()),
            Some(2),
            "case {name:?}: the read must report the SECOND registration's entities, got \
             {read}"
        );
        let tags = ok(
            &router,
            "GetTags",
            &json!({ "ResourceArn": arn_of(name) }),
        )
        .await;
        assert_eq!(
            tags["Tags"]["stage"].as_str(),
            Some("second"),
            "case {name:?}: the tags of the re-registration must be the ones read back, got \
             {tags}"
        );
    }
}

/// A name this account registered no connection type under is refused, whichever way it
/// resolves to nothing, and the refusal removes nothing.
#[tokio::test]
async fn a_name_no_registration_holds_is_refused_and_removes_nothing() {
    let router = emulator();

    let registered = ROWS[0].connection_type;
    for row in ROWS {
        ok(&router, "RegisterConnectionType", &request_for(row)).await;
    }

    // A name nothing was ever registered under, with and without the prefix a registration
    // must carry, and one that is no connection type of any kind.
    assert_miss(&router, "never registered", "REST-nothing-registered").await;
    assert_miss(&router, "no prefix at all", "orders-source").await;
    assert_miss(&router, "the prefix alone", PREFIX).await;
    // A name that differs from a registered one only in case, or by a suffix: the registered
    // name is the whole address, so neither resolves to it.
    assert_miss(&router, "case differs", "rest-orders-source").await;
    assert_miss(&router, "upper case", "REST-ORDERS-SOURCE").await;
    assert_miss(
        &router,
        "suffix beyond the registered name",
        "REST-orders-source-2",
    )
    .await;
    // The longest name the member admits, registered nowhere.
    let longest = longest_name();
    assert_miss(&router, "longest name, unregistered", &longest).await;

    // A connector the SERVICE ships is no registration of this account, so it cannot be
    // deleted — and it stays readable, since the delete removed nothing.
    for shipped in SHIPPED {
        assert_miss(&router, "a connector the service ships", shipped).await;
        let read = ok(
            &router,
            "DescribeConnectionType",
            &json!({ "ConnectionType": shipped }),
        )
        .await;
        assert_eq!(
            read["ConnectionType"].as_str(),
            Some(shipped),
            "case a connector the service ships ({shipped:?}): a refused delete must leave it \
             readable, got {read}"
        );
    }

    // Every registration is still there: no refusal removed anything.
    for row in ROWS {
        let (status, read) = describe(&router, row.connection_type).await;
        assert_eq!(
            status, 200,
            "case {}: a refused delete must leave every registration in place, got {status} \
             with {read}",
            row.case
        );
    }

    // The SECOND delete of one name is the same miss as a name nothing registered: the first
    // delete removed the only record there was.
    let (status, body) = delete(&router, registered).await;
    assert_eq!(
        status, 200,
        "case already deleted: the first delete must succeed, got {status} with {body}"
    );
    assert_miss(&router, "already deleted", registered).await;
}
