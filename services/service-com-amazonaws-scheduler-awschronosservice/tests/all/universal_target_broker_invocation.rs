// SPDX-License-Identifier: CC0-1.0

//! A UNIVERSAL target naming an operation of the managed message-broker service is
//! INVOKED: end to end over the wire through the real `MultiServiceRouter`, with that
//! service, Amazon SQS and IAM mounted beside EventBridge Scheduler on ONE engine — so the
//! occurrence is asserted where a client observes it, in the state the called service
//! holds afterwards and in the message the schedule's dead-letter queue holds.
//!
//! RULE: a universal target names the CALL itself
//! (`arn:<partition>:scheduler:::aws-sdk:<service>:<operation>`), and at each occurrence
//! EventBridge Scheduler makes that call under `Target.RoleArn` with `Target.Input` as the
//! operation's own request — for every service and operation this emulator states the wire
//! facts and the bindings of, not only the ones a templated target reaches. The call is
//! subject to the IAM action that operation publishes, over the resource its REQUEST
//! names: a role whose permissions allow it sees the operation's own effect in the called
//! service, and a role whose permissions do not withholds the call, which is reported on
//! the queue `Target.DeadLetterConfig.Arn` names under the refusal that service models.
//!
//! The rows span the class rather than one recorded case: they differ along the SPELLING
//! `Target.Input` writes the operation's members in (the SDK request document's PascalCase
//! and the model's own wire spelling) and along whether the execution role holds the
//! action the call needs on the resource the request names.
//!
//! Nothing here waits for a fixed span: each wait watches for the CONDITION it expects
//! until a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dead_letter_delivery::{body_document, messages_once};
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, given_queue, scheduler, seconds_from_now,
    POLL_INTERVAL, REGION,
};
use crate::wire_harness::{account_id, encode_label};

/// How long a wait watches for the condition it expects. Every schedule below states its
/// one occurrence [`OCCURRENCE_IN`] seconds ahead, so this is room for the clock's tick,
/// the call and the dead-letter delivery rather than a latency expectation.
const PATIENCE: Duration = Duration::from_secs(90);

/// How far ahead of the clock every schedule below states its one occurrence.
const OCCURRENCE_IN: u64 = 6;

/// The IAM action the delivery of a dead-letter message is authorized by — the
/// `sqs:SendMessage` AWS documents for a schedule's dead-letter queue.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The IAM action the tag write below publishes, which is the one a universal target
/// naming it is subject to ("Actions defined by Amazon MQ", IAM Service Authorization
/// Reference: that service's operations publish their permissions under their own names).
const CREATE_TAGS: &str = "mq:CreateTags";

/// The code the called service models for a call its caller may not make: its own
/// `ForbiddenException`, which every one of its operations declares.
const FORBIDDEN: &str = "ForbiddenException";

/// The universal target the rows below name: that service's tag write, in the
/// lowerCamelCase the AWS SDK family names an operation in.
const TARGET: &str = "arn:aws:scheduler:::aws-sdk:mq:createTags";

/// The tag key an occurrence writes, and the value it carries.
const TAG_KEY: &str = "fired";

/// The engine a configuration below is created for, one of the values that member admits.
const ENGINE_TYPE: &str = "ACTIVEMQ";

/// The emulator: EventBridge Scheduler, the service a universal target's call is made to,
/// the queue service a dead-letter message is delivered through, and IAM, on ONE engine —
/// the shape `core/router/src/lib.rs` mounts them in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_mq_mq::EmulatedService::new(engine));
    router
}

/// One restJson1 call against the message-broker service, the way a signed SDK call is
/// addressed: the service's own host and credential scope, which is what routes it.
async fn mq(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |json| {
        bytes::Bytes::from(json.to_string())
    });
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("mq.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/mq/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(payload)
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A configuration of that service called `name`: the ARN a tag write addresses it by.
async fn given_configuration(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = mq(
        router,
        "POST",
        "/v1/configurations",
        Some(json!({ "engineType": ENGINE_TYPE, "name": name })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateConfiguration answered {status} {created}"
    );
    created["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no arn in {created}"))
        .to_string()
}

/// The tags that service's own reader reports for the resource `arn`.
async fn tags_of(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let (status, read) = mq(
        router,
        "GET",
        &format!("/v1/tags/{}", encode_label(arn)),
        None,
    )
    .await;
    assert_eq!(status, 200, "case {case:?}: ListTags answered {status} {read}");
    read["tags"].clone()
}

/// A schedule called `name` whose one occurrence is [`OCCURRENCE_IN`] seconds ahead,
/// pointed at the universal target with `input` as its request and `dead_letter` as the
/// queue a failed occurrence is reported to.
async fn given_schedule(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role: &str,
    input: &str,
    dead_letter: &str,
) {
    let (status, created) = scheduler(
        router,
        "POST",
        &format!("/schedules/{name}"),
        Some(json!({
            "ScheduleExpression":
                format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
            "ScheduleExpressionTimezone": "UTC",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": TARGET,
                "RoleArn": role,
                "Input": input,
                // A refusal of the request itself is the occurrence's last attempt
                // whatever the policy admits; the policy is stated all the same, so the
                // report is of an occurrence that retried nothing.
                "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 300 },
                "DeadLetterConfig": { "Arn": dead_letter },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule answered {status} {created}"
    );
}

/// How the row's `Target.Input` spells the invoked operation's members. Both reach the
/// operation under the model's own name, so a row of each pins that the spelling is
/// settled where the request is built rather than by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// The PascalCase an SDK request document writes (`ResourceArn`).
    Pascal,
    /// The model's own wire spelling (`resourceArn`).
    Model,
}

/// What the row's execution role holds besides the dead-letter write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// The action the row's own call needs, on the resource its request names.
    TheCall,
    /// The action the row's call needs, but on ANOTHER configuration of the same account
    /// and Region.
    TheCallElsewhere,
}

/// One row of the table.
struct Row {
    case: &'static str,
    spelling: Spelling,
    held: Held,
}

const ROWS: &[Row] = &[
    Row {
        case: "a tag write the role allows, written as an SDK request document",
        spelling: Spelling::Pascal,
        held: Held::TheCall,
    },
    Row {
        case: "the same call written in the model's own spelling",
        spelling: Spelling::Model,
        held: Held::TheCall,
    },
    Row {
        case: "a tag write the role holds only on another configuration",
        spelling: Spelling::Pascal,
        held: Held::TheCallElsewhere,
    },
];

/// What one prepared row carries into the assertions.
struct Prepared {
    row: &'static Row,
    index: usize,
    configuration: String,
    dead_letter_url: String,
    input: String,
    schedule: String,
    role: String,
}

/// The tag value the row at `index` writes, so one row's tag is never another's.
fn marker(index: usize) -> String {
    format!("fired-{index}")
}

/// Every row: the occurrence makes the call the universal target names, under the
/// permissions `Target.RoleArn` carries — so an allowed call leaves the invoked
/// operation's own effect in the called service, and a withheld one is reported on the
/// schedule's dead-letter queue and leaves that service untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_broker_target_occurrence_is_delivered_or_dead_lettered() {
    let emulator = emulator();
    // Another configuration of the same account and Region, for the row whose grant is
    // scoped to a resource its own request does not name.
    let other = given_configuration(&emulator, "the universal broker table", "cfg-other").await;
    let mut prepared = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let configuration = given_configuration(&emulator, case, &format!("cfg-{index}")).await;
        let (dead_letter_url, dead_letter_arn) =
            given_queue(&emulator, case, &format!("mq-dlq-{index}")).await;
        // The role may always write to the row's dead-letter queue, so the report is
        // delivered whatever withheld the call itself.
        let grants = [
            (SEND_MESSAGE.to_string(), dead_letter_arn.clone()),
            (
                CREATE_TAGS.to_string(),
                match row.held {
                    Held::TheCall => configuration.clone(),
                    Held::TheCallElsewhere => other.clone(),
                },
            ),
        ];
        let held: Vec<(&str, &str)> = grants
            .iter()
            .map(|(action, resource)| (action.as_str(), resource.as_str()))
            .collect();
        let role = given_execution_role_granting(
            &emulator,
            case,
            &format!("mq-universal-role-{index}"),
            &held,
        )
        .await;
        let input = match row.spelling {
            Spelling::Pascal => json!({
                "ResourceArn": configuration,
                "Tags": { TAG_KEY: marker(index) },
            }),
            Spelling::Model => json!({
                "resourceArn": configuration,
                "tags": { TAG_KEY: marker(index) },
            }),
        }
        .to_string();
        let schedule = format!("mq-universal-{index}");
        given_schedule(
            &emulator,
            case,
            &schedule,
            &role,
            &input,
            &dead_letter_arn,
        )
        .await;
        prepared.push(Prepared {
            row,
            index,
            configuration,
            dead_letter_url,
            input,
            schedule,
            role,
        });
    }

    for state in &prepared {
        match state.row.held {
            Held::TheCall => assert_allowed(&emulator, state).await,
            Held::TheCallElsewhere => assert_withheld(&emulator, state).await,
        }
    }
}

/// A refused UpdateSchedule leaves the schedule's own series alone: the occurrence the
/// accepted write armed still makes the call that write named, so the configuration the
/// ORIGINAL target acts on carries its tag when the instant comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_update_leaves_the_schedule_firing_its_original_target() {
    let case = "a refused re-pointing at a reading operation";
    let emulator = emulator();
    let configuration = given_configuration(&emulator, case, "cfg-held").await;
    let (_, dead_letter_arn) = given_queue(&emulator, case, "mq-dlq-held").await;
    let role = given_execution_role_granting(
        &emulator,
        case,
        "mq-universal-role-held",
        &[
            (SEND_MESSAGE, dead_letter_arn.as_str()),
            (CREATE_TAGS, configuration.as_str()),
        ],
    )
    .await;
    let input = json!({ "ResourceArn": configuration, "Tags": { TAG_KEY: marker(0) } }).to_string();
    let schedule = "mq-universal-held";
    given_schedule(&emulator, case, schedule, &role, &input, &dead_letter_arn).await;

    // The update names a reading operation of the same service, which this service
    // supports no schedule for: it is refused, and the stored schedule keeps the target
    // the accepted write left on it.
    let (status, answered) = scheduler(
        &emulator,
        "PUT",
        &format!("/schedules/{schedule}"),
        Some(json!({
            "ScheduleExpression": "rate(1 hour)",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": "arn:aws:scheduler:::aws-sdk:mq:listConfigurations",
                "RoleArn": role,
                "Input": json!({ "MaxResults": 5 }).to_string(),
            },
        })),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: UpdateSchedule must refuse a reading operation, got {status} {answered}"
    );
    let (status, read) = scheduler(&emulator, "GET", &format!("/schedules/{schedule}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSchedule answered {status} {read}"
    );
    assert_eq!(
        (
            read["Target"]["Arn"].as_str(),
            read["Target"]["Input"].as_str()
        ),
        (Some(TARGET), Some(input.as_str())),
        "case {case:?}: a refused update leaves the stored target alone, got {read}"
    );

    // ...and the series the accepted write armed still fires that original target.
    let state = Prepared {
        row: &ROWS[0],
        index: 0,
        configuration,
        dead_letter_url: String::new(),
        input,
        schedule: schedule.to_string(),
        role,
    };
    assert_allowed(&emulator, &state).await;
}

/// A row whose role ALLOWS the call: the invoked operation's own effect is in the called
/// service, read through that service's own reader.
async fn assert_allowed(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let deadline = Instant::now() + PATIENCE;
    loop {
        let tags = tags_of(emulator, case, &state.configuration).await;
        if tags[TAG_KEY].as_str() == Some(marker(state.index).as_str()) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the universal target {TARGET} to tag {} with {:?}, got \
             {tags:?}",
            state.configuration,
            marker(state.index)
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A row whose role WITHHOLDS the call: the schedule's dead-letter queue holds one report
/// carrying the request the attempt made and the refusal that ended it, and the called
/// service holds no effect of the call at all.
async fn assert_withheld(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let reported = messages_once(emulator, &state.dead_letter_url, 1, PATIENCE).await;
    let message = reported
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: nothing reached the dead-letter queue"));
    // The body is the request the attempt made of the invoked operation, which for a
    // universal target IS `Target.Input`.
    let expected: Value = serde_json::from_str(&state.input).expect("the row's Input is JSON");
    assert_eq!(
        body_document(message),
        expected,
        "case {case:?}: expected the dead-lettered request {expected}, got {message}"
    );
    let attribute = |name: &str| {
        message["MessageAttributes"][name]["StringValue"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(
        attribute("ERROR_CODE"),
        FORBIDDEN,
        "case {case:?}: expected the refusal the called service models, got {message}"
    );
    assert_eq!(
        attribute("TARGET_ARN"),
        TARGET,
        "case {case:?}: expected the universal target to be reported, got {message}"
    );
    assert_eq!(
        attribute("SCHEDULE_ARN"),
        format!(
            "arn:aws:scheduler:{REGION}:{}:schedule/default/{}",
            account_id(),
            state.schedule
        ),
        "case {case:?}: expected the schedule's own ARN to be reported, got {message}"
    );
    // AWS's authorization sentence: the session the execution role was assumed under, the
    // action the operation publishes and the resource the request named.
    let detail = attribute("ERROR_MESSAGE");
    let role_name = state.role.rsplit('/').next().unwrap_or_default();
    let session = format!("arn:aws:sts::{}:assumed-role/{role_name}/", account_id());
    let sentence = format!(
        " is not authorized to perform: {CREATE_TAGS} on resource: {} because no \
         identity-based policy allows the {CREATE_TAGS} action",
        state.configuration
    );
    assert!(
        detail.starts_with(&format!("User: {session}")),
        "case {case:?}: expected the refusal to name the session the role was assumed under \
         (User: {session}<session>), got {detail:?}"
    );
    assert!(
        detail.ends_with(&sentence),
        "case {case:?}: expected the refusal to end {sentence:?}, got {detail:?}"
    );
    // Nothing the call acts on changed: it was never made.
    let tags = tags_of(emulator, case, &state.configuration).await;
    assert!(
        tags[TAG_KEY].is_null(),
        "case {case:?}: expected the withheld call to leave the configuration untagged, got \
         {tags:?}"
    );
}
