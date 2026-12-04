// SPDX-License-Identifier: CC0-1.0

//! `DescribeConnectionType` across the LIFECYCLE of a custom connection type, and the one
//! wording an absence is stated in.
//!
//! RULE: a read of one resource resolves the name it is given in the namespace that name
//! belongs to, and reports what that namespace holds AT THE TIME OF THE READ — so a record a
//! delete removed is gone from every later read of it, and a name no namespace holds is
//! refused in the one wording of that one condition.
//!
//! For connection types there are two namespaces: the connectors the SERVICE ships — the
//! values of the modelled `ConnectionType` enum, described the same for every caller — and
//! the CUSTOM types this ACCOUNT registered, whose names must carry the `REST-` prefix
//! (`RegisterConnectionTypeRequest$ConnectionType`: "must be prefixed with "REST-" to
//! indicate it is a REST-based connector", from
//! `smithy_query(query="operation", operation="RegisterConnectionType")`). Which namespace a
//! name is in decides only WHERE it is resolved: a custom name this account holds no
//! registration under and any other name the shipped catalogue has no entry for are alike
//! refused with the operation's modelled `InvalidInputException` at HTTP 400 and the same
//! sentence, which names nothing of the request.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rows differ along what the rule generalises over: which namespace the name is in, how
//! the name is spelled (its case, its length, its suffix against a registered one), whether
//! the registration ever existed, was deleted, or was registered again after a delete, and
//! how many registrations the store holds beside it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok};

/// The prefix a name in the CUSTOM namespace carries.
///
/// Shared with `crate::connection_type_absent_refusal`, which reads the same two namespaces,
/// so the two suites cannot drift apart over what the custom namespace is.
pub(crate) const PREFIX: &str = "REST-";

/// The wording a name the service holds no connection type under is refused with, whichever
/// namespace that name is in. Shared with `crate::connection_type_absent_refusal`.
pub(crate) const DOES_NOT_EXIST: &str = "The connection type does not exist.";

/// A connector the SERVICE ships, from the modelled `ConnectionType` enum: no registration of
/// this account, so a delete cannot remove it and a read of it is always answered. Shared
/// with `crate::connection_type_absent_refusal`.
pub(crate) const SHIPPED: &str = "SALESFORCE";

/// The whole `RegisterConnectionType` request for one name — only the name varies between the
/// rows, so what a row asserts is about the name alone.
///
/// Shared with `crate::connection_type_absent_refusal`: one registration request for every
/// suite that needs a custom type to exist.
pub(crate) fn registration(connection_type: &str) -> Value {
    json!({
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
        "RestConfiguration": {
            "GlobalSourceConfiguration": {
                "RequestMethod": "GET",
                "RequestPath": "/v1",
                "ResponseConfiguration": { "ResultPath": "$.records" },
            },
        },
    })
}

/// Read one connection type's options. Shared with
/// `crate::connection_type_absent_refusal`, so both suites read it the same way.
pub(crate) async fn describe(
    router: &MultiServiceRouter,
    connection_type: &str,
) -> (u16, Value) {
    call(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// Assert that a read of `connection_type` is refused with `expected` as its whole `Message`.
///
/// Shared with `crate::connection_type_absent_refusal`: one reading of the refusal — the
/// status, the error class, the whole message and that the message names nothing of the
/// request — for every suite that asserts an absent connection type.
pub(crate) async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    connection_type: &str,
    expected: &str,
) {
    let (status, body) = describe(router, connection_type).await;
    assert_eq!(
        status, 400,
        "case {case:?} ({connection_type:?}): expected 400, got {status} with {body}"
    );
    assert!(
        error_code(&body).ends_with("InvalidInputException"),
        "case {case:?} ({connection_type:?}): expected InvalidInputException, got {body}"
    );
    assert_eq!(
        error_message(&body),
        expected,
        "case {case:?} ({connection_type:?}): expected Message {expected:?}, got {:?}",
        error_message(&body)
    );
    assert!(
        !error_message(&body).contains(connection_type),
        "case {case:?} ({connection_type:?}): the refusal names nothing of the request, got \
         {:?}",
        error_message(&body)
    );
}

/// Assert that a read of `connection_type` is answered and reports that name. Shared with
/// `crate::connection_type_absent_refusal`.
pub(crate) async fn assert_described(
    router: &MultiServiceRouter,
    case: &str,
    connection_type: &str,
) -> Value {
    let read = ok(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await;
    assert_eq!(
        read["ConnectionType"].as_str(),
        Some(connection_type),
        "case {case:?}: a described type reports its own name, got {read}"
    );
    read
}

/// The registration lifecycle, read through `DescribeConnectionType` at every step: a custom
/// name is refused before it is registered, answered while it is, refused again once it is
/// deleted, and answered again once it is registered anew — and the refusal is the service's
/// one absence sentence every time.
///
/// The rows differ along the spelling and the length of the name (the shortest a name can be
/// past the prefix, one carrying digits and separators, and one at the member's documented
/// 255-character ceiling) and along how many registrations the store holds beside it.
#[tokio::test]
async fn a_custom_connection_type_is_readable_exactly_while_it_is_registered() {
    let router = emulator();

    // The longest name the member admits ("must be between 1 and 255 characters"), so one row
    // sits on the published upper bound.
    let longest = format!("{PREFIX}{}", "n".repeat(255 - PREFIX.len()));
    // (case, the name registered)
    let rows: Vec<(&str, String)> = vec![
        ("the shortest name past the prefix", format!("{PREFIX}a")),
        (
            "a name carrying digits and separators",
            format!("{PREFIX}orders-api_v2"),
        ),
        ("at the 255 ceiling", longest),
    ];

    for (case, name) in &rows {
        // Before the registration: the custom namespace holds nothing under the name.
        assert_refused(&router, case, name, DOES_NOT_EXIST).await;

        ok(&router, "RegisterConnectionType", &registration(name)).await;
        let read = assert_described(&router, case, name).await;
        assert!(
            read.get("RestConfiguration").is_some(),
            "case {case:?}: a registered type reports the REST configuration it was \
             registered with, got {read}"
        );

        // After the delete: the same name is back to holding nothing, so a client can
        // confirm the deregistration took effect.
        ok(
            &router,
            "DeleteConnectionType",
            &json!({ "ConnectionType": name }),
        )
        .await;
        assert_refused(&router, case, name, DOES_NOT_EXIST).await;
        // Reading it again changes nothing: the same refusal, twice.
        assert_refused(&router, case, name, DOES_NOT_EXIST).await;

        // The name is free again, and a registration under it is readable again — so the
        // refusal above was about the record and not about the name.
        ok(&router, "RegisterConnectionType", &registration(name)).await;
        assert_described(&router, case, name).await;
    }

    // Every row's registration is readable at the end, so no row's delete removed another's.
    for (case, name) in &rows {
        assert_described(&router, case, name).await;
    }
}

/// The wording an absence is stated in is the service's one sentence, whichever namespace the
/// name is in: a custom name this account holds no registration under and a name outside that
/// namespace the shipped catalogue has no entry for are refused alike — and a connector the
/// service ships is answered whatever this account registered or deleted.
///
/// The rows differ along which namespace the name is in and how it is spelled: a custom name
/// nothing registered, one deleted, one differing from a registered one only in its suffix,
/// the prefix on its own, a lowercase spelling of the prefix (which is outside the custom
/// namespace, the prefix being the uppercase one the member documents), an unknown name, and
/// the lowercase spelling of a shipped connector.
#[tokio::test]
async fn an_absence_is_worded_the_same_whichever_namespace_the_name_is_in() {
    let router = emulator();

    let registered = format!("{PREFIX}held");
    let deleted = format!("{PREFIX}removed");
    ok(&router, "RegisterConnectionType", &registration(&registered)).await;
    ok(&router, "RegisterConnectionType", &registration(&deleted)).await;
    ok(
        &router,
        "DeleteConnectionType",
        &json!({ "ConnectionType": &deleted }),
    )
    .await;

    // (case, the name read, the wording the absence is stated in)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "a custom name nothing registered",
            format!("{PREFIX}never-registered"),
            DOES_NOT_EXIST,
        ),
        ("a custom name that was deleted", deleted.clone(), DOES_NOT_EXIST),
        (
            "a custom name differing from a registered one only in its suffix",
            format!("{registered}-2"),
            DOES_NOT_EXIST,
        ),
        (
            "a custom name differing from a registered one only in case",
            registered.to_uppercase(),
            DOES_NOT_EXIST,
        ),
        ("the prefix on its own", PREFIX.to_string(), DOES_NOT_EXIST),
        (
            "the prefix spelled in lowercase, which is outside the custom namespace",
            "rest-held".to_string(),
            DOES_NOT_EXIST,
        ),
        (
            "a name no namespace holds",
            "NOT_A_CONNECTION_TYPE".to_string(),
            DOES_NOT_EXIST,
        ),
        (
            "a shipped connector's name in lowercase",
            SHIPPED.to_lowercase(),
            DOES_NOT_EXIST,
        ),
    ];

    for (case, name, expected) in &rows {
        assert_refused(&router, case, name, expected).await;
    }

    // The registration still there is readable, and so is the connector the service ships:
    // the refusals above are about the names asked for.
    assert_described(&router, "the registration still held", &registered).await;
    assert_described(&router, "a connector the service ships", SHIPPED).await;
}
