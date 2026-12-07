// SPDX-License-Identifier: CC0-1.0

//! WHICH expression a `@pattern` clause of this service quotes, over the awsQuery wire.
//!
//! **The rule.** A constraint clause quotes the expression this service PUBLISHES for the
//! refused member's shape. For most of this service's shapes that is the model's text less the
//! `^`…`$` pair a model wraps a whole-value expression in (`constraint_clause_wording.rs` is
//! the table for those); for a shape the service publishes with that pair, and for an
//! expression whose own BRANCHES carry an anchor — where dropping the two ends would state a
//! requirement of neither branch — the clause quotes the model's text as declared. Which form
//! a shape takes cannot be read off the text when nothing inside the pair is anchored, because
//! both are spelled `^…$` in the model, so it is reference data about the shape
//! (`crate::service`'s refusal seam holds this service's list of them).
//!
//! The CHECK is the model's `@pattern` as written either way — only the RENDERING differs — so
//! each table below is accompanied by a value the same member admits, driven through the same
//! call and asserted to be taken past validation.
//!
//! Every expression asserted below is written out here, from the member's own `@pattern` as
//! `smithy_query` reports it (cited per row), rather than read off the implementation's
//! constants; every call goes through the real request path (form-encoded body in, XML
//! envelope out).

use crate::generated_templates::error_code;
use crate::harness::{call, member, router, xml_text};

/// The code CloudFormation publishes for a request it refuses on input grounds.
const VALIDATION_ERROR: &str = "ValidationError";

/// `HookInvocationId`'s `@pattern`, within `@length(36..36)`
/// (`smithy_query(query="shape", shape="HookInvocationId")`) — the shape
/// `GetHookResultInput$HookResultId` targets, which this service publishes AS DECLARED.
const HOOK_INVOCATION_ID: &str = "^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$";

/// `HookResultId`'s `@pattern`, within `@length(1..1600)`
/// (`smithy_query(query="shape", shape="HookResultId")`) — the shape
/// `ListHookResultsInput$TargetId` targets. Its last BRANCH carries the pair itself, so the
/// expression is already a whole-value one before any wrapping and is quoted as declared.
const HOOK_RESULT_ID: &str = "^[a-zA-Z][-a-zA-Z0-9]*|arn:[-a-zA-Z0-9:/]*|\
                              ^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$";

/// The member path a clause names the id of an invocation result at, as the validating walk
/// spells a member.
const HOOK_RESULT_ID_PATH: &str = "hookResultId";

/// The clause one pattern violation states.
fn pattern_clause(value: &str, path: &str, expression: &str) -> String {
    format!(
        "Value '{value}' at '{path}' failed to satisfy constraint: Member must satisfy regular \
         expression pattern: {expression}"
    )
}

/// The envelope one clause is stated in.
fn one_clause(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// Hold a refused call to this service's input refusal — HTTP 400 `ValidationError` — carrying
/// exactly `expected`.
fn assert_refused(case: &str, status_code: u16, body: &str, expected: &str) {
    assert_eq!(
        status_code, 400,
        "case {case:?}: expected the call refused with 400, got {status_code} {body}"
    );
    assert_eq!(
        error_code(case, body),
        VALIDATION_ERROR,
        "case {case:?}: expected the input refusal, got {body}"
    );
    let message = xml_text(body, "Message");
    assert_eq!(
        message.as_deref(),
        Some(expected),
        "case {case:?}: expected the message {expected:?}, got {message:?}"
    );
}

/// An id of the form `HookInvocationId` admits: lower-case hex in the 8-4-4-4-12 grouping.
const AN_ADMITTED_ID: &str = "9f3c1b2a-5d6e-4f70-8a91-b2c3d4e5f607";

/// Values of the admitted LENGTH — 36 characters, the shape's `@length` minimum and maximum
/// both — that the expression does not admit, so each is refused on the expression alone: the
/// grouping in upper-case hex, with a character outside the hex alphabet, with another
/// separator, without the separators at all, and in the braced spelling some tools print.
///
/// One row per way a value of that length can miss the expression, so the sentence is not
/// fitted to any one of them.
const IDS_OUTSIDE_THE_EXPRESSION: [(&str, &str); 5] = [
    (
        "the grouping in upper-case hex",
        "9F3C1B2A-5D6E-4F70-8A91-B2C3D4E5F607",
    ),
    (
        "a character outside the hex alphabet",
        "9f3c1b2a-5d6e-4f70-8a91-b2c3d4e5f60g",
    ),
    (
        "spaces where the separators go",
        "9f3c1b2a 5d6e 4f70 8a91 b2c3d4e5f607",
    ),
    (
        "hex of the admitted length, ungrouped",
        "9f3c1b2a5d6e4f708a91b2c3d4e5f6071234",
    ),
    (
        "the braced spelling of an id",
        "{9f3c1b2a-5d6e-4f70-8a91-b2c3d4e5f6}",
    ),
];

#[tokio::test]
async fn a_hook_invocation_id_clause_quotes_the_expression_as_the_model_declares_it() {
    let router = router();

    for (case, supplied) in IDS_OUTSIDE_THE_EXPRESSION {
        assert_eq!(
            supplied.chars().count(),
            36,
            "case {case:?}: the row is about the expression alone, so the value has the \
             admitted length"
        );
        let (status_code, body) =
            call(&router, "GetHookResult", &[member("HookResultId", supplied)]).await;
        assert_refused(
            case,
            status_code,
            &body,
            &one_clause(&pattern_clause(
                supplied,
                HOOK_RESULT_ID_PATH,
                HOOK_INVOCATION_ID,
            )),
        );
    }
}

/// A value of another LENGTH breaks that bound as well, and the clause about the expression is
/// the same clause beside it: the envelope counts both, and neither end of the declared
/// expression is dropped because another requirement is stated too.
#[tokio::test]
async fn the_expression_is_quoted_the_same_way_beside_another_requirement() {
    let router = router();

    // (case, a value outside the `@length(36..36)` bound AND outside the expression)
    let cases = [
        ("shorter than the bound", "9f3c1b2a-5d6e-4f70"),
        (
            "longer than the bound",
            "9f3c1b2a-5d6e-4f70-8a91-b2c3d4e5f6071234",
        ),
    ];
    for (case, supplied) in cases {
        let (status_code, body) =
            call(&router, "GetHookResult", &[member("HookResultId", supplied)]).await;
        assert_eq!(
            status_code, 400,
            "case {case:?}: expected the call refused with 400, got {status_code} {body}"
        );
        let message = xml_text(&body, "Message").unwrap_or_default();
        assert!(
            message.starts_with("2 validation errors detected: "),
            "case {case:?}: expected both requirements counted, got {message:?}"
        );
        let clause = pattern_clause(supplied, HOOK_RESULT_ID_PATH, HOOK_INVOCATION_ID);
        assert!(
            message.contains(&clause),
            "case {case:?}: expected the clause {clause:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn an_id_the_expression_admits_is_taken_past_validation() {
    let router = router();

    // The rendering decides nothing about which values are ADMITTED: an id of the form the
    // model's expression describes reaches the handler, which answers for the invocation
    // result this account holds none of.
    let (status_code, body) = call(
        &router,
        "GetHookResult",
        &[member("HookResultId", AN_ADMITTED_ID)],
    )
    .await;
    let case = "an id of the modelled form";
    assert_eq!(
        status_code, 404,
        "case {case:?}: expected the modelled not-found, got {status_code} {body}"
    );
    assert_eq!(
        error_code(case, &body),
        "HookResultNotFound",
        "case {case:?}: expected the modelled wire code, got {body}"
    );
}

/// One row of the table across shapes: the request, the member a clause names it at, and the
/// expression that clause quotes.
struct Row {
    case: &'static str,
    action: &'static str,
    /// The request's members, the refused one among them.
    members: Vec<(&'static str, &'static str)>,
    /// The value the clause echoes back, which is the one the request sent.
    value: &'static str,
    /// The dotted member path the clause names, as the validating walk spells it.
    path: &'static str,
    /// The expression the clause states.
    expression: &'static str,
}

/// Both halves of the rule, over shapes whose expressions differ in shape: one published with
/// the pair, one anchoring its own last branch, and two the service publishes without the pair.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The id of a Hook invocation RESULT, published as declared.
            case: "an invocation-result id outside its expression",
            action: "GetHookResult",
            members: vec![("HookResultId", "9F3C1B2A-5D6E-4F70-8A91-B2C3D4E5F607")],
            value: "9F3C1B2A-5D6E-4F70-8A91-B2C3D4E5F607",
            path: HOOK_RESULT_ID_PATH,
            expression: HOOK_INVOCATION_ID,
        },
        Row {
            // An expression whose last branch carries the pair: quoted as declared, because
            // the two ends of its text are that branch's own anchors. A value opening with a
            // digit, holding no `arn:` run and in no 8-4-4-4-12 grouping misses every branch.
            case: "an invocation target outside every branch of its expression",
            action: "ListHookResults",
            members: vec![
                ("TargetType", "CHANGE_SET"),
                ("TargetId", "0-not-an-invocation-target"),
            ],
            value: "0-not-an-invocation-target",
            path: "targetId",
            expression: HOOK_RESULT_ID,
        },
        Row {
            // `HookTypeArn`, `@length(0..1024)` with the pair around an expression that
            // anchors nothing itself (`smithy_query(query="operation",
            // operation="ListHookResults")`): quoted without the pair.
            case: "a Hook ARN that is no Hook ARN at all",
            action: "ListHookResults",
            members: vec![("TypeArn", "not-a-hook-type-arn")],
            value: "not-a-hook-type-arn",
            path: "typeArn",
            expression: "arn:aws[A-Za-z0-9-]{0,64}:cloudformation:[A-Za-z0-9-]{1,64}:\
                         ([0-9]{12})?:type/hook/[A-Za-z0-9-]+/?",
        },
        Row {
            // `ChangeSetNameOrId`, `@length(1..1600)` with the pair around a top-level
            // ALTERNATION that anchors nothing itself (`smithy_query(query="operation",
            // operation="DescribeChangeSetHooks")`): quoted without the pair, and not grouped.
            case: "a change-set identifier that is neither a name nor an ARN",
            action: "DescribeChangeSetHooks",
            members: vec![("ChangeSetName", "0-not-a-change-set")],
            value: "0-not-a-change-set",
            path: "changeSetName",
            expression: "[a-zA-Z][-a-zA-Z0-9]*|arn:[-a-zA-Z0-9:/]*",
        },
    ]
}

#[tokio::test]
async fn a_pattern_clause_quotes_the_expression_the_service_publishes_for_the_shape() {
    let router = router();

    for Row {
        case,
        action,
        members,
        value,
        path,
        expression,
    } in rows()
    {
        let members: Vec<(String, String)> = members
            .iter()
            .map(|(key, value)| member(key, value))
            .collect();
        let (status_code, body) = call(&router, action, &members).await;
        assert_refused(
            case,
            status_code,
            &body,
            &one_clause(&pattern_clause(value, path, expression)),
        );
    }
}

/// A value the SAME members admit is taken past validation, so the table above is about the
/// sentence and not about which values this service accepts.
#[tokio::test]
async fn the_members_of_that_table_still_admit_what_their_expressions_describe() {
    let router = router();

    // (case, the request's members, one of which carries a value its own expression describes)
    let admitted: [(&str, Vec<(&str, &str)>); 2] = [
        (
            "an invocation target in the 8-4-4-4-12 grouping",
            vec![("TargetType", "CHANGE_SET"), ("TargetId", AN_ADMITTED_ID)],
        ),
        (
            "a Hook ARN of the modelled form",
            vec![(
                "TypeArn",
                "arn:aws:cloudformation:us-east-1:000000000000:type/hook/My-Hook",
            )],
        ),
    ];
    for (case, members) in admitted {
        let members: Vec<(String, String)> = members
            .iter()
            .map(|(key, value)| member(key, value))
            .collect();
        let (status_code, body) = call(&router, "ListHookResults", &members).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected the call taken past validation, got {status_code} {body}"
        );
    }
}
