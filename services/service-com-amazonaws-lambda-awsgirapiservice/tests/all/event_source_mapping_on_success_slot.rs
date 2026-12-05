// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH SLOT of a `DestinationConfig` an event source mapping takes.
//!
//! RULE: a mapping's destination configuration records the batch Lambda GAVE UP on, so only
//! its on-failure slot configures a mapping: `DestinationConfig$OnSuccess` is "the destination
//! configuration for successful invocations. Not supported in `CreateEventSourceMapping` or
//! `UpdateEventSourceMapping`", and the slot structure repeats it — "`OnSuccess` is not
//! supported in `CreateEventSourceMapping` or `UpdateEventSourceMapping` requests"
//! (`smithy_query(query="shape", shape="DestinationConfig,OnSuccess")`). So both calls that
//! state a mapping's destinations refuse a request stating that slot with the modelled
//! `InvalidParameterValueException` (HTTP 400, `$.Type` `User`,
//! `smithy_query(query="operation", operation="CreateEventSourceMapping,\
//! UpdateEventSourceMapping")`), creating and changing nothing — so the (source, function) pair
//! the refused create named is still free for the mapping a client really meant.
//!
//! The rows differ along what the rule generalises over: WHAT the on-success slot states (a
//! queue, a topic, a bucket, the Kafka topic the member's own pattern admits, the empty
//! destination that takes one away, and no `Destination` member at all), WHETHER the
//! on-failure slot is stated beside it, and WHICH event source the mapping polls (an Amazon
//! Kinesis data stream, an Amazon DynamoDB stream, an Amazon MSK cluster and an Amazon SQS
//! queue, the last of which has no destination configuration at all — so the row shows the
//! SLOT is judged before the source). Every row drives real HTTP requests through the router
//! and reads back through `ListEventSourceMappings` and `GetEventSourceMapping`, so a refusal
//! that nevertheless created a mapping fails here.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ON_SUCCESS_UNSUPPORTED_FOR_MAPPING_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, get_mapping,
    list_mappings, refusal_message, router_on, Answer, DYNAMODB_SOURCE, KINESIS_SOURCE,
    MAPPINGS_URI, MSK_SOURCE, QUEUE_SOURCE, STATE_ENABLED,
};

/// The modelled error a request stating a slot this operation does not take is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The class AWS marks a refusal of the caller's own request with.
const USER_FAULT: &str = "User";

/// A destination of a kind `OnFailure$Destination` enumerates, so what a row is refused for is
/// the SLOT and never the destination itself.
const QUEUE_DESTINATION: &str = "arn:aws:sqs:us-east-1:000000000000:order-dlq";
/// See [`QUEUE_DESTINATION`].
const TOPIC_DESTINATION: &str = "arn:aws:sns:us-east-1:000000000000:failed-batches";
/// See [`QUEUE_DESTINATION`]: a bucket's ARN names no Region and no account.
const BUCKET_DESTINATION: &str = "arn:aws:s3:::failed-batches";
/// See [`QUEUE_DESTINATION`]: the one non-ARN form the member's pattern admits.
const KAFKA_DESTINATION: &str = "kafka://failed-batches";

/// Lambda alone: the rule is about what the control plane refuses, so nothing the ARNs name
/// has to exist.
fn emulator() -> MultiServiceRouter {
    router_on(&Arc::new(engine::InMemoryEngine::new()))
}

/// `UpdateEventSourceMapping` on the mapping `uuid` names.
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// What ONE slot of a request's `DestinationConfig` states: the slot is absent from the
/// request altogether (`None`), stated with no `Destination` member (`Some(None)`), or stated
/// with the destination given (`Some(Some(arn))`).
type Slot = Option<Option<&'static str>>;

/// One row: the source the mapping polls and the `DestinationConfig` a call states for it.
struct Row {
    case: &'static str,
    event_source: &'static str,
    on_success: Slot,
    on_failure: Slot,
}

impl Row {
    /// The `DestinationConfig` this row states.
    fn destination_config(&self) -> Value {
        let mut config = json!({});
        for (member, slot) in [("OnSuccess", self.on_success), ("OnFailure", self.on_failure)] {
            if let Some(destination) = slot {
                config[member] = match destination {
                    Some(arn) => json!({ "Destination": arn }),
                    None => json!({}),
                };
            }
        }
        config
    }

    /// What a create of a mapping on this row's source states beside the destination:
    /// `StartingPosition` is "Required for Amazon Kinesis and Amazon DynamoDB Stream event
    /// sources", so a mapping on one of those names a position, and a Kafka topic destination
    /// takes the provisioned mode the suite [`crate::kafka_topic_destination_rules`] owns —
    /// stated here so that what a row is refused for is the slot alone.
    fn create_extras(&self, destination_config: Option<Value>) -> Value {
        let mut extras = json!({});
        if matches!(self.event_source, KINESIS_SOURCE | DYNAMODB_SOURCE) {
            extras["StartingPosition"] = json!("LATEST");
        }
        if self.states(KAFKA_DESTINATION) {
            extras["ProvisionedPollerConfig"] = json!({ "MinimumPollers": 1 });
        }
        if let Some(config) = destination_config {
            extras["DestinationConfig"] = config;
        }
        extras
    }

    /// Whether either slot of this row states `destination`.
    fn states(&self, destination: &str) -> bool {
        [self.on_success, self.on_failure]
            .into_iter()
            .flatten()
            .flatten()
            .any(|stated| stated == destination)
    }
}

/// The rows: see the module docs.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue in the on-success slot of a data-stream mapping",
            event_source: KINESIS_SOURCE,
            on_success: Some(Some(QUEUE_DESTINATION)),
            on_failure: None,
        },
        Row {
            case: "a topic in the on-success slot of a table-stream mapping",
            event_source: DYNAMODB_SOURCE,
            on_success: Some(Some(TOPIC_DESTINATION)),
            on_failure: None,
        },
        Row {
            case: "a bucket in the on-success slot of a cluster mapping",
            event_source: MSK_SOURCE,
            on_success: Some(Some(BUCKET_DESTINATION)),
            on_failure: None,
        },
        Row {
            case: "a Kafka topic in the on-success slot of a cluster mapping",
            event_source: MSK_SOURCE,
            on_success: Some(Some(KAFKA_DESTINATION)),
            on_failure: None,
        },
        Row {
            case: "an on-success slot beside an on-failure one the mapping does take",
            event_source: KINESIS_SOURCE,
            on_success: Some(Some(TOPIC_DESTINATION)),
            on_failure: Some(Some(QUEUE_DESTINATION)),
        },
        Row {
            case: "an on-success slot stating the empty destination the pattern admits",
            event_source: KINESIS_SOURCE,
            on_success: Some(Some("")),
            on_failure: None,
        },
        Row {
            case: "an on-success slot stating no destination member at all",
            event_source: DYNAMODB_SOURCE,
            on_success: Some(None),
            on_failure: Some(Some(QUEUE_DESTINATION)),
        },
        Row {
            case: "an on-success slot for a queue source, which has no configuration at all",
            event_source: QUEUE_SOURCE,
            on_success: Some(Some(QUEUE_DESTINATION)),
            on_failure: None,
        },
    ]
}

/// Assert `answer` is the modelled refusal of the on-success slot, in the one wording it
/// carries.
fn assert_refused_for_the_slot(case: &str, label: &str, answer: &Answer) {
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: {label} states a slot a mapping does not take, so it must answer 400, \
         got {} {}",
        answer.status,
        answer.text()
    );
    let code = answer.error_code();
    assert!(
        code.contains(INVALID_PARAMETER),
        "case {case:?}: {label} must be refused {INVALID_PARAMETER}, got {code:?}"
    );
    let message = refusal_message(answer).unwrap_or_default();
    assert_eq!(
        message, ON_SUCCESS_UNSUPPORTED_FOR_MAPPING_MESSAGE,
        "case {case:?}: expected {label} to be refused \
         {ON_SUCCESS_UNSUPPORTED_FOR_MAPPING_MESSAGE:?}, got {message:?}"
    );
    assert_eq!(
        answer.string("Type").as_deref(),
        Some(USER_FAULT),
        "case {case:?}: {label} must be marked as the caller's own fault, got {}",
        answer.text()
    );
}

/// RULE: a `CreateEventSourceMapping` stating the on-success slot answers the modelled 400
/// naming that slot and creates nothing.
#[tokio::test]
async fn a_create_stating_the_on_success_slot_is_refused() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let function = format!("esm-on-success-create-{index}");
        create_function(&router, &function).await;

        let answer = create_mapping(
            &router,
            &create_request(
                &function,
                Some(row.event_source),
                &row.create_extras(Some(row.destination_config())),
            ),
        )
        .await;
        assert_refused_for_the_slot(case, "the create", &answer);

        let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
        let held = listed.mappings().len();
        assert_eq!(
            held, 0,
            "case {case:?}: a refused create must store no mapping, got {held} mapping(s) in {}",
            listed.text()
        );
    }
}

/// RULE, where the refusal matters most: the refused create occupied nothing, so the mapping a
/// client really meant — the same source and the same function, with its destination in the
/// slot a mapping does take — is created, reports the whole configuration and is readable
/// back.
#[tokio::test]
async fn the_mapping_a_refused_create_did_not_occupy_is_still_creatable() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        // The sources that HAVE a destination configuration: the legal create below states
        // one, which a mapping on any other source does not take at all (the rule
        // [`crate::event_source_mapping_destination_source_scope`] owns).
        if row.event_source == QUEUE_SOURCE {
            continue;
        }
        let case = row.case;
        let function = format!("esm-on-success-free-{index}");
        create_function(&router, &function).await;

        let refused = create_mapping(
            &router,
            &create_request(
                &function,
                Some(row.event_source),
                &row.create_extras(Some(row.destination_config())),
            ),
        )
        .await;
        assert_refused_for_the_slot(case, "the create", &refused);

        // The legal create of the SAME pair: it is neither a duplicate of the refused record
        // nor refused for anything the refused request carried.
        let legal = create_mapping(
            &router,
            &create_request(
                &function,
                Some(row.event_source),
                &row.create_extras(Some(
                    json!({ "OnFailure": { "Destination": QUEUE_DESTINATION } }),
                )),
            ),
        )
        .await;
        assert_eq!(
            legal.status,
            202,
            "case {case:?}: the pair the refused create never occupied must be creatable, got \
             {} {}",
            legal.status,
            legal.text()
        );
        let uuid = legal
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", legal.text()));
        let body = legal.json();
        for member in [
            "UUID",
            "EventSourceMappingArn",
            "FunctionArn",
            "EventSourceArn",
            "BatchSize",
            "State",
            "StateTransitionReason",
            "LastModified",
            "DestinationConfig",
        ] {
            assert!(
                body.get(member).is_some(),
                "case {case:?}: the created mapping must report {member}, got {}",
                legal.text()
            );
        }

        // Read back through the implemented reader: the destination the create accepted is the
        // one the mapping holds, in the slot it was stated in.
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            reading
                .json()
                .pointer("/DestinationConfig/OnFailure/Destination")
                .and_then(Value::as_str),
            Some(QUEUE_DESTINATION),
            "case {case:?}: the stored mapping must report the destination its create stated, \
             got {}",
            reading.text()
        );
        assert!(
            reading
                .json()
                .pointer("/DestinationConfig/OnSuccess")
                .is_none(),
            "case {case:?}: a mapping holds no on-success slot at all, got {}",
            reading.text()
        );
    }
}

/// RULE: the same holds for `UpdateEventSourceMapping` — an update stating the on-success slot
/// is refused for the slot and the mapping keeps the destination it held.
#[tokio::test]
async fn an_update_stating_the_on_success_slot_changes_nothing() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        if row.event_source == QUEUE_SOURCE {
            continue;
        }
        let case = row.case;
        let function = format!("esm-on-success-update-{index}");
        create_function(&router, &function).await;

        // The mapping starts out holding a destination in the slot a mapping takes, so a
        // refused update is visible as the destination that is STILL held afterwards.
        let created = create_mapping(
            &router,
            &create_request(
                &function,
                Some(row.event_source),
                &row.create_extras(Some(
                    json!({ "OnFailure": { "Destination": QUEUE_DESTINATION } }),
                )),
            ),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: the seed create must be accepted, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created
            .string("UUID")
            .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
        // A mapping still settling its create is not what this row is about, and that settle
        // is owed by the CLOCK: this waits for the mapping to REPORT the state its create
        // asked for rather than for a span of its own.
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;

        let answer = update_mapping(
            &router,
            &uuid,
            &json!({ "DestinationConfig": row.destination_config() }),
        )
        .await;
        assert_refused_for_the_slot(case, "the update", &answer);

        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            reading
                .json()
                .pointer("/DestinationConfig/OnFailure/Destination")
                .and_then(Value::as_str),
            Some(QUEUE_DESTINATION),
            "case {case:?}: a refused update must leave the held destination alone, got {}",
            reading.text()
        );
    }
}
