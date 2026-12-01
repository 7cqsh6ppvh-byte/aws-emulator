// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the member an ENTITY read cannot be served without: what a Glue
//! `ListEntities` request that carries NO VALUE for the connection it reads the entities of
//! is refused with.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rule under test: the connection name is a member the layer in FRONT of the service
//! requires, even though the model marks it optional
//! (`smithy_query(query="operation",operation="ListEntities")` — `ConnectionName`, target
//! `NameString`, no `@required`), so a request carrying no value for it is refused by that
//! layer before the read is served: HTTP 400 with the error class that layer answers under,
//! `ValidationException`, whose lowercase `message` carries AWS's validation report — one
//! clause per member the request left out, counted by the envelope, each reading `Value null
//! at '<member>' failed to satisfy constraint: Member must not be null` at the member the
//! ADDRESSED RESOURCE spells (the connection's own `name`), and not the operation's own
//! `InvalidInputException`, the class the service answers a value it judged itself in.
//!
//! The rows differ along what the rule generalises over: HOW the request supplies no value
//! (the member absent from a body carrying nothing else, or from one carrying only other
//! members), WHICH other members it does carry (the catalog, the parent entity, a
//! continuation token, the data store API version, all of them at once), and whether those
//! other members would themselves have been refused — the front-end layer answers before any
//! of them is read.
//!
//! The expected report is written out here as a literal rather than read from the service's
//! own helpers, so this suite pins the wording instead of restating it.

use serde_json::{json, Value};

use crate::wire::{call, constraint_message, emulator, error_code, ok, ACCOUNT_ID};

/// The report AWS's front-end validation answers a request that left out ONE member with:
/// the counting envelope over the one clause naming the member the value was missing for.
///
/// Written out, fixed text and all: the count is one per omitted member, and the member path
/// is the connection's own `name` — the member of the resource the read addresses, not the
/// `ConnectionName` the wire carries it in.
const NO_CONNECTION_NAME_REPORT: &str = "1 validation error detected: Value null at 'name' \
                                         failed to satisfy constraint: Member must not be null";

/// The connection type whose data source this emulator serves itself, for the request that
/// DOES carry a connection name.
const DYNAMODB: &str = "DYNAMODB";

/// Every way a `ListEntities` request can carry no value for the connection it reads.
fn requests_carrying_no_connection_name() -> Vec<(&'static str, Value)> {
    vec![
        ("an empty body", json!({})),
        (
            "only the catalog the connection would live in",
            json!({ "CatalogId": ACCOUNT_ID }),
        ),
        (
            "only the parent entity whose children were asked for",
            json!({ "ParentEntityName": "orders" }),
        ),
        (
            "only a continuation token",
            json!({ "NextToken": "cGFnZS0x" }),
        ),
        (
            "only the data store API version",
            json!({ "DataStoreApiVersion": "1.0" }),
        ),
        (
            "every other member of the request at once",
            json!({
                "CatalogId": ACCOUNT_ID,
                "ParentEntityName": "orders",
                "NextToken": "cGFnZS0x",
                "DataStoreApiVersion": "1.0",
            }),
        ),
        (
            "a catalog this account holds none of, with the member still absent",
            json!({ "CatalogId": format!("{ACCOUNT_ID}:never-created") }),
        ),
        (
            "another account's catalog, with the member still absent",
            json!({ "CatalogId": "210987654321" }),
        ),
    ]
}

/// The rule: whichever way a request carries no value for the connection, it earns the
/// front-end layer's validation report — the same status, the same class and the same text —
/// and never the operation's own `InvalidInputException` sentence.
#[tokio::test]
async fn no_value_for_the_connection_is_the_front_ends_validation_report() {
    let router = emulator();

    for (case, request) in requests_carrying_no_connection_name() {
        let (status, refused) = call(&router, "ListEntities", &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a request carrying no connection name is refused with 400, got \
             {status} with {refused}"
        );
        assert!(
            error_code(&refused).ends_with("ValidationException"),
            "case {case:?}: expected the front-end ValidationException, got {:?} in {refused}",
            error_code(&refused)
        );
        assert_eq!(
            constraint_message(&refused),
            NO_CONNECTION_NAME_REPORT,
            "case {case:?}: expected {NO_CONNECTION_NAME_REPORT:?}, got {refused}"
        );
        // The modelled `Message` member is the one a Glue error class states a sentence of
        // the service's own in; this refusal is the other layer's, so it carries none.
        assert!(
            refused.get("Message").is_none(),
            "case {case:?}: the front-end report carries no modelled Message, got {refused}"
        );
    }
}

/// The other side of the rule: a connection name that IS supplied, however it misses, reaches
/// the operation's own behaviour — so the report above is a decision about a member supplied
/// no value and not a blanket refusal of the operation.
#[tokio::test]
async fn a_connection_name_that_is_supplied_reaches_the_operations_own_behaviour() {
    let router = emulator();

    // A name no connection was created under is the connection read's own miss, in the
    // operation's modelled class.
    let (status, refused) = call(
        &router,
        "ListEntities",
        &json!({ "ConnectionName": "never-created" }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a name nothing created must miss, got {status} with {refused}"
    );
    assert!(
        error_code(&refused).ends_with("EntityNotFoundException"),
        "expected the connection read's own miss, got {:?} in {refused}",
        error_code(&refused)
    );
    assert_eq!(
        refused.get("Message").and_then(Value::as_str),
        Some(
            format!("Connection with name never-created in account {ACCOUNT_ID} is not found")
                .as_str()
        ),
        "expected the connection miss sentence, got {refused}"
    );
    assert!(
        refused.get("message").is_none(),
        "the service's own miss carries no front-end report, got {refused}"
    );

    // A connection that IS stored is reached through its own source rather than refused for
    // the member — which source answers what is [`crate::connection_entity_listing`]'s
    // subject, so all that is asserted here is that this layer let the read through.
    ok(
        &router,
        "CreateConnection",
        &json!({
            "ConnectionInput": {
                "Name": "store",
                "ConnectionType": DYNAMODB,
                "ConnectionProperties": {},
            },
        }),
    )
    .await;
    let (_, answered) = call(
        &router,
        "ListEntities",
        &json!({ "ConnectionName": "store" }),
    )
    .await;
    assert_ne!(
        constraint_message(&answered),
        NO_CONNECTION_NAME_REPORT,
        "a stored connection must get past the member check, got {answered}"
    );
    assert!(
        !error_code(&answered).ends_with("ValidationException"),
        "a stored connection must get past the member check, got {:?} in {answered}",
        error_code(&answered)
    );
}

/// The class boundary: a connection name supplied EMPTY is a value, not none, so the clause
/// that fires is the member's own length requirement rather than the null one — the same
/// envelope and the same error class, a different requirement.
#[tokio::test]
async fn an_empty_connection_name_states_its_length_requirement_instead() {
    let router = emulator();

    let (status, refused) = call(&router, "ListEntities", &json!({ "ConnectionName": "" })).await;
    assert_eq!(
        status, 400,
        "an empty connection name is refused, got {status} with {refused}"
    );
    assert!(
        error_code(&refused).ends_with("ValidationException"),
        "expected the validation class, got {:?} in {refused}",
        error_code(&refused)
    );
    let stated = constraint_message(&refused);
    assert!(
        stated.starts_with("1 validation error detected: Value '' at '"),
        "an empty value is quoted as the value it is, got {stated:?}"
    );
    // `NameString` is modelled `length 1..255`, so the requirement an empty value breaks is
    // the minimum — never "Member must not be null", which is the report for NO value.
    assert!(
        stated.ends_with("failed to satisfy constraint: Member must have length greater than or \
                          equal to 1"),
        "an empty value breaks the modelled minimum, got {stated:?}"
    );
}
