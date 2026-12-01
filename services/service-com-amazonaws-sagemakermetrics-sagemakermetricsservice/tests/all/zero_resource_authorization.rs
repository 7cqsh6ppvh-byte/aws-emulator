// SPDX-License-Identifier: CC0-1.0

//! The IAM decision this service takes for a request that addresses NO RESOURCE OF ITS OWN.
//!
//! RULE: every request this service answers is decided at the IAM layer on at least one
//! resource. A request that addresses no resource of its own — a batch carrying no item at
//! all, an element carrying no reference — is decided against the resource IAM writes for
//! one, the any-resource wildcard, so a caller whose identity-based policies do not allow
//! `sagemaker:<OperationName>` on that wildcard is refused `403 AccessDeniedException` with
//! IAM's own sentence, which names no resource because there is none to name. A decision
//! asked about an EMPTY set of resources is no decision: "permitted on every resource the
//! request addresses" holds vacuously there, which would serve a caller IAM refuses.
//!
//! Three of the rows below reach the MODELLED OPERATION with a batch of no queries, which is
//! what makes them worth sending: this service's envelope refuses a readable body that carries
//! no query, but it reads the body as an ordered JSON document and leaves a body THAT reader
//! cannot read to the codec (`src/service/envelope.rs`) — and the codec reads `MetricQueries`
//! all the same, skipping a member the input shape does not declare without unescaping or
//! ranging its value. So the handler is handed a batch no envelope pass ever judged, and the
//! decision it takes is the one under test. The other two rows carry a body both readers read:
//! a batch of no queries, judged on the envelope path, and a batch whose only query carries no
//! reference, judged in the handler — one rule, every path.
//!
//! The wire harness, the caller-making harness and the denial wording are this crate's own
//! (`envelope_refusal_authorization`), so this suite states only what is new to it.

use crate::envelope_refusal_authorization::{
    assumed_role, call_as, component_arn, denial, emulator_with_identity_services, statement,
    Answer, ACCESS_DENIED, ACCESS_DENIED_STATUS, ACTION_PREFIX,
};

/// The operation every row calls: the read side, the one whose batch an input can carry none
/// of. Its name is also the action IAM is asked about (`sagemaker:BatchGetMetrics`).
const OPERATION: &str = "BatchGetMetrics";

/// The path that operation is bound to, as the model binds it.
const PATH: &str = "/BatchGetMetrics";

/// A member name no input shape of this service declares, so the codec skips its value
/// structurally instead of reading it.
const UNDECLARED_MEMBER: &str = "Pad";

/// What a caller IAM PERMITS reads for one body: the status, and how many per-query results
/// the answer carries (`None` for an answer that carries no result list at all).
#[derive(Debug, Clone, Copy)]
struct Permitted {
    status: u16,
    results: Option<usize>,
}

/// One well-formed query over `component`'s series, as the body's own text.
fn query_text(component: &str) -> String {
    format!(
        r#"{{"MetricName":"loss","ResourceArn":"{}","MetricStat":"Last","Period":"IterationNumber","XAxisType":"IterationNumber"}}"#,
        component_arn(component)
    )
}

/// The bodies under test: what each states, and what a permitted caller reads for it.
///
/// The rows differ along what the rule generalises over — how the request comes to address no
/// resource (a batch with no element, an element with no reference), which layer reads the
/// body (the envelope's own reader, or only the codec), and, for the bodies that reader cannot
/// read, WHY it cannot (an escape JSON does not define, an escape naming half a surrogate
/// pair, a number no double holds) — so no row's answer can be reached by keying on one body's
/// shape.
fn bodies() -> Vec<(&'static str, String, Permitted)> {
    // A batch of no queries, in a body only the codec reads: the undeclared member's value is
    // skipped structurally there, while a JSON document reader rejects the whole text.
    let unreadable =
        |value: &str| format!(r#"{{"MetricQueries":[],"{UNDECLARED_MEMBER}":{value}}}"#);
    vec![
        (
            "no queries, past a reader that rejects an escape JSON does not define",
            unreadable(r#""\x41""#),
            Permitted {
                status: 200,
                results: Some(0),
            },
        ),
        (
            "no queries, past a reader that rejects half a surrogate pair",
            unreadable(r#""\ud800""#),
            Permitted {
                status: 200,
                results: Some(0),
            },
        ),
        (
            "no queries, past a reader that rejects a number no double holds",
            unreadable("1e1000"),
            Permitted {
                status: 200,
                results: Some(0),
            },
        ),
        (
            // Both readers read this one: the envelope refuses it for carrying no query —
            // HTTP 500 stating no detail — and that refusal is worded only for a caller IAM
            // permits.
            "no queries, in a body every layer reads",
            r#"{"MetricQueries":[]}"#.to_string(),
            Permitted {
                status: 500,
                results: None,
            },
        ),
        (
            // A query carrying no reference addresses no resource either, and the handler
            // answers it for itself inside a 200.
            "one query carrying no reference",
            r#"{"MetricQueries":[{"MetricName":"loss"}]}"#.to_string(),
            Permitted {
                status: 200,
                results: Some(1),
            },
        ),
    ]
}

/// Assert one answer is the refusal IAM owes `principal`: the status, the error code on both
/// the body and the header, and IAM's sentence — which names NO resource, because a request
/// addressing none of its own has none to name.
fn assert_denied(case: &str, answer: &Answer, principal: &str, explicit_deny: bool) {
    assert_eq!(
        answer.status, ACCESS_DENIED_STATUS,
        "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {} ({:?})",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected __type {ACCESS_DENIED}, got {:?}",
        answer.error_type
    );
    assert_eq!(
        answer.header_error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected x-amzn-errortype {ACCESS_DENIED}, got {:?}",
        answer.header_error_type
    );
    assert_eq!(
        answer.message(),
        denial(principal, OPERATION, None, explicit_deny),
        "case {case:?}: expected IAM's sentence for a request addressing no resource, got {:?}",
        answer.message()
    );
}

/// Assert one answer is what the service itself answers a permitted caller — never the
/// authorization refusal, and with the per-query results the row states.
fn assert_permitted(case: &str, answer: &Answer, expected: Permitted) {
    assert_eq!(
        answer.status, expected.status,
        "case {case:?}: expected HTTP {}, got {} ({:?})",
        expected.status, answer.status, answer.body
    );
    assert_ne!(
        answer.error_type.as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: a permitted caller reads no authorization refusal, got {:?}",
        answer.body
    );
    let results = answer
        .body
        .get("MetricQueryResults")
        .and_then(serde_json::Value::as_array)
        .map(Vec::len);
    assert_eq!(
        results, expected.results,
        "case {case:?}: expected {:?} per-query result(s), got {results:?} ({:?})",
        expected.results, answer.body
    );
}

/// RULE (see the module header): a request addressing no resource of its own is decided
/// against the any-resource wildcard, so IAM's verdict on that wildcard decides it — refused
/// for a caller no statement allows it for, refused for one whose grant is scoped to a
/// particular component, refused for one an explicit deny covers, and served for one granted
/// the action on every resource.
#[tokio::test]
async fn a_request_addressing_no_resource_is_decided_on_the_any_resource_wildcard() {
    let router = emulator_with_identity_services();
    let action = format!("{ACTION_PREFIX}:{OPERATION}");
    let scoped = component_arn("tc-zero-resource");
    // The other operation's action: a grant for it says nothing about this one.
    let other_action = format!("{ACTION_PREFIX}:BatchPutMetrics");

    // (case, the role's inline policies, whether an explicit deny refuses it)
    let refused: Vec<(&str, Vec<String>, bool)> = vec![
        (
            "a caller no identity-based policy grants this action to",
            vec![statement("Allow", &[other_action.as_str()], "*")],
            false,
        ),
        (
            "a caller granted this action on one component only",
            vec![statement("Allow", &[action.as_str()], &scoped)],
            false,
        ),
        (
            "a caller an explicit deny covers",
            vec![
                statement("Allow", &[action.as_str()], "*"),
                statement("Deny", &[action.as_str()], "*"),
            ],
            true,
        ),
    ];

    for (index, (case, policies, explicit_deny)) in refused.into_iter().enumerate() {
        let principal =
            assumed_role(&router, &format!("smm-zero-resource-{index}"), &policies).await;
        for (body_case, body, _) in bodies() {
            let answer = call_as(&router, &principal.access_key_id, "POST", PATH, &body).await;
            assert_denied(
                &format!("{case} / {body_case}"),
                &answer,
                &principal.arn,
                explicit_deny,
            );
        }
    }

    // The same bodies from a caller granted the action on every resource: the wildcard the
    // decision is taken against is one a policy CAN grant, so the service answers its own
    // answer rather than a refusal.
    let permitted = assumed_role(
        &router,
        "smm-zero-resource-permitted",
        &[statement("Allow", &[action.as_str()], "*")],
    )
    .await;
    for (body_case, body, expected) in bodies() {
        let answer = call_as(&router, &permitted.access_key_id, "POST", PATH, &body).await;
        assert_permitted(
            &format!("a caller granted this action on every resource / {body_case}"),
            &answer,
            expected,
        );
    }
}

/// RULE: the decision is taken on the resources the request addresses, so a batch that DOES
/// reference a component is still judged on that component — a caller granted the action on
/// it is served, and the wildcard fallback above has not widened what a grant must cover.
#[tokio::test]
async fn a_batch_that_references_a_component_is_still_judged_on_that_component() {
    let router = emulator_with_identity_services();
    let action = format!("{ACTION_PREFIX}:{OPERATION}");
    let component = "tc-zero-resource-referenced";

    let scoped = assumed_role(
        &router,
        "smm-zero-resource-scoped",
        &[statement(
            "Allow",
            &[action.as_str()],
            &component_arn(component),
        )],
    )
    .await;
    let body = format!(r#"{{"MetricQueries":[{}]}}"#, query_text(component));
    let answer = call_as(&router, &scoped.access_key_id, "POST", PATH, &body).await;
    assert_permitted(
        "a caller granted the action on the component the batch references",
        &answer,
        Permitted {
            status: 200,
            results: Some(1),
        },
    );

    // And a batch referencing another component is refused, named in the sentence: a request
    // that DOES address a resource is never decided against the wildcard.
    let other = "tc-zero-resource-other";
    let body = format!(r#"{{"MetricQueries":[{}]}}"#, query_text(other));
    let answer = call_as(&router, &scoped.access_key_id, "POST", PATH, &body).await;
    let case = "a caller granted the action on another component";
    assert_eq!(
        answer.status, ACCESS_DENIED_STATUS,
        "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {} ({:?})",
        answer.status, answer.body
    );
    assert_eq!(
        answer.message(),
        denial(
            &scoped.arn,
            OPERATION,
            Some(component_arn(other).as_str()),
            false
        ),
        "case {case:?}: expected IAM's sentence naming the component the batch referenced, got \
         {:?}",
        answer.message()
    );
}
