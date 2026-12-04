// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH resources may be named as a function's dead-letter target —
//! `CreateFunction` and `UpdateFunctionConfiguration`.
//!
//! RULE: a dead-letter target takes the same write an asynchronous-invocation destination
//! does — ONE record per event Lambda gave up on, with no ordering and no deduplication to
//! honour — so it is the STANDARD resource of the services the member enumerates:
//! `DeadLetterConfig$TargetArn` is "The Amazon Resource Name (ARN) of an Amazon SQS queue or
//! Amazon SNS topic" (`smithy_query(query="doc", shape="DeadLetterConfig",
//! member="TargetArn")`), read as `FunctionEventInvokeConfig$DestinationConfig` reads the same
//! two kinds ("Queue - The ARN of a standard SQS queue. Topic - The ARN of a standard SNS
//! topic"). A `DeadLetterConfig` naming a FIFO queue or a FIFO topic — a resource of those two
//! services whose name carries the `.fifo` suffix Amazon SQS and Amazon SNS require of a FIFO
//! resource — is therefore refused `InvalidParameterValueException` (HTTP 400) with the
//! configuration the request carried quoted whole, and nothing is written: a refused create
//! leaves no function at all, and a refused update leaves the stored target as it stood. A
//! standard queue or topic is accepted, and so is a resource of a service with no FIFO variant
//! whatever its name ends with.
//!
//! Every row drives real HTTP requests through the router and reads the outcome back through
//! `GetFunction` / `GetFunctionConfiguration`, so a refusal that nevertheless wrote — and an
//! acceptance that did not — fails here. The rows differ along what the rule generalises over:
//! WHICH service the target belongs to (queue, topic, and a service with no FIFO resource),
//! whether the target is the FIFO or the standard variant of its service, where the suffix
//! sits in the name (at its end, in its middle), which partition the ARN names, and the two
//! ways of naming no target at all (no member, and the empty string the member's pattern
//! admits).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{call, refusal_message, router_on, Answer};
use crate::function_lifecycle::{function_arn, make_activation_due};

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The execution role every function of this suite runs as. No IAM is mounted beside Lambda
/// here, so nothing is known about the role and the grant gate refuses nothing: what each row
/// exercises is the KIND of target alone.
const ROLE: &str = "arn:aws:iam::000000000000:role/dlq-fifo-role";

/// The wire error code of the modelled 400.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The standard queue every update row starts from, so a refused update that nevertheless
/// wrote is visible as a moved target.
const SEED_QUEUE: &str = "arn:aws:sqs:us-east-1:000000000000:dead-letters-seed";

/// One row: the `TargetArn` the request states — `None` for a request stating no
/// `DeadLetterConfig` at all — and whether the rule refuses it.
struct Row {
    case: &'static str,
    target: Option<&'static str>,
    refused: bool,
}

/// The table: one row per way the rule can be exercised.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a FIFO queue",
            target: Some("arn:aws:sqs:us-east-1:000000000000:dead-letters.fifo"),
            refused: true,
        },
        Row {
            case: "a FIFO topic",
            target: Some("arn:aws:sns:us-east-1:000000000000:dead-letters.fifo"),
            refused: true,
        },
        Row {
            case: "a FIFO queue of a partition of its own",
            target: Some("arn:aws-us-gov:sqs:us-gov-west-1:000000000000:dead-letters.fifo"),
            refused: true,
        },
        Row {
            case: "a standard queue",
            target: Some("arn:aws:sqs:us-east-1:000000000000:dead-letters"),
            refused: false,
        },
        Row {
            case: "a standard topic",
            target: Some("arn:aws:sns:eu-west-1:000000000000:dead-letters"),
            refused: false,
        },
        Row {
            // Amazon SQS requires the suffix at the END of a FIFO queue's name, so a name
            // carrying it anywhere else is a standard queue.
            case: "a queue whose name carries the suffix in its middle",
            target: Some("arn:aws:sqs:us-east-1:000000000000:dead-letters.fifo.audit"),
            refused: false,
        },
        Row {
            // A service with no FIFO resource at all has no FIFO variant to be refused for,
            // whatever its resource is named.
            case: "a bucket whose name carries the suffix",
            target: Some("arn:aws:s3:::dead-letters.fifo"),
            refused: false,
        },
        Row {
            // "^(arn:(aws[a-zA-Z-]*)?:[a-z0-9-.]+:.*)|()$" — the empty string the member's
            // pattern admits names no target at all.
            case: "the empty target the pattern admits",
            target: Some(""),
            refused: false,
        },
        Row {
            case: "no dead-letter configuration at all",
            target: None,
            refused: false,
        },
    ]
}

/// The sentence the refusal carries for a row: fixed text with the `DeadLetterConfig` the
/// request stated quoted whole, its one member in the lowerCamel spelling it carries on the
/// wire — the wording this service states for the same error class in its sibling member
/// (`DestinationConfig`).
fn expected_refusal(target: &str) -> String {
    format!("The provided dead letter config DeadLetterConfig(targetArn={target}) is invalid.")
}

/// `CreateFunction` on `name`, stating the row's `DeadLetterConfig` when it has one.
async fn create_function_with(
    router: &MultiServiceRouter,
    name: &str,
    target: Option<&str>,
) -> Answer {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": "index.handler",
        "Code": { "ZipFile": "" },
    });
    if let Some(target) = target {
        body["DeadLetterConfig"] = json!({ "TargetArn": target });
    }
    call(router, "POST", FUNCTIONS_URI, &body).await
}

/// `UpdateFunctionConfiguration` on `name`.
async fn update_configuration(router: &MultiServiceRouter, name: &str, patch: &Value) -> Answer {
    call(
        router,
        "PUT",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        patch,
    )
    .await
}

/// The `DeadLetterConfig$TargetArn` the configuration of `name` reports, or `None` when it
/// reports no dead-letter configuration at all.
async fn stored_target(router: &MultiServiceRouter, case: &str, name: &str) -> Option<String> {
    let reading = call(
        router,
        "GET",
        &format!("{FUNCTIONS_URI}/{name}/configuration"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        reading.status,
        200,
        "case {case:?}: expected HTTP 200 from GetFunctionConfiguration, got {} {}",
        reading.status,
        reading.text()
    );
    reading
        .json()
        .get("DeadLetterConfig")
        .and_then(|config| config.get("TargetArn"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Assert that `answer` is the modelled 400 carrying exactly the sentence the target earns.
fn assert_refused(case: &str, operation: &str, answer: &Answer, target: &str) {
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: expected 400 from {operation}, got {} {}",
        answer.status,
        answer.text()
    );
    let code = answer.error_code();
    assert!(
        code.ends_with(INVALID_PARAMETER),
        "case {case:?}: expected {INVALID_PARAMETER} from {operation}, got {code:?}"
    );
    let expected = expected_refusal(target);
    let message = refusal_message(answer);
    assert_eq!(
        message.as_deref(),
        Some(expected.as_str()),
        "case {case:?}: expected {operation} to answer {expected:?}, got {message:?}"
    );
}

/// A create naming a FIFO dead-letter target is refused and stores no function at all; one
/// naming a target a failed invocation's event can reach stores it.
#[tokio::test]
async fn a_create_refuses_a_fifo_dead_letter_target_and_stores_nothing() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let function = format!("dlq-fifo-create-{index}");
        let answer = create_function_with(&router, &function, row.target).await;

        if row.refused {
            let target = row.target.expect("a refused row names a target");
            assert_refused(case, "CreateFunction", &answer, target);
            // The refusal is instead of the function, not beside it.
            let reading = call(
                &router,
                "GET",
                &format!("{FUNCTIONS_URI}/{function}"),
                &Value::Null,
            )
            .await;
            assert_eq!(
                reading.status,
                404,
                "case {case:?}: a refused create must store no function, got {} {}",
                reading.status,
                reading.text()
            );
            let expected = format!("Function not found: {}", function_arn(&function));
            let message = refusal_message(&reading);
            assert_eq!(
                message.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?} from GetFunction, got {message:?}"
            );
            continue;
        }

        assert_eq!(
            answer.status,
            201,
            "case {case:?}: expected 201 from CreateFunction, got {} {}",
            answer.status,
            answer.text()
        );
        // Round trip: what the create stored is what the configuration reports.
        let held = stored_target(&router, case, &function).await;
        let expected = row.target.map(str::to_string);
        assert_eq!(
            held, expected,
            "case {case:?}: expected the stored TargetArn {expected:?}, got {held:?}"
        );
    }
}

/// An update naming a FIFO dead-letter target is refused and leaves the stored target exactly
/// as it stood; one naming a target a failed invocation's event can reach replaces it.
#[tokio::test]
async fn an_update_refuses_a_fifo_dead_letter_target_and_changes_nothing() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(&engine);
        let function = format!("dlq-fifo-update-{index}");
        let created = create_function_with(&router, &function, Some(SEED_QUEUE)).await;
        assert_eq!(
            created.status,
            201,
            "case {case:?}: the seed create must succeed, got {} {}",
            created.status,
            created.text()
        );
        // A function is not modifiable until it has finished being created, so the row starts
        // from the settled record a caller that waited would see.
        make_activation_due(&engine);

        // A row stating no configuration at all has nothing for an update to state either, so
        // it is driven as the update that states the member with no target inside it: the
        // value that takes the dead-letter queue away.
        let stated = row.target.unwrap_or("");
        let answer = update_configuration(
            &router,
            &function,
            &json!({ "DeadLetterConfig": { "TargetArn": stated } }),
        )
        .await;

        if row.refused {
            assert_refused(case, "UpdateFunctionConfiguration", &answer, stated);
            let held = stored_target(&router, case, &function).await;
            assert_eq!(
                held.as_deref(),
                Some(SEED_QUEUE),
                "case {case:?}: a refused update must leave the stored target as it stood, got \
                 {held:?}"
            );
            continue;
        }

        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected 200 from UpdateFunctionConfiguration, got {} {}",
            answer.status,
            answer.text()
        );
        let held = stored_target(&router, case, &function).await;
        let expected = Some(stated.to_string());
        assert_eq!(
            held, expected,
            "case {case:?}: expected the stored TargetArn {expected:?}, got {held:?}"
        );
    }
}
