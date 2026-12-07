// SPDX-License-Identifier: CC0-1.0

//! The ORDER of the two clauses a value that breaks BOTH of its member's requirements earns,
//! for the shapes of this model whose validator evaluates the BOUND before the expression.
//!
//! The rule, one level above any one operation:
//!
//! > A value outside both its member's `@length`/`@range` bound and its member's `@pattern`
//! > earns TWO clauses of one `ValidationException` envelope — `N validation errors
//! > detected: <clause>; <clause>`, 400 — and their order is the order this service's
//! > validator evaluates the member's SHAPE in: the BOUND clause first for every shape of
//! > this model but the few whose recorded refusals state the expression first. Because the
//! > order belongs to the shape, it does not change with the operation that refused, with the
//! > binding the value arrived in, or with WHICH of the shape's bounds the value broke.
//!
//! The sibling suites cover neighbouring halves of the same rule:
//! `refusal_clause_order_and_grammar` spans the BINDINGS a value arrives in, and
//! `clause_order_travels_with_the_shape` that the order follows the shape rather than the
//! operation. What is asserted HERE is the BOUND-FIRST group itself, over the shapes and
//! bindings those two do not reach: a permission's statement id, source account and
//! organization id in a request body, a layer version's ARN and a durable execution's name in
//! a QUERY parameter, a resource policy document in a body read beside a URI label, and a
//! function's log group inside a NESTED structure of an update's body. Each row drives the
//! real operation over HTTP and asserts the status, the error code and the whole `message`,
//! so a clause assembled anywhere but from the request and the model fails here.
//!
//! Every bound below is broken at an end the other suites do not exercise for that shape, so
//! the rows differ in the member, the shape, the operation, the binding and which end of the
//! range the value fell outside.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{router_on, ACCOUNT, REGION};
use crate::refusal_clause_order_and_grammar::{
    clause, envelope, given_function, grammar, message, text,
};

/// The error code AWS answers a broken input constraint with on this service's protocol.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The function every row addresses, created once through the real `CreateFunction`.
const FUNCTION: &str = "bound-clause-first";

/// `StatementId`'s expression as a clause of this service quotes it — the model's text without
/// the whole-value pair (`smithy_query(query="operation", operation="AddPermission")`:
/// `StatementId` `@length(min 1, max 100)`, `@pattern "^([a-zA-Z0-9-_]+)$"`).
const STATEMENT_ID_EXPRESSION: &str = "([a-zA-Z0-9-_]+)";

/// `SourceOwner`'s expression (`AddPermission$SourceAccount`, `@length(min 0, max 12)`,
/// `@pattern "^\d{12}$"`).
const SOURCE_ACCOUNT_EXPRESSION: &str = r"\d{12}";

/// `PrincipalOrgID`'s expression (`AddPermission$PrincipalOrgID`,
/// `@length(min 12, max 34)`, `@pattern "^o-[a-z0-9]{10,32}$"`).
const PRINCIPAL_ORG_EXPRESSION: &str = "o-[a-z0-9]{10,32}";

/// `LayerVersionArn`'s expression
/// (`smithy_query(query="operation", operation="GetLayerVersionByArn")`: `Arn`
/// `@length(min 1, max 2048)`).
const LAYER_VERSION_ARN_EXPRESSION: &str = r"((arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]+:[0-9]+)|(arn:[a-zA-Z0-9-]+:lambda:::awslayer:[a-zA-Z0-9-_]+))";

/// `ResourcePolicy`'s expression
/// (`smithy_query(query="operation", operation="PutResourcePolicy")`: `Policy`
/// `@length(min 1, max 20480)`).
const RESOURCE_POLICY_EXPRESSION: &str = r"[\s\S]+";

/// `DurableExecutionName`'s expression
/// (`smithy_query(query="operation", operation="ListDurableExecutionsByFunction")`:
/// `DurableExecutionName` `@length(min 1, max 64)`).
const DURABLE_EXECUTION_NAME_EXPRESSION: &str = "[a-zA-Z0-9-_]+";

/// `LogGroup`'s expression (`smithy_query(query="shape", shape="LoggingConfig")`: `LogGroup`
/// `@length(min 1, max 512)`).
const LOG_GROUP_EXPRESSION: &str = r"[\.\-_/#A-Za-z0-9]+";

/// One row: how a failing assertion names it, the request, and the clauses the refusal must
/// state in that order.
struct Row {
    label: &'static str,
    method: &'static str,
    uri: String,
    body: Value,
    clauses: Vec<String>,
}

/// The requirement a `@length` MINIMUM states, as the framework words it for every member.
///
/// `pub(crate)` because the wording belongs to the envelope rather than to this suite: the
/// sibling suites state the same requirement from here rather than keeping a second copy.
pub(crate) fn at_least(min: u32) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The requirement a `@length` MAXIMUM states. See [`at_least`].
pub(crate) fn at_most(max: u32) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// Where `AddPermission` is bound for the function every row addresses.
fn policy_uri() -> String {
    format!("/2015-03-31/functions/{FUNCTION}/policy")
}

/// An `AddPermission` body the operation admits but for the one member a row breaks.
fn permission(member: &str, value: &str) -> Value {
    let mut body = json!({
        "StatementId": "bound-clause-first",
        "Action": "lambda:InvokeFunction",
        "Principal": ACCOUNT,
    });
    body[member] = Value::String(value.to_string());
    body
}

fn rows() -> Vec<Row> {
    // Thirteen digits: one character past `SourceOwner`'s maximum, and so outside its
    // twelve-digit expression as well.
    let thirteen_digits = "1111222233334";
    // An organization id of seven characters: under `PrincipalOrgID`'s minimum, and its run
    // of characters is shorter than the expression's own repetition admits.
    let short_org = "o-short";
    vec![
        Row {
            // `StatementId` at the MINIMUM end of its range, in the request BODY.
            label: "a permission statement id, empty, in the request body",
            method: "POST",
            uri: policy_uri(),
            body: permission("StatementId", ""),
            clauses: vec![
                clause("", "statementId", &at_least(1)),
                clause("", "statementId", &grammar(STATEMENT_ID_EXPRESSION)),
            ],
        },
        Row {
            // `SourceOwner`: an OPTIONAL member of the same operation, past its maximum.
            label: "a permission source account of thirteen digits, in the request body",
            method: "POST",
            uri: policy_uri(),
            body: permission("SourceAccount", thirteen_digits),
            clauses: vec![
                clause(thirteen_digits, "sourceAccount", &at_most(12)),
                clause(
                    thirteen_digits,
                    "sourceAccount",
                    &grammar(SOURCE_ACCOUNT_EXPRESSION),
                ),
            ],
        },
        Row {
            // `PrincipalOrgID`: a minimum that is not 1, so the bound clause states a bound
            // read off the model rather than a constant of the envelope.
            label: "a permission organization id of seven characters, in the request body",
            method: "POST",
            uri: policy_uri(),
            body: permission("PrincipalOrgID", short_org),
            clauses: vec![
                clause(short_org, "principalOrgID", &at_least(12)),
                clause(short_org, "principalOrgID", &grammar(PRINCIPAL_ORG_EXPRESSION)),
            ],
        },
        Row {
            // `LayerVersionArn` through a QUERY parameter of a reporting operation: the
            // refusal comes before any layer is looked up, so the answer is the constraint
            // envelope rather than a missing layer version.
            label: "a layer version arn, empty, in a query parameter",
            method: "GET",
            uri: "/2018-10-31/layers?find=LayerVersion&Arn=".to_string(),
            body: Value::Null,
            clauses: vec![
                clause("", "arn", &at_least(1)),
                clause("", "arn", &grammar(LAYER_VERSION_ARN_EXPRESSION)),
            ],
        },
        Row {
            // `ResourcePolicy` in a body read beside a URI label, under its minimum.
            label: "a resource policy document, empty, in the request body",
            method: "PUT",
            uri: format!(
                "/2026-07-09/resource-policy/arn:aws:lambda:{REGION}:{ACCOUNT}:function:\
                 {FUNCTION}"
            ),
            body: json!({ "Policy": "" }),
            clauses: vec![
                clause("", "policy", &at_least(1)),
                clause("", "policy", &grammar(RESOURCE_POLICY_EXPRESSION)),
            ],
        },
        Row {
            // `DurableExecutionName` through a QUERY parameter of the executions listing
            // rather than the bound header an invocation carries it in.
            label: "a durable execution name, empty, in a query parameter",
            method: "GET",
            uri: format!(
                "/2025-12-01/functions/{FUNCTION}/durable-executions?DurableExecutionName="
            ),
            body: Value::Null,
            clauses: vec![
                clause("", "durableExecutionName", &at_least(1)),
                clause(
                    "",
                    "durableExecutionName",
                    &grammar(DURABLE_EXECUTION_NAME_EXPRESSION),
                ),
            ],
        },
        Row {
            // `LogGroup` inside a NESTED structure of an UPDATE's body rather than a create's,
            // so the clauses are stated at the dotted path either operation reports.
            label: "a function's log group, empty, in a nested structure of an update's body",
            method: "PUT",
            uri: format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            body: json!({ "LoggingConfig": { "LogFormat": "JSON", "LogGroup": "" } }),
            clauses: vec![
                clause("", "loggingConfig.logGroup", &at_least(1)),
                clause("", "loggingConfig.logGroup", &grammar(LOG_GROUP_EXPRESSION)),
            ],
        },
    ]
}

/// RULE: a value outside both its member's bound and its member's expression is refused 400
/// `ValidationException` stating the BOUND clause first and the expression clause second, for
/// every shape of this model outside the expression-first group — whichever operation refused,
/// whichever binding carried the value and whichever end of the range it fell outside.
#[tokio::test]
async fn a_two_clause_refusal_states_the_bound_before_the_expression() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router: MultiServiceRouter = router_on(&engine);
    given_function(&engine, &router, FUNCTION).await;

    for row in rows() {
        let payload = if row.body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(&row.body).expect("the test request body must serialize")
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
