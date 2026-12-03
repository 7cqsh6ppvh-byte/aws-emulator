// SPDX-License-Identifier: CC0-1.0

//! A `PutTargets` request carrying SEVERAL entries where ONE of them states an
//! `InputTransformer` template that is no JSON document, end to end over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the
//! real `MultiServiceRouter` with Amazon SQS on the same engine.
//!
//! The RULE asserted here: an `InputTemplate` "can also be valid JSON with varibles
//! in quotes or out" (`InputTransformer$InputTemplate`), so a template that states
//! no JSON document once each placeholder stands for what will fill it makes the
//! WHOLE call a bad request — HTTP 400 `ValidationException`, naming the `Id` the
//! request gave the offending entry and carrying the parser's own account of the
//! text it read — and NOTHING of that request is installed: not the offending
//! entry, and not the entries beside it that do state a document, wherever in the
//! list they travel.
//!
//! `ValidationException` is NOT a modelled error of `PutTargets` (its errors are
//! `ConcurrentModificationException`, `InternalException`, `LimitExceededException`,
//! `ManagedRuleException` and `ResourceNotFoundException`), so the code and the
//! wording are the recorded refusal's: clients discriminate this one by message.
//!
//! WHICH templates state a document, and that a single-entry refusal leaves the
//! rule's targets alone, are `tests/all/input_template_states_a_json_document.rs`
//! and `tests/all/target_input_forms.rs`; this suite is about the MULTI-ENTRY
//! request — the entries beside the offending one — and about the whole message a
//! client reads, line and column included.
//!
//! The harness (the router with EventBridge, Amazon SQS and the other services a
//! target lives in on one engine, and the queue fixtures) is
//! `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};

use crate::target_dispatch::{emulator, events, given_queue, Emulator};

/// The rule every row below writes its targets on.
const RULE: &str = "template-refusal";

/// The `Id` of the target the rule already carries before the refused call.
const KEPT_ID: &str = "kept";

/// The `Id` of the entry whose template states no document.
const OFFENDING_ID: &str = "offending";

/// The paths the templates below fill from: the members the published event
/// carries in its detail (`target_dispatch`'s `DETAIL`).
fn paths() -> Value {
    json!({ "who": "$.detail.orderId", "amount": "$.detail.amount" })
}

/// The wire error code (`__type`), without its namespace; the empty string on a
/// success.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The `message` member of a failure body.
fn message(body: &Value) -> &str {
    body.get("message").and_then(Value::as_str).unwrap_or_default()
}

/// One entry rendering its input through `template`, on the queue `arn`.
fn transforming(id: &str, arn: &str, template: &str) -> Value {
    json!({
        "Id": id,
        "Arn": arn,
        "InputTransformer": { "InputPathsMap": paths(), "InputTemplate": template },
    })
}

/// A rule matching the published event, already carrying one target on the queue
/// `arn` — the target every refused call below must leave untouched.
async fn given_rule_with_a_kept_target(emulator: &Emulator, case: &str, arn: &str) {
    let pattern = json!({ "source": [crate::target_dispatch::SOURCE] }).to_string();
    let (status, body) = events(
        emulator,
        "PutRule",
        &json!({ "Name": RULE, "EventPattern": pattern, "State": "ENABLED" }),
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: PutRule answered {status} {body}");
    let (status, body) = events(
        emulator,
        "PutTargets",
        &json!({ "Rule": RULE, "Targets": [{ "Id": KEPT_ID, "Arn": arn }] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the first PutTargets answered {status} {body}"
    );
}

/// The ids the rule carries, as `ListTargetsByRule` pages through them.
async fn stored_ids(emulator: &Emulator, case: &str) -> Vec<String> {
    let (status, listed) = events(emulator, "ListTargetsByRule", &json!({ "Rule": RULE })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule answered {status} {listed}"
    );
    listed["Targets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|target| target["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// RULE: one entry whose template states no document refuses the whole request, so
/// the entries beside it — each stating a document of its own — are not installed
/// either, and the rule carries exactly what it carried before the call.
///
/// The rows differ along WHERE in the list the offending entry travels (first, in
/// the middle, last, and alone among several that state documents), along the form
/// of the template that states none (a bare sentence, a structure never closed, a
/// placeholder where an object's key stands, a document with text after it), and
/// along whose placeholders it names (the caller's own map, the reserved namespace
/// EventBridge fills itself) — so the whole-request refusal is asserted for the
/// class rather than for one arrangement of it.
#[tokio::test]
async fn one_bad_template_refuses_the_whole_request() {
    // (case, the template that states no document, the ids the request sends in
    // their own order — `OFFENDING_ID` is the entry carrying that template and
    // every other id states `{"who": <who>}`)
    let rows = [
        (
            "a bare sentence, sent first",
            "shipment <who> weighing <amount>",
            vec![OFFENDING_ID, "states-a-document"],
        ),
        (
            "a bare sentence splicing a reserved placeholder, sent last",
            "matched by <aws.events.rule-name> just now",
            vec!["states-a-document", OFFENDING_ID],
        ),
        (
            "a structure never closed, sent in the middle",
            "{\"who\": <who>, \"n\": [<amount>",
            vec!["first-document", OFFENDING_ID, "last-document"],
        ),
        (
            // "The placeholder cannot be used as an object key"
            // (`InputTransformer$InputTemplate`).
            "a placeholder where an object's key stands, among four entries",
            "{<who>: 1}",
            vec![
                "first-document",
                "second-document",
                "third-document",
                OFFENDING_ID,
            ],
        ),
        (
            "a document with bare text after it, sent first of three",
            "{\"who\": <who>} shipped",
            vec![OFFENDING_ID, "first-document", "second-document"],
        ),
        (
            // The offending entry would REPLACE the target the rule holds under
            // this id, so a request that stored it would also have destroyed a
            // working target — and the entry beside it must not land either.
            "a bare sentence upserting the id the rule already holds",
            "shipment <who> weighing <amount>",
            vec![KEPT_ID, "states-a-document"],
        ),
    ];

    for (index, (case, template, ids)) in rows.into_iter().enumerate() {
        let emulator = emulator();
        let (_, kept_arn) = given_queue(&emulator, &format!("refusal-kept-{index}")).await;
        let (_, arn) = given_queue(&emulator, &format!("refusal-target-{index}")).await;
        given_rule_with_a_kept_target(&emulator, case, &kept_arn).await;

        let offending = ids
            .iter()
            .position(|id| *id == OFFENDING_ID || *id == KEPT_ID)
            .unwrap_or_default();
        let targets: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(position, id)| {
                let written = if position == offending {
                    template
                } else {
                    "{\"who\": <who>}"
                };
                transforming(id, &arn, written)
            })
            .collect();
        let offending_id = ids[offending];

        let (status, body) = events(
            &emulator,
            "PutTargets",
            &json!({ "Rule": RULE, "Targets": targets }),
        )
        .await;

        assert_eq!(
            status, 400,
            "case {case:?}: expected the template {template:?} to refuse the request, got {status} \
             {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        let head = format!("Invalid InputTemplate for target {offending_id} : [Source: (String)\"");
        assert!(
            message(&body).starts_with(&head),
            "case {case:?}: expected a message beginning {head:?}, got {body}"
        );
        let ids = stored_ids(&emulator, case).await;
        assert_eq!(
            ids,
            vec![KEPT_ID.to_string()],
            "case {case:?}: a refused request installs none of its entries, got {ids:?}"
        );
    }
}

/// RULE: the account the refusal carries is the PARSER's, so a template whose very
/// first character can begin no JSON value stopped being a document at the head of
/// the text — line 1, column 1 — which is the whole message a client reads, the
/// template quoted back with each placeholder standing for what would fill it.
///
/// The rows differ along whether the template carries placeholders of the caller's
/// own map, one of the reserved namespace, or none at all, so the quoted text is
/// shown to be read off the template rather than echoed from the request.
#[tokio::test]
async fn the_refusal_states_the_whole_parser_account() {
    // (case, the template, the text a parser reads it as)
    let rows = [
        (
            "a bare sentence splicing the caller's own placeholders",
            "shipment <who> weighing <amount>",
            "shipment null weighing null",
        ),
        (
            "a bare sentence splicing a reserved placeholder",
            "matched by <aws.events.rule-name> just now",
            "matched by null just now",
        ),
        (
            "a bare sentence carrying no placeholder at all",
            "whatever the event says",
            "whatever the event says",
        ),
    ];

    for (index, (case, template, read)) in rows.into_iter().enumerate() {
        let emulator = emulator();
        let (_, kept_arn) = given_queue(&emulator, &format!("account-kept-{index}")).await;
        let (_, arn) = given_queue(&emulator, &format!("account-target-{index}")).await;
        given_rule_with_a_kept_target(&emulator, case, &kept_arn).await;

        let (status, body) = events(
            &emulator,
            "PutTargets",
            &json!({
                "Rule": RULE,
                "Targets": [transforming(OFFENDING_ID, &arn, template)],
            }),
        )
        .await;

        assert_eq!(
            status, 400,
            "case {case:?}: expected the template {template:?} to be refused, got {status} {body}"
        );
        let expected = format!(
            "Invalid InputTemplate for target {OFFENDING_ID} : [Source: (String)\"{read}\"; \
             line: 1, column: 1]."
        );
        assert_eq!(
            message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {body}"
        );
        let ids = stored_ids(&emulator, case).await;
        assert_eq!(
            ids,
            vec![KEPT_ID.to_string()],
            "case {case:?}: a refused request installs nothing, got {ids:?}"
        );
    }
}
