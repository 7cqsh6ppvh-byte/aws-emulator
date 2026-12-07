// SPDX-License-Identifier: CC0-1.0

//! WHICH clause of a two-clause constraint refusal comes first, asserted as a property of the
//! SHAPE the refused member targets.
//!
//! The rule, one level above the recorded cases (a `CreateAlias` whose empty `Name`, an
//! `AddLayerVersionPermission` whose over-long `Action`, a `DeleteFunctionUrlConfig` whose
//! empty `Qualifier` and a `ListAliases` whose empty `FunctionVersion` each broke a bound AND
//! a `@pattern` at once):
//!
//! > A value that breaks both its member's `@length` bound and its member's `@pattern` earns
//! > TWO clauses of one `ValidationException` envelope, and their order is the order this
//! > service's validator evaluates that member's SHAPE in: for most shapes of the model the
//! > BOUND clause first, and for `Alias`, `FunctionUrlQualifier`,
//! > `VersionWithLatestPublished` and `LayerPermissionAllowedAction` the GRAMMAR clause first.
//! > Because the order belongs to the shape, it does not change with the operation that
//! > refused the request, with the binding the value arrived in, or with WHICH of the shape's
//! > bounds the value broke.
//!
//! So every row here reaches one of those shapes through an operation and a binding its own
//! recording did not: `Alias` as a URI LABEL of a reporting operation rather than in a create's
//! body, `FunctionUrlQualifier` as the query parameter of the create rather than of the delete,
//! and — as the control for the other group — `RevisionId` and `StatementId`, whose recorded
//! refusals state the bound clause first, each broken at the end of its range the recording did
//! not cover. The sibling suite `refusal_clause_order_and_grammar` spans the bindings a value
//! arrives in; what is asserted HERE is that the order travels with the shape.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{router_on, ACCOUNT, REGION};
use crate::refusal_clause_order_and_grammar::{
    clause, envelope, given_function, grammar, message, text,
};

/// The error code AWS answers a broken input constraint with on this service's protocol.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The function every row addresses, created once per run of a row's own router.
const FUNCTION: &str = "clause-order-by-shape";

/// One row: how a failing assertion names it, the request, and the clauses the refusal states
/// in that order.
struct Row {
    label: &'static str,
    method: &'static str,
    uri: String,
    body: Value,
    clauses: Vec<String>,
}

/// `Alias`'s expression, as the model declares it
/// (`smithy_query(query="operation", operation="GetAlias")`: `Name` targets `Alias`,
/// `@length(min 1, max 128)`, `@pattern "^(?!^[0-9]+$)([a-zA-Z0-9-_]+)$"`).
///
/// `pub(crate)` because it is the shape's own text, which every suite stating a clause about
/// this shape quotes — once, from here.
pub(crate) const ALIAS_EXPRESSION: &str = r"(?!^[0-9]+$)([a-zA-Z0-9-_]+)";

/// `FunctionUrlQualifier`'s expression
/// (`smithy_query(query="operation", operation="CreateFunctionUrlConfig")`: `Qualifier`
/// `@length(min 1, max 128)`). See [`ALIAS_EXPRESSION`].
pub(crate) const QUALIFIER_EXPRESSION: &str = r"((?!^\d+$)^[0-9a-zA-Z-_]+$)";

/// `RevisionId`'s expression
/// (`smithy_query(query="operation", operation="PutResourcePolicy")`: `RevisionId`
/// `@length(min 36, max 36)`).
const REVISION_ID_EXPRESSION: &str = r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";

/// `StatementId`'s expression
/// (`smithy_query(query="operation", operation="AddPermission")`: `StatementId`
/// `@length(min 1, max 100)`).
const STATEMENT_ID_EXPRESSION: &str = r"([a-zA-Z0-9-_]+)";

/// A policy document the resource-policy write admits, so a row about its `RevisionId` member
/// is refused for that member alone.
fn policy_document() -> String {
    r#"{"Version":"2012-10-17","Statement":[]}"#.to_string()
}

fn rows() -> Vec<Row> {
    // An all-digit name is outside `Alias`'s look-around whatever its length, so one of 129
    // characters breaks the grammar and the maximum together.
    let digits = "9".repeat(129);
    // One character past `StatementId`'s maximum, carrying a character its class excludes.
    let statement_id = format!("{}!", "s".repeat(100));
    // One character short of `RevisionId`'s fixed width, and no hexadecimal UUID.
    let revision_id = "zzzzzzzz-4567-89ef-0123-456789abcde".to_string();
    vec![
        Row {
            // `Alias` through a URI LABEL of a reporting operation: the shape states its
            // grammar clause first here too, and the refusal comes before the lookup, so the
            // answer is the constraint envelope rather than a missing alias.
            label: "an alias name, all digits and past its maximum, in a URI label",
            method: "GET",
            uri: format!("/2015-03-31/functions/{FUNCTION}/aliases/{digits}"),
            body: Value::Null,
            clauses: vec![
                clause(&digits, "name", &grammar(ALIAS_EXPRESSION)),
                clause(
                    &digits,
                    "name",
                    "Member must have length less than or equal to 128",
                ),
            ],
        },
        Row {
            // `FunctionUrlQualifier` through the CREATE's query parameter rather than the
            // delete's: the empty value is under the minimum and outside the look-around.
            label: "a function-url qualifier, empty, on the create's query string",
            method: "POST",
            uri: format!("/2021-10-31/functions/{FUNCTION}/url?Qualifier="),
            body: json!({ "AuthType": "NONE" }),
            clauses: vec![
                clause("", "qualifier", &grammar(QUALIFIER_EXPRESSION)),
                clause(
                    "",
                    "qualifier",
                    "Member must have length greater than or equal to 1",
                ),
            ],
        },
        Row {
            // The CONTROL for the other group: `RevisionId` states its bound clause first, so
            // a shape of this model that is not in the grammar-first set keeps the order the
            // collecting walk places.
            label: "a resource policy's revision id, one character short and not hexadecimal",
            method: "PUT",
            uri: format!(
                "/2026-07-09/resource-policy/arn:aws:lambda:{REGION}:{ACCOUNT}:function:\
                 {FUNCTION}"
            ),
            body: json!({ "Policy": policy_document(), "RevisionId": revision_id.clone() }),
            clauses: vec![
                clause(
                    &revision_id,
                    "revisionId",
                    "Member must have length greater than or equal to 36",
                ),
                clause(
                    &revision_id,
                    "revisionId",
                    &grammar(REVISION_ID_EXPRESSION),
                ),
            ],
        },
        Row {
            // The second control, at the OTHER end of its range: `StatementId` past its
            // maximum keeps the bound clause first, as its recorded empty-value refusal does.
            label: "a permission statement id, one past its maximum and outside its class",
            method: "POST",
            uri: format!("/2015-03-31/functions/{FUNCTION}/policy"),
            body: json!({
                "StatementId": statement_id.clone(),
                "Action": "lambda:InvokeFunction",
                "Principal": ACCOUNT,
            }),
            clauses: vec![
                clause(
                    &statement_id,
                    "statementId",
                    "Member must have length less than or equal to 100",
                ),
                clause(
                    &statement_id,
                    "statementId",
                    &grammar(STATEMENT_ID_EXPRESSION),
                ),
            ],
        },
    ]
}

/// RULE: the clauses about one member are stated in the order the member's SHAPE is evaluated
/// in, whichever operation refused the request, whichever binding the value arrived in and
/// whichever of the shape's bounds it broke.
#[tokio::test]
async fn the_clause_order_travels_with_the_members_shape() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router: MultiServiceRouter = router_on(&engine);
    given_function(&engine, &router, FUNCTION).await;

    for row in rows() {
        let payload = match row.body.is_null() {
            true => Vec::new(),
            false => serde_json::to_vec(&row.body).expect("the test request body must serialize"),
        };
        let answer = crate::function_lifecycle::send(
            &router,
            row.method,
            &row.uri,
            "application/json",
            payload,
            &[],
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, VALIDATION_EXCEPTION.to_string()),
            "case {:?}: expected 400 {VALIDATION_EXCEPTION}, got {} {}",
            row.label,
            answer.status,
            text(&answer)
        );
        let expected = envelope(&row.clauses);
        let reported = message(&answer);
        assert_eq!(
            reported, expected,
            "case {:?}: expected {expected:?}, got {reported:?}",
            row.label
        );
    }
}
