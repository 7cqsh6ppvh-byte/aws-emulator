// SPDX-License-Identifier: CC0-1.0

//! What an `InputTransformer` splices into one of its template's OWN STRING
//! LITERALS, end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`
//! with Amazon SQS on the same engine — so every rendering is read where a
//! consumer reads it: off the message on the target queue, and off the dead letter
//! when the rendering is no input a target may be handed.
//!
//! The RULE asserted here: a placeholder standing inside a structured template's
//! own string literal whose selected value has no reading as a JSON string — an
//! object, an array — is filled with that value's compact JSON TEXT, spliced in
//! VERBATIM: a substitution re-reads nothing and re-quotes nothing, so the
//! document lands between the template's own quote characters as it stands. The
//! payload so rendered is handed to the target only when it is itself a JSON
//! document; a rendering that is not one is never handed over — the invocation
//! fails under `INVALID_JSON`, the target receives nothing, and the rendered
//! payload (not the event envelope) goes to the target's `DeadLetterConfig` queue
//! carrying `RULE_ARN`, `TARGET_ARN`, `ERROR_CODE` and `ERROR_MESSAGE`. The
//! template keeps being ACCEPTED by `PutTargets`: the model declares no
//! delivery-time validation for it, so the refusal belongs to the delivery.
//!
//! The table spans the class rather than one case: the rows differ along WHAT the
//! spliced container carries — an object of strings, a nested object, an array of
//! strings, an array of numbers, an empty array, an empty object — which is what
//! decides whether the verbatim splice leaves a JSON document at all (a quote
//! character of the spliced document ends the template's own string), and so
//! whether the delivery is made or dead-lettered.
//!
//! The harness (the router with EventBridge and Amazon SQS on one engine, and the
//! queue and rule fixtures) is `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{
    rule_arn, DEFAULT_EVENT_BUS_NAME, INPUT_IS_NOT_JSON, INVALID_JSON, InvocationOutcome,
};

use crate::target_dispatch::{
    drain, emulator, events, given_queue, given_rule, invocations, publish_details, REGION,
};

/// The rule every test below publishes through.
const RULE: &str = "transformer-splice";

/// The paths every template below fills from: the containers the rows splice, and
/// the number a well-formed member of the same template carries.
fn paths() -> Value {
    json!({
        "order": "$.detail.order",
        "nested": "$.detail.nested",
        "ids": "$.detail.ids",
        "counts": "$.detail.counts",
        "none": "$.detail.none",
        "empty": "$.detail.empty",
        "n": "$.detail.n",
    })
}

/// The `Detail` the rows transform, with `n` counting the publication so each
/// event is its own.
fn detail(n: u32) -> String {
    json!({
        "order": { "id": "o-17", "qty": 3 },
        "nested": { "order": { "id": "o-17" }, "tags": ["a"] },
        "ids": ["o-17", "o-18"],
        "counts": [1, 2],
        "none": [],
        "empty": {},
        "n": n,
    })
    .to_string()
}

/// The value `path` selects out of [`detail`], as its own JSON — so what a row
/// expects is computed from the event the test published rather than written out.
fn published(n: u32, member: &str) -> Value {
    let detail: Value = serde_json::from_str(&detail(n)).expect("the detail is JSON");
    detail[member].clone()
}

/// One row of the table: the member of [`detail`] the template splices into one of
/// its own string literals, and whether the rendering that leaves is a JSON
/// document — which is the only thing that decides the delivery.
struct Row {
    case: &'static str,
    member: &'static str,
    renders_a_document: bool,
}

/// A container spliced into one of a structured template's own string literals is
/// spliced as the compact JSON it is, so the rendering is handed over only where
/// those characters leave a JSON document and is dead-lettered otherwise.
#[tokio::test]
async fn a_container_in_a_quoted_template_string_is_spliced_as_its_own_json() {
    let rows = [
        Row {
            // An object's member names are quoted, so the splice ends the
            // template's own string at the first of them.
            case: "an object of strings and numbers",
            member: "order",
            renders_a_document: false,
        },
        Row {
            case: "an object nesting an object and an array",
            member: "nested",
            renders_a_document: false,
        },
        Row {
            case: "an array of strings",
            member: "ids",
            renders_a_document: false,
        },
        Row {
            // A container carrying no quote of its own splices characters the
            // template's string can hold, so the rendering IS a document.
            case: "an array of numbers",
            member: "counts",
            renders_a_document: true,
        },
        Row {
            case: "an empty array",
            member: "none",
            renders_a_document: true,
        },
        Row {
            case: "an empty object",
            member: "empty",
            renders_a_document: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let (target_url, target_arn) =
            given_queue(&emulator, &format!("splice-target-{index}")).await;
        let (dead_letter_url, dead_letter_arn) =
            given_queue(&emulator, &format!("splice-dlq-{index}")).await;
        // The template carries the placeholder inside one of its own string
        // literals, beside a member that is well formed whatever is spliced.
        let template = format!("{{\"q\":\"<{}>\",\"n\":<n>}}", row.member);
        given_rule(
            &emulator,
            RULE,
            json!([{
                "Id": "spliced",
                "Arn": target_arn,
                "DeadLetterConfig": { "Arn": dead_letter_arn },
                "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 60 },
                "InputTransformer": {
                    "InputPathsMap": paths(),
                    "InputTemplate": template,
                },
            }]),
        )
        .await;

        publish_details(&emulator, &[detail(1)]).await;

        // What the verbatim splice renders, built from the event this test
        // published: the selected value's compact JSON between the template's own
        // quotes.
        let expected = format!(
            "{{\"q\":\"{}\",\"n\":{}}}",
            published(1, row.member),
            published(1, "n")
        );
        let handed_over: Vec<String> = drain(&emulator, &target_url)
            .await
            .iter()
            .map(|message| message["Body"].as_str().unwrap_or_default().to_string())
            .collect();
        let dead_lettered = drain(&emulator, &dead_letter_url).await;
        let outcome = invocations(&emulator)
            .first()
            .map(|(_, _, outcome)| outcome.clone())
            .unwrap_or_else(|| panic!("case {case:?}: no handover was recorded"));

        if row.renders_a_document {
            assert_eq!(
                handed_over,
                vec![expected.clone()],
                "case {case:?}: expected {template:?} to deliver {expected:?}, got {handed_over:?}"
            );
            assert_eq!(
                outcome,
                InvocationOutcome::Invoked,
                "case {case:?}: expected the rendering to be handed over, got {outcome:?}"
            );
            assert!(
                dead_lettered.is_empty(),
                "case {case:?}: a rendering that is JSON is delivered, not dead-lettered, got \
                 {dead_lettered:?}"
            );
            continue;
        }

        assert!(
            serde_json::from_str::<Value>(&expected).is_err(),
            "case {case:?}: this row's rendering {expected:?} is no JSON document"
        );
        assert!(
            handed_over.is_empty(),
            "case {case:?}: a rendering that is no JSON document is never handed over, got \
             {handed_over:?}"
        );
        assert_eq!(
            outcome,
            InvocationOutcome::Failed {
                code: INVALID_JSON.to_string(),
                message: INPUT_IS_NOT_JSON.to_string(),
            },
            "case {case:?}: expected the invocation to fail on its own input, got {outcome:?}"
        );
        assert_eq!(
            dead_lettered.len(),
            1,
            "case {case:?}: expected one dead letter on the target's queue, got {dead_lettered:?}"
        );
        let dead_letter = &dead_lettered[0];
        let body = dead_letter["Body"].as_str().unwrap_or_default();
        assert_eq!(
            body, expected,
            "case {case:?}: expected the rendered payload on the dead letter, got {body:?}"
        );
        // (the attribute, what it must carry)
        let attributes = [
            ("ERROR_CODE", INVALID_JSON.to_string()),
            ("ERROR_MESSAGE", INPUT_IS_NOT_JSON.to_string()),
            ("RULE_ARN", rule_arn(REGION, DEFAULT_EVENT_BUS_NAME, RULE)),
            ("TARGET_ARN", target_arn.clone()),
        ];
        for (name, carried) in attributes {
            let actual = dead_letter["MessageAttributes"][name]["StringValue"]
                .as_str()
                .unwrap_or_default();
            assert_eq!(
                actual, carried,
                "case {case:?}: expected the dead letter's {name} to be {carried:?}, got \
                 {actual:?} in {dead_letter:?}"
            );
        }
    }
}

/// The two halves of ONE rule: the target whose template splices the object into a
/// quoted string is dead-lettered while its sibling, whose template takes the same
/// object unquoted, receives the rendering — and re-putting the broken target with
/// the unquoted template makes the SAME queue receive it, no replacement of the
/// target or the rule needed.
#[tokio::test]
async fn a_spliced_document_dead_letters_only_its_own_target_and_a_repair_restores_it() {
    let case = "one rule with a quoted and an unquoted object placeholder";
    let emulator = emulator();
    let (bad_url, bad_arn) = given_queue(&emulator, "splice-bad").await;
    let (good_url, good_arn) = given_queue(&emulator, "splice-good").await;
    let (dead_letter_url, dead_letter_arn) = given_queue(&emulator, "splice-shared-dlq").await;
    let quoted = "{\"objq\":\"<order>\",\"n\":<n>}";
    let unquoted = "{\"obj\":<order>,\"n\":<n>}";
    let retry = json!({ "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 60 });
    given_rule(
        &emulator,
        RULE,
        json!([
            {
                "Id": "bad",
                "Arn": bad_arn,
                "DeadLetterConfig": { "Arn": dead_letter_arn },
                "RetryPolicy": retry.clone(),
                "InputTransformer": {
                    "InputPathsMap": paths(),
                    "InputTemplate": quoted,
                },
            },
            {
                "Id": "good",
                "Arn": good_arn,
                "DeadLetterConfig": { "Arn": dead_letter_arn },
                "RetryPolicy": retry.clone(),
                "InputTransformer": {
                    "InputPathsMap": paths(),
                    "InputTemplate": unquoted,
                },
            },
        ]),
    )
    .await;

    publish_details(&emulator, &[detail(1)]).await;

    // The sibling whose placeholder stands where a JSON value does receives the
    // object itself: one broken target does not suppress the rule's others.
    let delivered = drain(&emulator, &good_url).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: expected the well-formed sibling to receive the event, got {delivered:?}"
    );
    let rendered: Value = serde_json::from_str(delivered[0]["Body"].as_str().unwrap_or_default())
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the sibling's body is not JSON ({error}): {:?}",
                delivered[0]["Body"]
            )
        });
    assert_eq!(
        rendered["obj"],
        published(1, "order"),
        "case {case:?}: expected the sibling's obj to be the published order, got {rendered}"
    );
    assert_eq!(
        rendered["n"],
        published(1, "n"),
        "case {case:?}: expected the sibling's n to be the published n, got {rendered}"
    );

    let refused = drain(&emulator, &bad_url).await;
    assert!(
        refused.is_empty(),
        "case {case:?}: the target whose rendering is no JSON document receives nothing, got \
         {refused:?}"
    );

    let dead_lettered = drain(&emulator, &dead_letter_url).await;
    assert_eq!(
        dead_lettered.len(),
        1,
        "case {case:?}: expected exactly the refused target's event on the shared dead-letter \
         queue, got {dead_lettered:?}"
    );
    let dead_letter = &dead_lettered[0];
    let body = dead_letter["Body"].as_str().unwrap_or_default();
    assert_eq!(
        body,
        format!(
            "{{\"objq\":\"{}\",\"n\":{}}}",
            published(1, "order"),
            published(1, "n")
        ),
        "case {case:?}: expected the rendered payload on the dead letter, got {body:?}"
    );
    // The dead letter carries the RENDERED payload, not the source envelope, so it
    // names neither the event's source nor its detail.
    for member in ["source", "detail"] {
        assert!(
            !body.contains(&format!("\"{member}\"")),
            "case {case:?}: the dead letter carries the rendering rather than the envelope, got \
             {body:?}"
        );
    }
    // (the attribute, what it must carry)
    for (name, carried) in [
        ("ERROR_CODE", INVALID_JSON.to_string()),
        ("ERROR_MESSAGE", INPUT_IS_NOT_JSON.to_string()),
        ("RULE_ARN", rule_arn(REGION, DEFAULT_EVENT_BUS_NAME, RULE)),
        ("TARGET_ARN", bad_arn.clone()),
    ] {
        let actual = dead_letter["MessageAttributes"][name]["StringValue"]
            .as_str()
            .unwrap_or_default();
        assert_eq!(
            actual, carried,
            "case {case:?}: expected the dead letter's {name} to be {carried:?}, got {actual:?} \
             in {dead_letter:?}"
        );
    }

    // The repair: the SAME target id, re-registered with the placeholder unquoted.
    let (status, answer) = events(
        &emulator,
        "PutTargets",
        &json!({
            "Rule": RULE,
            "Targets": [{
                "Id": "bad",
                "Arn": bad_arn,
                "DeadLetterConfig": { "Arn": dead_letter_arn },
                "RetryPolicy": retry,
                "InputTransformer": {
                    "InputPathsMap": paths(),
                    "InputTemplate": unquoted,
                },
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the repair PutTargets answered {status} {answer}"
    );
    assert_eq!(
        answer["FailedEntryCount"],
        json!(0),
        "case {case:?}: the repair PutTargets reported a failed entry: {answer}"
    );

    publish_details(&emulator, &[detail(2)]).await;

    let repaired = drain(&emulator, &bad_url).await;
    assert_eq!(
        repaired.len(),
        1,
        "case {case:?}: expected the repaired target's own queue to receive the rendering, got \
         {repaired:?}"
    );
    let rendered: Value = serde_json::from_str(repaired[0]["Body"].as_str().unwrap_or_default())
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the repaired body is not JSON ({error}): {:?}",
                repaired[0]["Body"]
            )
        });
    assert_eq!(
        rendered["obj"],
        published(2, "order"),
        "case {case:?}: expected the repaired target to receive the published order, got \
         {rendered}"
    );
    assert_eq!(
        rendered["n"],
        published(2, "n"),
        "case {case:?}: expected the repaired target's n to be the second publication's, got \
         {rendered}"
    );
}
