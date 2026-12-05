// SPDX-License-Identifier: CC0-1.0

//! WHICH event sources an event source mapping may be given a destination configuration for.
//!
//! RULE: `DestinationConfig` is documented for the STREAM sources alone — "(Kinesis, DynamoDB
//! Streams, Amazon MSK, and self-managed Apache Kafka) A configuration object that specifies
//! the destination of an event after Lambda processes it"
//! (`smithy_query(query="doc", shape="CreateEventSourceMappingRequest",
//! member="DestinationConfig")`) — so a mapping on any OTHER source the `EventSourceArn`
//! member enumerates has no such configuration at all, and a request stating a destination for
//! one is refused by both calls that state one with the modelled
//! `InvalidParameterValueException` (HTTP 400, `smithy_query(query="operation",
//! operation="CreateEventSourceMapping,UpdateEventSourceMapping")`): nothing is created and
//! nothing is changed. A mapping stated with such a destination would report a dead-letter
//! path for a consumer whose batches are never recorded anywhere.
//!
//! The rows differ along what the rule generalises over: WHICH source the mapping polls (every
//! vendor `EventSourceArn` enumerates, plus the self-managed Apache Kafka cluster that carries
//! no ARN at all), WHICH slot of the configuration states the destination — the on-success one
//! being refused for the slot itself whatever source it is stated for, which is the rule
//! [`crate::event_source_mapping_on_success_slot`] owns — and WHAT the
//! configuration states (one slot, both, neither, and the empty destination the member's own
//! pattern admits, which takes a destination away rather than naming one). Every row is driven
//! through `CreateEventSourceMapping` and the refusal is read back through
//! `ListEventSourceMappings`; the second test drives the same rule through
//! `UpdateEventSourceMapping` and reads the mapping back through `GetEventSourceMapping`.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::ON_SUCCESS_UNSUPPORTED_FOR_MAPPING_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, call, create_function, create_mapping, create_request, get_mapping,
    given_broker, list_mappings, router_on, Answer, DYNAMODB_SOURCE, KINESIS_SOURCE, MAPPINGS_URI,
    MSK_SOURCE, QUEUE_SOURCE, STATE_ENABLED,
};

/// The modelled error a configuration the mapping's source does not have is refused with.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// A destination of a kind `OnFailure$Destination` enumerates, so that what a row is refused
/// for is the SOURCE and never the destination itself.
const DESTINATION: &str = "arn:aws:sqs:us-east-1:000000000000:order-dlq";
/// See [`DESTINATION`]: a second one, for the rows that state both slots.
const SECOND_DESTINATION: &str = "arn:aws:sns:us-east-1:000000000000:failed-batches";

/// The empty value `DestinationArn`'s own pattern admits (`^$|kafka://…|arn:…`), which takes a
/// destination away rather than naming one.
const NO_DESTINATION: &str = "";

/// A FIFO queue, whose NAME ends in the suffix Amazon SQS requires of one: a queue either way,
/// so a mapping on it has no destination configuration either.
const FIFO_QUEUE_SOURCE: &str = "arn:aws:sqs:us-east-1:000000000000:order-intake.fifo";

/// An Amazon MQ broker, in the `broker:<name>:<id>` shape "Amazon MQ – The ARN of the broker"
/// is written in. The create rows need nothing to exist — the configuration is refused before
/// the broker's own existence is settled — so only the update rows stand the broker up
/// ([`BROKER_NAME`]).
const BROKER_SOURCE: &str = "arn:aws:mq:us-east-1:000000000000:broker:order-broker:b-1111";

/// The name of the broker [`BROKER_SOURCE`] names.
const BROKER_NAME: &str = "order-broker";

/// The database an Amazon DocumentDB change stream is consumed inside: "The name of the
/// database to consume within the DocumentDB cluster"
/// (`DocumentDBEventSourceConfig$DatabaseName`).
const DOCUMENT_DB_DATABASE: &str = "orders";

/// An Amazon DocumentDB cluster, "The ARN of the DocumentDB change stream"
/// (`cluster:<name>`).
const DOCUMENT_DB_SOURCE: &str = "arn:aws:rds:us-east-1:000000000000:cluster:order-docdb";

/// The topic a mapping on a Kafka cluster consumes: "The name of the Kafka topic" (`Topics`).
const TOPIC: &str = "order-events";

/// How a row names the self-managed Apache Kafka cluster that is an event source with no ARN:
/// "The list of bootstrap servers for your Kafka brokers" (`SelfManagedEventSource$Endpoints`).
fn self_managed_cluster() -> Value {
    json!({ "Endpoints": { "KAFKA_BOOTSTRAP_SERVERS": ["broker-1:9092"] } })
}

/// How AWS words the refusal of a destination configuration stated for a mapping on a source
/// that has none, written out here rather than imported from the emulator so a change to
/// either side of it fails a row.
///
/// Entirely fixed text: it names neither the source nor the parameter's supported sources, and
/// states the one thing the request got wrong — the parameter is not one a mapping of this
/// kind takes.
const UNSUPPORTED_DESTINATION_FOR_SOURCE: &str =
    "Unsupported DestinationConfig parameter for given event source mapping type.";

/// Lambda alone: the rule is about what the control plane REFUSES, so nothing the ARNs name
/// has to exist.
fn emulator() -> MultiServiceRouter {
    router_on(&Arc::new(engine::InMemoryEngine::new()))
}

/// `UpdateEventSourceMapping` on the mapping `uuid` names.
async fn update_mapping(router: &MultiServiceRouter, uuid: &str, body: &Value) -> Answer {
    call(router, "PUT", &format!("{MAPPINGS_URI}/{uuid}"), body).await
}

/// One row: the source the mapping polls, the `DestinationConfig` the request states, and the
/// source service the refusal names — `None` for a source that HAS a destination
/// configuration, whose request is accepted.
struct Row {
    case: &'static str,
    /// The `EventSourceArn`, or `None` for the self-managed cluster, which carries none.
    event_source: Option<&'static str>,
    /// The destination the on-success slot states, when the row states that slot.
    on_success: Option<&'static str>,
    /// The destination the on-failure slot states, when the row states that slot.
    on_failure: Option<&'static str>,
    /// Whether the row states a `DestinationConfig` at all.
    states_config: bool,
    /// Whether the pair — this source and this configuration — is REFUSED.
    refused: bool,
}

impl Row {
    /// The members this row's create needs beside its source and its destination: a position
    /// for the sources `StartingPosition` is "Required for", the topic a mapping on a Kafka
    /// cluster consumes, the cluster itself for the row that names no ARN, and the
    /// configuration this row states.
    fn create_extras(&self) -> Value {
        let mut extras = json!({});
        if matches!(self.event_source, Some(KINESIS_SOURCE | DYNAMODB_SOURCE)) {
            extras["StartingPosition"] = json!("LATEST");
        }
        if self.polls_a_kafka_cluster() {
            extras["Topics"] = json!([TOPIC]);
        }
        if self.event_source.is_none() {
            extras["SelfManagedEventSource"] = self_managed_cluster();
        }
        if self.event_source == Some(DOCUMENT_DB_SOURCE) {
            extras["DocumentDBEventSourceConfig"] =
                json!({ "DatabaseName": DOCUMENT_DB_DATABASE });
        }
        if let Some(config) = self.destination_config() {
            extras["DestinationConfig"] = config;
        }
        extras
    }

    /// Whether this row's mapping polls a Kafka cluster — an Amazon MSK one, or the
    /// self-managed one its bootstrap servers name.
    fn polls_a_kafka_cluster(&self) -> bool {
        self.event_source.is_none_or(|source| source == MSK_SOURCE)
    }

    /// The `DestinationConfig` this row states, and `None` for a row that states none at all.
    fn destination_config(&self) -> Option<Value> {
        if !self.states_config {
            return None;
        }
        let mut config = json!({});
        if let Some(destination) = self.on_success {
            config["OnSuccess"] = json!({ "Destination": destination });
        }
        if let Some(destination) = self.on_failure {
            config["OnFailure"] = json!({ "Destination": destination });
        }
        Some(config)
    }

    /// The refusal this row's request earns, and `None` for one that is accepted.
    ///
    /// A row stating the ON-SUCCESS slot is refused for the slot before the mapping's source
    /// is read at all: "`OnSuccess` is not supported in `CreateEventSourceMapping` or
    /// `UpdateEventSourceMapping` requests" (`smithy_query(query="shape",
    /// shape="OnSuccess")`) — the rule [`crate::event_source_mapping_on_success_slot`] owns —
    /// so the SOURCE is what decides every row that states the on-failure slot alone.
    fn refusal(&self) -> Option<String> {
        if self.states_config && self.on_success.is_some() {
            return Some(ON_SUCCESS_UNSUPPORTED_FOR_MAPPING_MESSAGE.to_string());
        }
        self.refused
            .then(|| UNSUPPORTED_DESTINATION_FOR_SOURCE.to_string())
    }
}

/// The rows: a destination stated for each source that has no destination configuration, and
/// for each one that has; beside them the configurations that state no destination at all,
/// which no source refuses.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a queue source with an on-failure destination",
            event_source: Some(QUEUE_SOURCE),
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: true,
        },
        Row {
            case: "a queue source with an on-success destination",
            event_source: Some(QUEUE_SOURCE),
            on_success: Some(SECOND_DESTINATION),
            on_failure: None,
            states_config: true,
            refused: true,
        },
        Row {
            case: "a queue source with both slots stated",
            event_source: Some(QUEUE_SOURCE),
            on_success: Some(SECOND_DESTINATION),
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: true,
        },
        Row {
            case: "a fifo queue source with an on-failure destination",
            event_source: Some(FIFO_QUEUE_SOURCE),
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: true,
        },
        Row {
            case: "a broker source with an on-failure destination",
            event_source: Some(BROKER_SOURCE),
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: true,
        },
        Row {
            case: "a change-stream cluster with an on-failure destination",
            event_source: Some(DOCUMENT_DB_SOURCE),
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: true,
        },
        Row {
            case: "a queue source stating no destination configuration at all",
            event_source: Some(QUEUE_SOURCE),
            on_success: None,
            on_failure: None,
            states_config: false,
            refused: false,
        },
        Row {
            case: "a queue source whose configuration states neither slot",
            event_source: Some(QUEUE_SOURCE),
            on_success: None,
            on_failure: None,
            states_config: true,
            refused: false,
        },
        Row {
            case: "a queue source clearing its destination with the empty value the pattern \
                   admits",
            event_source: Some(QUEUE_SOURCE),
            on_success: None,
            on_failure: Some(NO_DESTINATION),
            states_config: true,
            refused: false,
        },
        Row {
            case: "a data stream source with an on-failure destination",
            event_source: Some(KINESIS_SOURCE),
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: false,
        },
        Row {
            case: "a table stream source with an on-failure destination",
            event_source: Some(DYNAMODB_SOURCE),
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: false,
        },
        Row {
            case: "a managed Kafka cluster source with an on-failure destination",
            event_source: Some(MSK_SOURCE),
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: false,
        },
        Row {
            case: "a self-managed Apache Kafka cluster, which carries no source ARN",
            event_source: None,
            on_success: None,
            on_failure: Some(DESTINATION),
            states_config: true,
            refused: false,
        },
    ]
}

/// The on-failure destination a reported configuration names, and `None` where it names none.
fn reported_destination(answer: &Answer) -> Option<String> {
    answer
        .json()
        .get("DestinationConfig")
        .and_then(|config| config.get("OnFailure"))
        .and_then(|slot| slot.get("Destination"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Assert `answer` is the modelled refusal carrying `expected`.
fn assert_refused(case: &str, answer: &Answer, expected: &str) {
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: a destination the mapping's source has no configuration for must \
         answer 400, got {} {}",
        answer.status,
        answer.text()
    );
    let code = answer.error_code();
    assert!(
        code.contains(INVALID_PARAMETER),
        "case {case:?}: the refusal must be {INVALID_PARAMETER}, got {code:?}"
    );
    let message = answer.string("message").unwrap_or_default();
    assert_eq!(
        message, expected,
        "case {case:?}: expected the refusal {expected:?}, got {message:?}"
    );
}

/// RULE: a `CreateEventSourceMapping` stating a `DestinationConfig` for a mapping on a source
/// that has none answers the modelled 400 naming that source service and stores no mapping;
/// one on a source that HAS such a configuration is accepted and reports the destination back.
#[tokio::test]
async fn a_create_stating_a_destination_for_a_source_without_one_is_refused() {
    let router = emulator();
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let function = format!("esm-destination-scope-create-{index}");
        create_function(&router, &function).await;

        let answer = create_mapping(
            &router,
            &create_request(&function, row.event_source, &row.create_extras()),
        )
        .await;
        let listed = list_mappings(&router, &format!("FunctionName={function}")).await;
        let held = listed.mappings().len();

        let Some(expected) = row.refusal() else {
            assert_eq!(
                answer.status,
                202,
                "case {case:?}: the source has a destination configuration, so the create must \
                 be accepted, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                held, 1,
                "case {case:?}: an accepted create must store one mapping, got {held} \
                 mapping(s) in {}",
                listed.text()
            );
            // Read back: what the create accepted is what the mapping holds.
            let uuid = answer.string("UUID").unwrap_or_default();
            let reading = get_mapping(&router, &uuid).await;
            assert_eq!(
                reported_destination(&reading).as_deref(),
                row.on_failure,
                "case {case:?}: the stored mapping must report the destination its create \
                 stated, got {}",
                reading.text()
            );
            continue;
        };

        assert_refused(case, &answer, &expected);
        assert_eq!(
            held, 0,
            "case {case:?}: a refused create must store no mapping, got {held} mapping(s) in {}",
            listed.text()
        );
    }
}

/// RULE: the same holds for `UpdateEventSourceMapping` — a destination stated for a mapping on
/// a source that has no destination configuration is refused with that same modelled 400 and
/// the mapping is left exactly as it was, so a mapping on such a source can never come to hold
/// one.
#[tokio::test]
async fn an_update_stating_a_destination_for_a_source_without_one_changes_nothing() {
    let router = emulator();
    // The broker the Amazon MQ row maps: a mapping is wired to a broker only where the service
    // that owns brokers holds one, so the seed create below has one to name.
    given_broker(&router, BROKER_NAME).await;
    for (index, row) in rows().iter().enumerate() {
        let Some(config) = row.destination_config() else {
            continue;
        };
        let case = row.case;
        let function = format!("esm-destination-scope-update-{index}");
        create_function(&router, &function).await;

        // The mapping is created WITHOUT a destination, which every source admits, so what the
        // update is judged by is the source alone.
        let mut seed = row.create_extras();
        if let Some(object) = seed.as_object_mut() {
            object.remove("DestinationConfig");
        }
        let created =
            create_mapping(&router, &create_request(&function, row.event_source, &seed)).await;
        assert_eq!(
            created.status,
            202,
            "case {case:?}: the seed create must be accepted, got {} {}",
            created.status,
            created.text()
        );
        let uuid = created.string("UUID").unwrap_or_default();
        // A mapping still settling its create is not what this row is about: the settle is owed
        // by the CLOCK, so this waits for the mapping to REPORT the state its create asked for
        // rather than for a span of its own.
        await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;

        let answer = update_mapping(&router, &uuid, &json!({ "DestinationConfig": config })).await;
        let Some(expected) = row.refusal() else {
            assert_eq!(
                answer.status,
                202,
                "case {case:?}: the source has a destination configuration, so the update must \
                 be accepted, got {} {}",
                answer.status,
                answer.text()
            );
            assert_eq!(
                reported_destination(&answer).as_deref(),
                row.on_failure,
                "case {case:?}: the update must report the destination it stated, got {}",
                answer.text()
            );
            continue;
        };

        assert_refused(case, &answer, &expected);
        let reading = get_mapping(&router, &uuid).await;
        assert_eq!(
            reported_destination(&reading),
            None,
            "case {case:?}: a refused update must leave the mapping without a destination, got \
             {}",
            reading.text()
        );
    }
}
