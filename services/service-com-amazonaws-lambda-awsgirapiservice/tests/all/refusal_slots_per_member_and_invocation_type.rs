// SPDX-License-Identifier: CC0-1.0

//! Which slots of a refusal sentence are filled from the request and the model: the clause
//! order of an envelope reporting SEVERAL members, and the size an oversize invocation payload
//! is refused with over what the invocation addressed.
//!
//! # Rule 1, the clause order of one envelope
//!
//! The rule, one level above any single member:
//!
//! > The clauses about ONE member state that member's requirements in the order the validator
//! > evaluates its TARGET SHAPE in — the `@length`/`@range` bound clause before the `@pattern`
//! > expression clause for most shapes of this model, and the expression clause first for the
//! > few whose recorded refusals state it there. Because the order belongs to the shape, an
//! > envelope reporting several members states each member's clauses in ITS shape's order,
//! > keeps each member's clauses together, and reorders no member's clauses because of
//! > another's.
//!
//! That is what makes the order per-member rather than one order for the whole service: a
//! request breaking a shape of each group at once is answered with both orders in one sentence,
//! which no single global order can produce. The sibling suites cover the halves either side of
//! it — `refusal_clause_order_and_grammar` spans the BINDINGS a value arrives in,
//! `bound_clause_precedes_the_grammar_clause` the bound-first group on its own, and
//! `clause_order_travels_with_the_shape` that the order follows the shape rather than the
//! operation — so every row here reports MORE THAN ONE member, or reaches a shape through an
//! operation and a binding those three do not use.
//!
//! The rows differ along what the rule generalises over: which group each reported member's
//! shape belongs to, how many members one envelope reports, whether a reported member earned
//! two clauses or a single one, which operation refused and which binding carried the value (a
//! request body, a query parameter). Each row drives the real operation over HTTP and asserts
//! the status, the error code and the WHOLE message, so a sentence assembled anywhere but from
//! the request and the model fails here.
//!
//! # Rule 2, the payload cap is read off the request before anything is resolved
//!
//! > An invocation whose payload is past the cap of its invocation type is refused `413` with
//! > the size the request itself carried, the invocation type that imposed the cap and that
//! > cap — computed from the request's own bytes, so it is answered before the addressed
//! > function is resolved and whatever the request addressed.
//!
//! `oversize_invocation_payload_refusal` owns that sentence, the caps and the size classes
//! around them; its constants and its wording are imported here rather than restated, and the
//! rows below add the axis it does not reach: WHAT the refused invocation addressed — a
//! function, a function at a qualifier, and a name no function has.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::bound_clause_precedes_the_grammar_clause::{at_least, at_most};
use crate::clause_order_travels_with_the_shape::{ALIAS_EXPRESSION, QUALIFIER_EXPRESSION};
use crate::function_lifecycle::{
    create_active_function, json_call, package_bytes, router_on, send, zip_file, Answer,
};
use crate::oversize_invocation_payload_refusal::{
    payload_of, payload_sentence, ASYNCHRONOUS_CAP, INVOCATION_TYPE_HEADER, INVOCATIONS_URI,
    TOO_LARGE_CODE, TOO_LARGE_STATUS,
};
use crate::refusal_clause_order_and_grammar::{
    clause, envelope, given_function, grammar, message, text, VALIDATION_EXCEPTION,
};

/// The function every row addresses, created once through the real `CreateFunction`.
const FUNCTION: &str = "refusal-slots";

/// The layer the layer-permission row grants on.
const LAYER: &str = "refusal-slots-layer";

/// `VersionWithLatestPublished`'s expression as a clause of this service quotes it — the
/// model's text without the whole-value anchor pair
/// (`smithy_query(query="operation", operation="CreateAlias")`: `FunctionVersion`
/// `@length(min 1, max 1024)`, `@pattern "^(\$LATEST(\.PUBLISHED)?|[0-9]+)$"`).
const VERSION_EXPRESSION: &str = r"(\$LATEST(\.PUBLISHED)?|[0-9]+)";

/// `LayerPermissionAllowedAction`'s expression
/// (`smithy_query(query="operation", operation="AddLayerVersionPermission")`: `Action`
/// `@length(min 0, max 22)`, `@pattern "^lambda:GetLayerVersion$"`).
const ACTION_EXPRESSION: &str = "lambda:GetLayerVersion";

/// `OrganizationId`'s expression (`AddLayerVersionPermission$OrganizationId`,
/// `@length(min 0, max 34)`, `@pattern "^o-[a-z0-9]{10,32}$"`) — a shape of the other group,
/// whose bound clause is stated first.
const ORGANIZATION_ID_EXPRESSION: &str = "o-[a-z0-9]{10,32}";

/// One row: how a failing assertion names it, the request, and the clauses the refusal must
/// state, grouped by the member they are about and in the order that member's shape is
/// evaluated in.
struct Row {
    label: &'static str,
    method: &'static str,
    uri: String,
    body: Value,
    members: Vec<Vec<String>>,
}

fn rows() -> Vec<Row> {
    // An action six characters past its maximum, and so outside its expression as well. It is
    // not the value any recording carried: the slots are filled from the request.
    let action = "lambda:GetLayerVersionPolicy";
    // An organization id of 42 characters: past its maximum, and longer than the run its
    // expression admits.
    let organization = format!("o-{}", "a".repeat(40));
    // One character past an alias description's maximum, breaking a bound and no expression.
    let description = "d".repeat(257);
    vec![
        Row {
            // One envelope reporting a member of EACH group: `Action` targets a shape whose
            // expression is stated first, `OrganizationId` one whose bound is, and each pair
            // is stated in its own shape's order rather than in one order for the request.
            label: "a layer-permission action and organization id, each of a different group",
            method: "POST",
            uri: format!("/2018-10-31/layers/{LAYER}/versions/1/policy"),
            body: json!({
                "StatementId": "refusal-slots",
                "Action": action,
                "Principal": "*",
                "OrganizationId": organization.clone(),
            }),
            members: vec![
                vec![
                    clause(action, "action", &grammar(ACTION_EXPRESSION)),
                    clause(action, "action", &at_most(22)),
                ],
                vec![
                    clause(&organization, "organizationId", &at_most(34)),
                    clause(
                        &organization,
                        "organizationId",
                        &grammar(ORGANIZATION_ID_EXPRESSION),
                    ),
                ],
            ],
        },
        Row {
            // Two members of the SAME group in one envelope, both in the request body:
            // `Alias` and `VersionWithLatestPublished` each state their expression first, and
            // neither member's pair is split by the other's.
            label: "an alias name and function version, both empty, in the request body",
            method: "POST",
            uri: format!("/2015-03-31/functions/{FUNCTION}/aliases"),
            body: json!({ "Name": "", "FunctionVersion": "" }),
            members: vec![
                vec![
                    clause("", "name", &grammar(ALIAS_EXPRESSION)),
                    clause("", "name", &at_least(1)),
                ],
                vec![
                    clause("", "functionVersion", &grammar(VERSION_EXPRESSION)),
                    clause("", "functionVersion", &at_least(1)),
                ],
            ],
        },
        Row {
            // A member that earned TWO clauses beside one that earned a single bound clause:
            // `Description` declares no expression, so its one clause neither takes nor gives
            // a place in the pair stated about `FunctionVersion`.
            label: "an empty function version beside an over-long description",
            method: "POST",
            uri: format!("/2015-03-31/functions/{FUNCTION}/aliases"),
            body: json!({
                "Name": "refusal-slots",
                "FunctionVersion": "",
                "Description": description.clone(),
            }),
            members: vec![
                vec![
                    clause("", "functionVersion", &grammar(VERSION_EXPRESSION)),
                    clause("", "functionVersion", &at_least(1)),
                ],
                vec![clause(&description, "description", &at_most(256))],
            ],
        },
        Row {
            // `FunctionUrlQualifier` through the QUERY parameter of a reporting operation
            // rather than of the delete its own refusal was recorded on: the order belongs to
            // the shape, so the same pair is stated the same way here.
            label: "a function-url qualifier, empty, on a read's query string",
            method: "GET",
            uri: format!("/2021-10-31/functions/{FUNCTION}/url?Qualifier="),
            body: Value::Null,
            members: vec![vec![
                clause("", "qualifier", &grammar(QUALIFIER_EXPRESSION)),
                clause("", "qualifier", &at_least(1)),
            ]],
        },
    ]
}

/// Every clause of one envelope in the order it is stated: the members in the order the input
/// shape declares them, each member's own clauses together.
fn stated(members: &[Vec<String>]) -> Vec<String> {
    members.iter().flatten().cloned().collect()
}

/// RULE: each member reported by one `ValidationException` envelope has its clauses stated in
/// the order its own target shape is evaluated in, kept together, whichever group the other
/// reported members' shapes belong to.
#[tokio::test]
async fn each_reported_member_keeps_its_own_shapes_clause_order() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router: MultiServiceRouter = router_on(&engine);
    given_function(&engine, &router, FUNCTION).await;
    // The layer the permission row grants on, published through the real operation so its
    // refusal is about the request and not about a missing resource.
    let published = json_call(
        &router,
        "POST",
        &format!("/2018-10-31/layers/{LAYER}/versions"),
        &json!({ "Content": { "ZipFile": zip_file(b"layer") } }),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "the layer version must be published, got {} {}",
        published.status,
        text(&published)
    );

    for row in rows() {
        let payload = if row.body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(&row.body).expect("the test request body must serialize")
        };
        let answer = send(&router, row.method, &row.uri, "application/json", payload, &[]).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, VALIDATION_EXCEPTION.to_string()),
            "case {:?}: expected 400 {VALIDATION_EXCEPTION}, got {} {}",
            row.label,
            answer.status,
            text(&answer)
        );
        let expected = envelope(&stated(&row.members));
        let reported = message(&answer);
        assert_eq!(
            reported, expected,
            "case {:?}: expected {expected:?}, got {reported:?}",
            row.label
        );
    }
}

/// The invocation type whose cap is the asynchronous one
/// (`smithy_query(query="shape", shape="InvocationType")`: `DryRun | Event |
/// RequestResponse`).
const EVENT: &str = "Event";

/// The per-OPERATION request-size sentence, which an invocation's payload is never refused
/// with: its cap is the invocation type's, not the operation's.
const PER_OPERATION_SENTENCE: &str = "Request must be smaller than";

/// One row of the payload table: how a failing assertion names it, the function name the
/// request addresses — which a row may give to no function at all — the qualifier it names,
/// and how many bytes it carries.
struct Addressed {
    label: &'static str,
    function: &'static str,
    qualifier: Option<&'static str>,
    bytes: usize,
}

/// The function the payload rows address, and the name one row addresses that no function has.
const INVOKED: &str = "refusal-slots-invoked";
/// See [`INVOKED`].
const ABSENT: &str = "refusal-slots-absent";

/// The rows: what the refused invocation addressed, each one byte count past the cap of its
/// own.
const ADDRESSED: &[Addressed] = &[
    Addressed {
        label: "an existing function, unqualified",
        function: INVOKED,
        qualifier: None,
        bytes: ASYNCHRONOUS_CAP + 1,
    },
    Addressed {
        label: "an existing function at the unpublished version",
        function: INVOKED,
        qualifier: Some("$LATEST"),
        bytes: ASYNCHRONOUS_CAP + 2_048,
    },
    Addressed {
        label: "a name no function has",
        function: ABSENT,
        qualifier: None,
        bytes: ASYNCHRONOUS_CAP + 13,
    },
];

/// RULE 2: the payload cap is read off the request's own bytes, so an invocation past the cap
/// of its type is refused the same sentence — the size, the type and that type's cap —
/// whatever it addressed, and never in the per-operation request-size sentence.
#[tokio::test]
async fn an_oversize_payload_is_refused_before_what_it_addressed_is_resolved() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router: MultiServiceRouter = router_on(&engine);
    create_active_function(&router, &engine, INVOKED, &package_bytes(64)).await;

    for row in ADDRESSED {
        let answer =
            invoke_event(&router, row.function, row.qualifier, payload_of(row.bytes)).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (TOO_LARGE_STATUS, TOO_LARGE_CODE.to_string()),
            "case {:?}: expected {TOO_LARGE_STATUS} {TOO_LARGE_CODE}, got {} {}",
            row.label,
            answer.status,
            text(&answer)
        );
        let expected = payload_sentence(row.bytes, EVENT, ASYNCHRONOUS_CAP);
        let reported = message(&answer);
        assert_eq!(
            reported, expected,
            "case {:?}: expected {expected:?}, got {reported:?}",
            row.label
        );
        assert!(
            !reported.contains(PER_OPERATION_SENTENCE),
            "case {:?}: expected the invocation-type sentence rather than the per-operation \
             one, got {reported:?}",
            row.label
        );
    }
}

/// One asynchronous `Invoke` of `function`, at `qualifier` when a row names one.
async fn invoke_event(
    router: &MultiServiceRouter,
    function: &str,
    qualifier: Option<&str>,
    payload: Vec<u8>,
) -> Answer {
    let query = qualifier.map_or_else(String::new, |named| format!("?Qualifier={named}"));
    send(
        router,
        "POST",
        &format!("{INVOCATIONS_URI}/{function}/invocations{query}"),
        "application/octet-stream",
        payload,
        &[(INVOCATION_TYPE_HEADER, EVENT.to_string())],
    )
    .await
}
