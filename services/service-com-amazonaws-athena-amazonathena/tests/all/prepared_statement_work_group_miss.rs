// SPDX-License-Identifier: CC0-1.0

//! Which of Athena's two 400 classes the prepared-statement slice answers a missing
//! WORKGROUP with, as opposed to a missing STATEMENT inside a workgroup the account holds.
//!
//! The rule under test: a request naming a workgroup this account holds none under is
//! refused as `InvalidRequestException` (HTTP 400) under the code for a refusal the request
//! itself caused, carrying the one fixed sentence `WorkGroup is not found.` — whichever
//! operation of this slice was asked, and whatever name it carried. A statement name a
//! workgroup the account DOES hold carries no statement under is a different refusal, the
//! modelled `ResourceNotFoundException`, so a client branching on the error code can tell
//! "no such workgroup" from "no such statement".
//!
//! The rule is asserted over a TABLE whose rows differ along what it generalises over: the
//! operation refused — every prepared-statement operation that resolves a `WorkGroup`,
//! reading, writing, removing, listing and batching — and the NAME the request carried: its
//! length, from the shortest the modelled `WorkGroupName` admits to the longest, the
//! character classes its pattern admits, and names standing in a relation to one the account
//! really holds. The sentence being byte-identical across every row is what pins the absence
//! of any interpolation.
//!
//! Every call goes over this service's own `restJson1` wire through the same router the
//! emulator boots, so each assertion is about what an SDK client observes.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    no_prepared_statement_with_name, prepared_statement_does_not_exist,
    prepared_statement_not_found, ERROR_CODE_INVALID_INPUT,
};

use crate::harness::{assert_refusal, call, create_work_group, error_code, message, router};

/// The sentence a workgroup miss is refused with, written out HERE rather than read off the
/// service's own constant: what this suite pins is the TEXT a client compares, so a change of
/// that constant has to fail this suite rather than travel through it.
const WORK_GROUP_IS_NOT_FOUND: &str = "WorkGroup is not found.";

/// The wire error code the modelled miss of a STATEMENT travels under.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// A workgroup this account really holds, so the rows naming a variant of it refuse a name
/// that is genuinely absent rather than one that was never near a held workgroup.
const HELD_WORK_GROUP: &str = "statement-miss-held-wg";

/// A statement that workgroup really holds, so a row naming it is refused for the WORKGROUP
/// it asked about rather than for a statement that never existed anywhere.
const HELD_STATEMENT: &str = "held_statement";

/// One operation driven against a workgroup name, as the table below drives it.
struct Refused {
    /// The operation refused.
    operation: &'static str,
    /// Its request, built around the workgroup name the row asks about.
    request: fn(&str) -> Value,
}

/// Every prepared-statement operation that resolves a `WorkGroup`, with the request each one
/// takes around that workgroup.
fn operations() -> Vec<Refused> {
    vec![
        Refused {
            operation: "GetPreparedStatement",
            request: |name| json!({ "WorkGroup": name, "StatementName": HELD_STATEMENT }),
        },
        Refused {
            operation: "CreatePreparedStatement",
            request: |name| {
                json!({
                    "WorkGroup": name,
                    "StatementName": HELD_STATEMENT,
                    "QueryStatement": "SELECT 1",
                })
            },
        },
        Refused {
            operation: "UpdatePreparedStatement",
            request: |name| {
                json!({
                    "WorkGroup": name,
                    "StatementName": HELD_STATEMENT,
                    "QueryStatement": "SELECT 2",
                })
            },
        },
        Refused {
            operation: "DeletePreparedStatement",
            request: |name| json!({ "WorkGroup": name, "StatementName": HELD_STATEMENT }),
        },
        Refused {
            operation: "ListPreparedStatements",
            request: |name| json!({ "WorkGroup": name }),
        },
        Refused {
            operation: "BatchGetPreparedStatement",
            request: |name| {
                json!({
                    "WorkGroup": name,
                    "PreparedStatementNames": [HELD_STATEMENT],
                })
            },
        },
    ]
}

/// The workgroup names the table asks about. Every one satisfies the modelled
/// `WorkGroupName` (smithy_query(query="shape",shape="WorkGroupName"): pattern
/// `^[a-zA-Z0-9._-]{1,128}$`), so each reaches the handler rather than input validation.
fn absent_names() -> Vec<(&'static str, String)> {
    vec![
        ("a name nothing created", "never-created".to_string()),
        ("the shortest name the model admits", "w".to_string()),
        ("the longest name the model admits", "w".repeat(128)),
        (
            "the held workgroup's name in another case",
            HELD_WORK_GROUP.to_uppercase(),
        ),
        (
            "a prefix of the held workgroup's name",
            HELD_WORK_GROUP[..10].to_string(),
        ),
        (
            "every character class the name pattern admits",
            "Wg.0_statements-9".to_string(),
        ),
        ("digits alone", "0123456789".to_string()),
    ]
}

/// A workgroup holding one statement, so both halves of the rule have something to resolve
/// against.
async fn held() -> smithy_server_runtime::MultiServiceRouter {
    let router = router();
    create_work_group(&router, HELD_WORK_GROUP).await;
    let (status, created) = call(
        &router,
        "CreatePreparedStatement",
        &json!({
            "WorkGroup": HELD_WORK_GROUP,
            "StatementName": HELD_STATEMENT,
            "QueryStatement": "SELECT 1",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the statement must be created, got {status} with {created:?}"
    );
    router
}

/// Every prepared-statement operation refuses a workgroup this account holds none under as an
/// invalid request, with the one fixed sentence, whatever name the request carried.
#[tokio::test]
async fn a_workgroup_miss_in_the_prepared_statement_slice_is_an_invalid_request() {
    let router = held().await;

    for (naming, name) in &absent_names() {
        for refused_call in &operations() {
            let operation = refused_call.operation;
            let case = format!("{operation} with {naming} ({name:?})");
            let (status, refused) = call(&router, operation, &(refused_call.request)(name)).await;
            assert_refusal(
                &case,
                status,
                &refused,
                ERROR_CODE_INVALID_INPUT,
                WORK_GROUP_IS_NOT_FOUND,
            );
        }
    }

    // Every call above refused, so none of them wrote anything: the held statement is still
    // readable, unchanged, in the workgroup that holds it.
    let (status, read) = call(
        &router,
        "GetPreparedStatement",
        &json!({ "WorkGroup": HELD_WORK_GROUP, "StatementName": HELD_STATEMENT }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the held statement must still be readable, got {status} with {read:?}"
    );
    assert_eq!(
        (
            read["PreparedStatement"]["StatementName"].as_str(),
            read["PreparedStatement"]["QueryStatement"].as_str(),
            read["PreparedStatement"]["WorkGroupName"].as_str(),
        ),
        (
            Some(HELD_STATEMENT),
            Some("SELECT 1"),
            Some(HELD_WORK_GROUP)
        ),
        "the refused calls must leave the statement as it was, got {read:?}"
    );
}

/// The other half of the rule: inside a workgroup the account DOES hold, a statement name it
/// carries nothing under is the modelled `ResourceNotFoundException` — a different class from
/// the workgroup miss above, so the two are distinguishable by error code alone.
#[tokio::test]
async fn a_statement_miss_inside_a_held_workgroup_stays_a_resource_not_found() {
    let router = held().await;

    // (the case, the operation, the request, the sentence that operation words the miss with)
    let absent = "never_created";
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a read of a name the held workgroup carries nothing under",
            "GetPreparedStatement",
            json!({ "WorkGroup": HELD_WORK_GROUP, "StatementName": absent }),
            no_prepared_statement_with_name(absent, HELD_WORK_GROUP),
        ),
        (
            "a read of the held name in another case",
            "GetPreparedStatement",
            json!({ "WorkGroup": HELD_WORK_GROUP, "StatementName": HELD_STATEMENT.to_uppercase() }),
            no_prepared_statement_with_name(&HELD_STATEMENT.to_uppercase(), HELD_WORK_GROUP),
        ),
        (
            "an update of a name the held workgroup carries nothing under",
            "UpdatePreparedStatement",
            json!({
                "WorkGroup": HELD_WORK_GROUP,
                "StatementName": absent,
                "QueryStatement": "SELECT 2",
            }),
            prepared_statement_does_not_exist(absent, HELD_WORK_GROUP),
        ),
        (
            "a delete of a name the held workgroup carries nothing under",
            "DeletePreparedStatement",
            json!({ "WorkGroup": HELD_WORK_GROUP, "StatementName": absent }),
            prepared_statement_not_found(absent, HELD_WORK_GROUP),
        ),
    ];

    for (case, operation, request, expected_message) in rows {
        let (status, refused) = call(&router, operation, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            RESOURCE_NOT_FOUND,
            "case {case:?}: expected {RESOURCE_NOT_FOUND}, got {refused:?}"
        );
        assert_eq!(
            message(&refused),
            expected_message,
            "case {case:?}: expected the message {expected_message:?}, got {:?}",
            message(&refused)
        );
    }
}
