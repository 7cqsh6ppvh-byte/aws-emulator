// SPDX-License-Identifier: CC0-1.0

//! How the `functionId` an operation ADDRESSES a function by is answered when it is outside
//! the form its target shape declares, end to end over the restJson1 wire.
//!
//! One rule is asserted here, over a table rather than over the one request that filed the
//! issue: the VOICE a malformed id is answered in is a property of the OPERATION carrying
//! it, and each operation's is the one its own recording shows.
//!
//! * `GetFunction` and `UpdateFunction` state AppSync's own sentence for a malformed
//!   identifier — `BadRequestException` at HTTP 400, "The Function Id is invalid. Please
//!   refer to the documentation for more details." — which echoes neither the submitted id
//!   nor the expression it broke. `ValidationException` is no operation's modelled error on
//!   this service (`smithy_query(query="operation", operation="GetFunction")`), and the
//!   framework's generic constraint report would both name it and quote the rejected value
//!   back.
//! * `DeleteFunction` RESOLVES the id instead: no id a create ever minted sits outside
//!   `ResourceName`'s form — `@pattern` `^[_A-Za-z][_0-9A-Za-z]*$`, `@length` 1..65536
//!   (`smithy_query(query="shape", shape="ResourceName")`) — so a value outside it matches no
//!   stored function, and the answer is the absent function it found: `NotFoundException` at
//!   HTTP 404 with "Function not found.", the same answer an id of the declared form the API
//!   holds no function under gets.
//!
//! The rows differ along the OPERATION that addresses a function
//! (`smithy_query(query="operation", operation="GetFunction,UpdateFunction,DeleteFunction")`
//! — the three that carry `functionId` as a constrained `ResourceName` label) and along WHICH
//! character outside the expression the id carries and WHERE it sits. The other half of the
//! rule is asserted too: an id INSIDE the declared form is resolved on every one of them —
//! it reads back the function it names, and names nothing when the API holds no such
//! function — so the refusal is about the FORM of the id and not about the lookup. Either
//! way the function the call did not name survives.
//!
//! The `@length` ceiling is not reachable over the wire (a request line cannot carry a
//! label of 65,537 characters), so the clause that states it is asserted on the refusal
//! itself, in `src/service.rs`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::error_contract::{call, create_api, router, Answer};

/// AppSync's own modelled error for a request that is not well formed, and its status
/// (`smithy_query(query="shape", shape="BadRequestException")`, `@httpError` 400).
const BAD_REQUEST: &str = "BadRequestException";
const BAD_REQUEST_STATUS: u16 = 400;

/// The status and error shape an absent function takes
/// (`smithy_query(query="operation", operation="DeleteFunction")` — `NotFoundException`,
/// `@httpError` 404).
const NOT_FOUND: &str = "NotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The error code the framework would name a constraint refusal with — a shape no
/// operation of this service models, which is why no answer below may carry it.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The sentence the service refuses a malformed function id with, where it refuses the form
/// at all.
const INVALID_FUNCTION_ID: &str =
    "The Function Id is invalid. Please refer to the documentation for more details.";

/// The sentence the DELETE states for the function it could not find.
const FUNCTION_NOT_FOUND: &str = "Function not found.";

/// `ResourceName`'s modelled expression, which no answer below may publish.
const RESOURCE_NAME_PATTERN: &str = r"^[_A-Za-z][_0-9A-Za-z]*$";

/// One GraphQL API, one data source under it, and one function on that data source.
async fn fixture(router: &MultiServiceRouter, name: &str) -> (String, String, String) {
    let api_id = create_api(router, name).await;
    let data_source = "orders".to_string();
    let created = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": data_source, "type": "NONE"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case seed the data source: expected 200, got {created:?}"
    );
    let function = call(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(function_body("resolve_orders", &data_source)),
    )
    .await;
    assert_eq!(
        function.status, 200,
        "case seed the function: expected 200, got {function:?}"
    );
    let function_id = function.body["functionConfiguration"]["functionId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (api_id, data_source, function_id)
}

/// An `UpdateFunction` body naming `name` and `data_source`: well formed throughout, so
/// the only thing an answer below can be about is the id in the path.
fn function_body(name: &str, data_source: &str) -> Value {
    json!({
        "name": name,
        "dataSourceName": data_source,
        "functionVersion": "2018-05-29",
    })
}

/// The three operations that address a function by its id, each as the request that
/// carries `function_id` in its path.
async fn address_function(
    router: &MultiServiceRouter,
    operation: &str,
    api_id: &str,
    function_id: &str,
    data_source: &str,
) -> Answer {
    let path = format!("/v1/apis/{api_id}/functions/{function_id}");
    match operation {
        "GetFunction" => call(router, "GET", &path, None).await,
        "DeleteFunction" => call(router, "DELETE", &path, None).await,
        "UpdateFunction" => {
            call(
                router,
                "POST",
                &path,
                Some(function_body("resolve_orders", data_source)),
            )
            .await
        }
        other => panic!("case {other:?}: not an operation that addresses a function"),
    }
}

/// The operations that state the service's own sentence for a malformed id, in the order the
/// model declares their routes.
const REFUSING_OPERATIONS: &[&str] = &["GetFunction", "UpdateFunction"];

/// Every operation that addresses a function by its id.
const ADDRESSING_OPERATIONS: &[&str] = &["GetFunction", "UpdateFunction", "DeleteFunction"];

/// The ids OUTSIDE the form `ResourceName` declares: each class of character the
/// expression does not admit, at each position it can sit. Every one is a value a client
/// can put in a request line, which is what makes the answer reachable.
const MALFORMED_IDS: &[(&str, &str)] = &[
    ("a leading digit", "1dfnmbaqz5fvdjkrxoth6qjuxe"),
    ("digits only", "0123456789"),
    ("a hyphen inside the id", "dfnmbaqz-5fvdjkrxoth6qjuxe"),
    ("a dot", "dfnmbaqz.5fvdjkrxoth6qjuxe"),
    ("a tilde", "dfnmbaqz~5fvdjkrxoth6qjuxe"),
    ("an at sign", "dfnmbaqz@5fvdjkrxoth6qjuxe"),
    ("a percent-encoded space", "dfnmbaqz%205fvdjkrxoth6qjuxe"),
    ("a leading plus, where a leading underscore is admitted", "+private"),
];

/// RULE: on the operations that refuse the FORM, a malformed function id is the service's own
/// `BadRequestException` stating that identifier as invalid, and the call writes nothing.
#[tokio::test]
async fn a_malformed_function_id_states_the_identifier_under_the_services_own_code() {
    let router = router();
    let (api_id, data_source, function_id) = fixture(&router, "Api_function_id_form").await;
    let stored = call(
        &router,
        "GET",
        &format!("/v1/apis/{api_id}/functions/{function_id}"),
        None,
    )
    .await;

    for &(class, malformed) in MALFORMED_IDS {
        for operation in REFUSING_OPERATIONS {
            let case = format!("{operation} with {class}");
            let answer =
                address_function(&router, operation, &api_id, malformed, &data_source).await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (BAD_REQUEST_STATUS, BAD_REQUEST),
                "case {case:?}: expected {BAD_REQUEST_STATUS} {BAD_REQUEST}, got {answer:?}"
            );
            assert_ne!(
                answer.error_type, VALIDATION_EXCEPTION,
                "case {case:?}: expected a code this operation models, got {answer:?}"
            );
            assert_eq!(
                answer.message, INVALID_FUNCTION_ID,
                "case {case:?}: expected the service's sentence, got {answer:?}"
            );
            assert!(
                !answer.message.contains("validation error")
                    && !answer.message.contains("constraint")
                    && !answer.message.contains(RESOURCE_NAME_PATTERN),
                "case {case:?}: expected no constraint report, got {answer:?}"
            );
            assert!(
                !answer.message.contains(malformed),
                "case {case:?}: expected nothing of the submitted id quoted, got {answer:?}"
            );
        }

        // Neither refusal touched the stored function.
        let after = call(
            &router,
            "GET",
            &format!("/v1/apis/{api_id}/functions/{function_id}"),
            None,
        )
        .await;
        assert_eq!(
            after.body["functionConfiguration"], stored.body["functionConfiguration"],
            "case {class:?}: a refused call leaves the function as it was, expected {:?}, \
             got {after:?}",
            stored.body["functionConfiguration"]
        );
    }
}

/// RULE, the DELETE's half: the id is RESOLVED there, so a malformed one answers the absent
/// function — the same answer an id of the declared form the API holds no function under
/// gets — and the function the call did not name survives.
#[tokio::test]
async fn a_malformed_function_id_names_the_absent_function_on_the_delete() {
    let router = router();
    let (api_id, data_source, function_id) = fixture(&router, "Api_function_id_delete").await;

    let mut rows: Vec<(&str, &str)> = MALFORMED_IDS.to_vec();
    rows.push(("an id of the declared form the API does not hold", "fabsentid"));

    for (class, addressed) in &rows {
        let answer =
            address_function(&router, "DeleteFunction", &api_id, addressed, &data_source).await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (NOT_FOUND_STATUS, NOT_FOUND, FUNCTION_NOT_FOUND),
            "case \"DeleteFunction with {class}\": expected {NOT_FOUND_STATUS} {NOT_FOUND} \
             {FUNCTION_NOT_FOUND:?}, got {answer:?}"
        );
        assert_ne!(
            answer.message, INVALID_FUNCTION_ID,
            "case \"DeleteFunction with {class}\": expected the absence rather than a refusal \
             of the form, got {answer:?}"
        );
    }

    // The function the calls did not name is still there, and still deletable by its own id.
    let deleted = address_function(
        &router,
        "DeleteFunction",
        &api_id,
        &function_id,
        &data_source,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case \"the id the create minted\": expected the delete to be served, got {deleted:?}"
    );
}

/// RULE's other half: an id INSIDE the declared form is RESOLVED on every operation — the
/// minted id reads the function back, and an id of that form the API does not hold is a
/// not-found rather than the malformed-id refusal.
#[tokio::test]
async fn a_function_id_inside_the_declared_form_is_resolved() {
    let router = router();
    let (api_id, data_source, function_id) = fixture(&router, "Api_function_id_served").await;

    let read = call(
        &router,
        "GET",
        &format!("/v1/apis/{api_id}/functions/{function_id}"),
        None,
    )
    .await;
    assert_eq!(
        read.body["functionConfiguration"]["functionId"],
        json!(function_id),
        "case \"the id the create minted\": expected the function back, got {read:?}"
    );

    // Ids of the declared form that this API holds no function under: a letter start, an
    // underscore start, digits after the first character, one character — the classes the
    // expression admits.
    for (class, absent) in [
        ("a letter start", "fabsentfunctionid"),
        ("an underscore start", "_absent_function_id"),
        ("digits after the first character", "f0123456789"),
        ("one character, the shortest the bound admits", "f"),
    ] {
        for operation in ADDRESSING_OPERATIONS {
            let case = format!("{operation} with {class}");
            let answer = address_function(&router, operation, &api_id, absent, &data_source).await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (NOT_FOUND_STATUS, NOT_FOUND),
                "case {case:?}: expected {NOT_FOUND_STATUS} {NOT_FOUND}, got {answer:?}"
            );
            assert_ne!(
                answer.message, INVALID_FUNCTION_ID,
                "case {case:?}: expected the absence rather than the form refusal, got \
                 {answer:?}"
            );
        }
    }
}
