// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH resources an asynchronous-invocation configuration may name as
//! its destination, and in WHICH of its two slots.
//!
//! RULE: an asynchronous-invocation destination is a resource Lambda writes one invocation
//! record to, and the kinds it writes to are enumerated on the member itself —
//! `FunctionEventInvokeConfig$DestinationConfig`: "Function - The Amazon Resource Name (ARN) of
//! a Lambda function. Queue - The ARN of a standard SQS queue. Bucket - The ARN of an Amazon S3
//! bucket. Topic - The ARN of a standard SNS topic. Event Bus - The ARN of an Amazon
//! EventBridge event bus", with the one slot restriction the same member states: "S3 buckets
//! are supported only for on-failure destinations. To retain records of successful invocations,
//! use another destination type"
//! (`smithy_query(query="doc", shape="FunctionEventInvokeConfig", member="DestinationConfig")`).
//! So `PutFunctionEventInvokeConfig` and `UpdateFunctionEventInvokeConfig` refuse a
//! configuration naming a resource of any other service, a FIFO queue or FIFO topic (the
//! non-standard variant of the two kinds documented as standard), or an Amazon S3 bucket in the
//! on-success slot, with the modelled `InvalidParameterValueException` (HTTP 400, `$.Type`
//! `User`, `smithy_query(query="operation", operation="PutFunctionEventInvokeConfig,\
//! UpdateFunctionEventInvokeConfig")`) carrying the configuration the request stated quoted
//! whole — and nothing is written, so the qualifier is left holding NO configuration at all,
//! which `GetFunctionEventInvokeConfig` reports as the function that has no event invoke
//! config.
//!
//! The rows differ along what the rule generalises over: the KIND of resource named (each of
//! the five the member enumerates, three resources of services no record is delivered to,
//! three OTHER resources of the services whose kinds are delivered to — a layer version, a
//! rule, a subscription — and the Kafka topic the shared `DestinationArn` pattern admits for an
//! event source mapping), the
//! SLOT it is named in, whether the resource is the FIFO or the standard variant of its
//! service, and whether the other slot is stated beside it. Every row drives real HTTP requests
//! through the router and reads the configuration back through
//! `GetFunctionEventInvokeConfig`, so a refusal that nevertheless wrote — and an acceptance
//! that did not — fails here.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// How this resource is addressed and how its `FunctionArn` is formed are the same here as in
// the suite that covers the resource as a whole, so the two modules cannot drift on them.
use crate::event_invoke_config::{config_uri, configured_arn};
use crate::event_source_mappings::{
    call, create_function, refusal_message, router_on, Answer,
};

/// The modelled error a configuration naming a destination no record reaches is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The modelled error a read of a configuration no qualifier holds is refused with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The class AWS marks a refusal of the caller's own request with.
const USER_FAULT: &str = "User";

/// One destination per KIND the member enumerates.
const QUEUE: &str = "arn:aws:sqs:us-east-1:000000000000:async-records";
/// See [`QUEUE`].
const TOPIC: &str = "arn:aws:sns:us-east-1:000000000000:async-records";
/// See [`QUEUE`].
const BUS: &str = "arn:aws:events:us-east-1:000000000000:event-bus/async-records";
/// See [`QUEUE`].
const FUNCTION_DESTINATION: &str = "arn:aws:lambda:us-east-1:000000000000:function:async-records";
/// See [`QUEUE`]: a bucket's ARN names no Region and no account.
const BUCKET: &str = "arn:aws:s3:::async-records";
/// See [`QUEUE`]: the bucket a record is written INSIDE, named by the prefix it is written
/// under — the bucket's own ARN either way.
const BUCKET_PREFIX: &str = "arn:aws:s3:::async-records/records/";
/// See [`QUEUE`]: a function named by one of its versions, which is a function all the same.
const FUNCTION_VERSION: &str = "arn:aws:lambda:us-east-1:000000000000:function:async-records:1";

/// The FIFO variant of the two kinds documented as the STANDARD resource of their service,
/// named as Amazon SQS and Amazon SNS require a FIFO resource to be named.
const FIFO_QUEUE: &str = "arn:aws:sqs:us-east-1:000000000000:async-records.fifo";

/// Resources of services no invocation record is delivered to.
const DATA_STREAM: &str = "arn:aws:kinesis:us-east-1:000000000000:stream/async-records";
/// See [`DATA_STREAM`].
const TABLE: &str = "arn:aws:dynamodb:us-east-1:000000000000:table/async-records";
/// See [`DATA_STREAM`]: a resource whose ARN's resource half is colon-separated.
const LOG_GROUP: &str = "arn:aws:logs:us-east-1:000000000000:log-group:/aws/lambda/async-records";
/// See [`DATA_STREAM`]: the one non-ARN form the shared `DestinationArn` pattern admits, which
/// is a destination of an event source mapping's cluster and of nothing else.
const KAFKA_TOPIC: &str = "kafka://async-records";

/// ANOTHER resource of a service whose enumerated kind IS delivered to: a Lambda layer version
/// is no function, an EventBridge rule is no event bus, and an Amazon SNS subscription is no
/// topic — the member enumerates the kind and not the service.
const LAYER_VERSION: &str = "arn:aws:lambda:us-east-1:000000000000:layer:async-records:1";
/// See [`LAYER_VERSION`].
const RULE: &str = "arn:aws:events:us-east-1:000000000000:rule/async-records";
/// See [`LAYER_VERSION`].
const SUBSCRIPTION: &str =
    "arn:aws:sns:us-east-1:000000000000:async-records:11111111-2222-3333-4444-555555555555";

/// Lambda alone: the rule is about what the control plane refuses, so nothing the ARNs name
/// has to exist.
fn emulator() -> MultiServiceRouter {
    router_on(&Arc::new(engine::InMemoryEngine::new()))
}

/// `PutFunctionEventInvokeConfig` on the unpublished version of `function`.
async fn put_config(router: &MultiServiceRouter, function: &str, body: &Value) -> Answer {
    call(router, "PUT", &config_uri(function, None), body).await
}

/// `UpdateFunctionEventInvokeConfig` on the unpublished version of `function`.
async fn update_config(router: &MultiServiceRouter, function: &str, body: &Value) -> Answer {
    call(router, "POST", &config_uri(function, None), body).await
}

/// `GetFunctionEventInvokeConfig` on the unpublished version of `function`.
async fn get_config(router: &MultiServiceRouter, function: &str) -> Answer {
    call(router, "GET", &config_uri(function, None), &Value::Null).await
}

/// What ONE slot of a request's `DestinationConfig` states: the slot is absent from the
/// request altogether (`None`), or stated with the destination given (`Some(arn)`).
type Slot = Option<&'static str>;

/// One row: the destinations a configuration states, and whether the pair is refused.
struct Row {
    case: &'static str,
    on_success: Slot,
    on_failure: Slot,
    refused: bool,
}

/// The rows: see the module docs.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue on failure and a topic on success",
            on_success: Some(TOPIC),
            on_failure: Some(QUEUE),
            refused: false,
        },
        Row {
            case: "an event bus on success",
            on_success: Some(BUS),
            on_failure: None,
            refused: false,
        },
        Row {
            case: "a function on success",
            on_success: Some(FUNCTION_DESTINATION),
            on_failure: None,
            refused: false,
        },
        Row {
            case: "a bucket on failure, the slot it is supported in",
            on_success: None,
            on_failure: Some(BUCKET),
            refused: false,
        },
        Row {
            case: "a bucket on success, the slot it is not supported in",
            on_success: Some(BUCKET),
            on_failure: None,
            refused: true,
        },
        Row {
            case: "a bucket on success beside a queue on failure",
            on_success: Some(BUCKET),
            on_failure: Some(QUEUE),
            refused: true,
        },
        Row {
            case: "a bucket in both slots",
            on_success: Some(BUCKET),
            on_failure: Some(BUCKET),
            refused: true,
        },
        Row {
            case: "a FIFO queue on failure",
            on_success: None,
            on_failure: Some(FIFO_QUEUE),
            refused: true,
        },
        Row {
            case: "a data stream on failure, which no record is delivered to",
            on_success: None,
            on_failure: Some(DATA_STREAM),
            refused: true,
        },
        Row {
            case: "a table on success, which no record is delivered to",
            on_success: Some(TABLE),
            on_failure: None,
            refused: true,
        },
        Row {
            case: "a log group on failure, whose resource half is colon-separated",
            on_success: None,
            on_failure: Some(LOG_GROUP),
            refused: true,
        },
        Row {
            case: "a Kafka topic on failure, which is no resource of any service",
            on_success: None,
            on_failure: Some(KAFKA_TOPIC),
            refused: true,
        },
        Row {
            case: "a topic on success beside a data stream on failure",
            on_success: Some(TOPIC),
            on_failure: Some(DATA_STREAM),
            refused: true,
        },
        Row {
            case: "a layer version on failure, which is no function",
            on_success: None,
            on_failure: Some(LAYER_VERSION),
            refused: true,
        },
        Row {
            case: "a rule on success, which is no event bus",
            on_success: Some(RULE),
            on_failure: None,
            refused: true,
        },
        Row {
            case: "a subscription on failure, which is no topic",
            on_success: None,
            on_failure: Some(SUBSCRIPTION),
            refused: true,
        },
        Row {
            case: "a qualified function on success, which is a function all the same",
            on_success: Some(FUNCTION_VERSION),
            on_failure: None,
            refused: false,
        },
        Row {
            case: "a bucket with a prefix on failure, which is the bucket's own ARN",
            on_success: None,
            on_failure: Some(BUCKET_PREFIX),
            refused: false,
        },
    ]
}

impl Row {
    /// The `DestinationConfig` this row states.
    fn destination_config(&self) -> Value {
        let mut config = json!({});
        if let Some(destination) = self.on_success {
            config["OnSuccess"] = json!({ "Destination": destination });
        }
        if let Some(destination) = self.on_failure {
            config["OnFailure"] = json!({ "Destination": destination });
        }
        config
    }

    /// The request body this row states, which is the configuration and nothing else.
    fn body(&self) -> Value {
        json!({ "DestinationConfig": self.destination_config() })
    }

    /// The whole refusal this row earns: the fixed text with the configuration the request
    /// stated quoted whole — a slot the request did not state written as holding nothing, and
    /// a stated slot as its own structure carrying the destination it carried.
    fn refusal(&self) -> String {
        let quoted = |member: &str, slot: Slot| match slot {
            None => "null".to_string(),
            Some(destination) => format!("{member}(destination={destination})"),
        };
        format!(
            "The provided destination config DestinationConfig(onSuccess={}, onFailure={}) is \
             invalid.",
            quoted("OnSuccess", self.on_success),
            quoted("OnFailure", self.on_failure)
        )
    }
}

/// Assert `answer` is the modelled refusal of `row`'s configuration.
fn assert_refused(case: &str, label: &str, row: &Row, answer: &Answer) {
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: {label} names a destination no record is delivered to, so it must \
         answer 400, got {} {}",
        answer.status,
        answer.text()
    );
    let code = answer.error_code();
    assert!(
        code.contains(INVALID_PARAMETER),
        "case {case:?}: {label} must be refused {INVALID_PARAMETER}, got {code:?}"
    );
    let expected = row.refusal();
    let message = refusal_message(answer).unwrap_or_default();
    assert_eq!(
        message, expected,
        "case {case:?}: expected {label} to be refused {expected:?}, got {message:?}"
    );
    assert_eq!(
        answer.string("Type").as_deref(),
        Some(USER_FAULT),
        "case {case:?}: {label} must be marked as the caller's own fault, got {}",
        answer.text()
    );
}

/// The destination the configuration `answer` reports in each slot.
fn reported(answer: &Answer) -> (Option<String>, Option<String>) {
    let read = |slot: &str| {
        answer
            .json()
            .pointer(&format!("/DestinationConfig/{slot}/Destination"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    (read("OnSuccess"), read("OnFailure"))
}

/// RULE: a put naming a destination no invocation record is delivered to — in the slot it was
/// named in — answers the modelled 400 quoting the configuration whole and writes nothing, so
/// the qualifier still holds no configuration at all; one naming only kinds that slot takes is
/// served and reports them back.
#[tokio::test]
async fn a_put_naming_an_undeliverable_destination_writes_nothing() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let function = format!("eic-destination-put-{index}");
        create_function(&router, &function).await;

        let answer = put_config(&router, &function, &row.body()).await;
        let read = get_config(&router, &function).await;

        if !row.refused {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: the configuration names only kinds its slots take, so the put \
                 must be served, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                read.status,
                200,
                "case {case:?}: the stored configuration must be readable back, got {} {}",
                read.status,
                read.text()
            );
            assert_eq!(
                reported(&read),
                (
                    row.on_success.map(str::to_string),
                    row.on_failure.map(str::to_string)
                ),
                "case {case:?}: the stored configuration must report the destinations the put \
                 stated, got {}",
                read.text()
            );
            continue;
        }

        assert_refused(case, "the put", row, &answer);

        // The cascade: the refused put wrote nothing, so the read is the modelled not-found
        // naming the qualified function rather than a configuration the refusal stored.
        assert_eq!(
            read.status,
            404,
            "case {case:?}: a refused put must leave the qualifier holding nothing, got {} {}",
            read.status,
            read.text()
        );
        let read_code = read.error_code();
        assert!(
            read_code.contains(NOT_FOUND),
            "case {case:?}: the read must be refused {NOT_FOUND}, got {read_code:?}"
        );
        let expected = format!(
            "The function {} doesn't have an EventInvokeConfig",
            configured_arn(&function, None)
        );
        let read_message = refusal_message(&read).unwrap_or_default();
        assert_eq!(
            read_message, expected,
            "case {case:?}: expected the read to be refused {expected:?}, got {read_message:?}"
        );
        assert_eq!(
            read.string("Type").as_deref(),
            Some(USER_FAULT),
            "case {case:?}: the read's refusal must be marked as the caller's own fault, got {}",
            read.text()
        );
    }
}

/// RULE: the same holds for `UpdateFunctionEventInvokeConfig` — a destination the slot does not
/// take is refused with that same sentence and the configuration keeps the destinations it
/// held.
#[tokio::test]
async fn an_update_naming_an_undeliverable_destination_changes_nothing() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let function = format!("eic-destination-update-{index}");
        create_function(&router, &function).await;

        // The configuration starts out holding a destination in each slot that that slot
        // takes, so a refused update is visible as the pair that is STILL held afterwards.
        let seeded = put_config(
            &router,
            &function,
            &json!({
                "DestinationConfig": {
                    "OnSuccess": { "Destination": TOPIC },
                    "OnFailure": { "Destination": QUEUE },
                }
            }),
        )
        .await;
        assert_eq!(
            seeded.status,
            200,
            "case {case:?}: the seed put must be served, got {} {}",
            seeded.status,
            seeded.text()
        );

        let answer = update_config(&router, &function, &row.body()).await;
        if !row.refused {
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: the update names only kinds its slots take, so it must be \
                 served, got {} {}",
                answer.status,
                answer.text()
            );
            continue;
        }

        assert_refused(case, "the update", row, &answer);
        let read = get_config(&router, &function).await;
        assert_eq!(
            reported(&read),
            (Some(TOPIC.to_string()), Some(QUEUE.to_string())),
            "case {case:?}: a refused update must leave the held destinations alone, got {}",
            read.text()
        );
    }
}
