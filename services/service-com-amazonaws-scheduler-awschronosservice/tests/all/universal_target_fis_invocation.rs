// SPDX-License-Identifier: CC0-1.0

//! A UNIVERSAL target naming an operation of AWS Fault Injection Service is INVOKED: end
//! to end over the wire through the real `MultiServiceRouter`, with FIS, Amazon SQS and
//! IAM mounted beside EventBridge Scheduler on ONE engine — so the occurrence is asserted
//! where a client observes it, in the state the called service holds afterwards and in the
//! message the schedule's dead-letter queue holds.
//!
//! RULE: a universal target names the CALL itself
//! (`arn:<partition>:scheduler:::aws-sdk:<service>:<operation>`), and at each occurrence
//! EventBridge Scheduler makes that call under `Target.RoleArn` with `Target.Input` as the
//! operation's own request — for EVERY service this emulator states the wire facts and the
//! operation's bindings of, not only the ones a templated target reaches. The call is
//! subject to the IAM action that operation publishes, over the resource its REQUEST
//! names: a role whose permissions allow it sees the operation's own effect in the called
//! service, and a role whose permissions do not withholds the call and the occurrence is
//! delivered to the queue `Target.DeadLetterConfig.Arn` names.
//!
//! RULE: a withheld occurrence's report carries the request the attempt made as its body —
//! which for a universal target IS `Target.Input` — and, as message attributes, the code
//! the service that would have answered the call names such a refusal by (the invoked
//! operation's own modelled access error where it declares one, and otherwise the code
//! that service's front door words AWS's authorization refusal in), AWS's authorization
//! sentence naming the session the execution role was assumed under together with the
//! action and the resource, the target ARN as the schedule states it, and the schedule's
//! own ARN.
//!
//! The rows span the class rather than one recorded case: they differ along the OPERATION
//! the universal target names (the tag write, the experiment start), along whether the
//! role allows the call (allowed, withheld because the role holds nothing of that action,
//! withheld because it holds the action on ANOTHER resource), along the SPELLING
//! `Target.Input` writes the operation's members in (the model's own lowerCamelCase and
//! the PascalCase an integration writes), and along the shape of that input (a flat
//! request, and one carrying a map member).
//!
//! Nothing here waits for a fixed span: each wait watches for the CONDITION it expects
//! until a generous deadline.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dead_letter_delivery::{body_document, messages_once, received};
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, given_queue, scheduler, seconds_from_now,
    POLL_INTERVAL, REGION,
};
use crate::wire_harness::{account_id, encode_label};

/// How long a wait watches for the condition it expects. Every schedule below states its
/// one occurrence [`OCCURRENCE_IN`] seconds ahead, so this is room for the clock's tick,
/// the call and the dead-letter delivery rather than a latency expectation.
pub(crate) const PATIENCE: Duration = Duration::from_secs(90);

/// How long a check of an ABSENCE keeps looking, so a delivery this emulator would have
/// made has had its chance. Nothing is asserted about how long anything took.
pub(crate) const QUIET_WINDOW: Duration = Duration::from_secs(10);

/// How far ahead of the clock every schedule below states its one occurrence.
const OCCURRENCE_IN: u64 = 6;

/// The IAM action the delivery of a dead-letter message is authorized by — the
/// `sqs:SendMessage` AWS documents for a schedule's dead-letter queue.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The IAM actions the two FIS operations below publish, which are the ones a universal
/// target naming either is subject to ("Actions defined by AWS Fault Injection Service",
/// IAM Service Authorization Reference: each of this service's operations publishes its
/// permission under its own name).
const TAG_RESOURCE: &str = "fis:TagResource";
/// See [`TAG_RESOURCE`].
const START_EXPERIMENT: &str = "fis:StartExperiment";

/// The code AWS's authorization layer names a refusal by for a service whose invoked
/// operation models no access error of its own — the AWS-common code, which is what a
/// report of a withheld FIS call carries.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The role a template declares for its own run. FIS holds it as the template's
/// `roleArn`; nothing below is authorized by it, so it is stated rather than created.
const EXPERIMENT_ROLE: &str = "arn:aws:iam::000000000000:role/fis-universal-target";

/// The wait every template below declares one action of, inside the 1..720 minutes FIS
/// documents for `aws:fis:wait`'s `duration`.
const WAIT_DURATION: &str = "PT1M";

/// The emulator: EventBridge Scheduler, the service a universal target's call is made to,
/// the queue service a dead-letter message is delivered through, and IAM, on ONE engine —
/// the shape `core/router/src/lib.rs` mounts them in.
pub(crate) fn emulator() -> MultiServiceRouter {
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
    router.register_service(
        service_com_amazonaws_fis_faultinjectionsimulator::EmulatedService::new(engine),
    );
    router
}

/// One restJson1 call against AWS Fault Injection Service, the way a signed SDK call is
/// addressed: the service's own host and credential scope, which is what routes it.
async fn fis(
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
        .header("host", format!("fis.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/fis/\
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

/// An experiment template holding one `aws:fis:wait` action: its id and its ARN.
pub(crate) async fn given_template(
    router: &MultiServiceRouter,
    case: &str,
    token: &str,
) -> (String, String) {
    let (status, created) = fis(
        router,
        "POST",
        "/experimentTemplates",
        Some(json!({
            "clientToken": token,
            "description": "the universal-target suite's template",
            "roleArn": EXPERIMENT_ROLE,
            "stopConditions": [{ "source": "none" }],
            "targets": {},
            "actions": {
                "wait": {
                    "actionId": "aws:fis:wait",
                    "parameters": { "duration": WAIT_DURATION },
                },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateExperimentTemplate answered {status} {created}"
    );
    let template = &created["experimentTemplate"];
    let id = template["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no experimentTemplate.id in {created}"))
        .to_string();
    let arn = template["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no experimentTemplate.arn in {created}"))
        .to_string();
    (id, arn)
}

/// The tags FIS's own reader reports for the template `id`.
pub(crate) async fn template_tags(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, read) = fis(
        router,
        "GET",
        &format!("/experimentTemplates/{}", encode_label(id)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetExperimentTemplate answered {status} {read}"
    );
    read["experimentTemplate"]["tags"].clone()
}

/// How many experiments FIS holds for the template `id`, read through its own listing.
pub(crate) async fn experiments_of(router: &MultiServiceRouter, case: &str, id: &str) -> usize {
    let (status, listed) = fis(
        router,
        "GET",
        &format!("/experiments?experimentTemplateId={}", encode_label(id)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListExperiments answered {status} {listed}"
    );
    listed["experiments"].as_array().map_or(0, Vec::len)
}

/// A schedule called `name` whose one occurrence is [`OCCURRENCE_IN`] seconds ahead,
/// pointed at the universal target `target` with `input` as its request and `dead_letter`
/// as the queue a failed occurrence is reported to.
async fn given_schedule(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    target: &str,
    role: &str,
    input: &str,
    dead_letter: &str,
) {
    let (status, created) = scheduler(
        router,
        "POST",
        &format!("/schedules/{name}"),
        Some(json!({
            "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
            "ScheduleExpressionTimezone": "UTC",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": target,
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

/// Which FIS operation the row's universal target names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    /// `fis:tagResource`, whose request names the resource by its ARN and carries the
    /// tags as a map member.
    TagResource,
    /// `fis:startExperiment`, whose request names the template by its id.
    StartExperiment,
}

/// How the row's `Target.Input` spells the invoked operation's members. Both reach the
/// operation under the model's own name, so a row of each pins that the spelling is
/// settled where the request is built rather than by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// The model's own lowerCamelCase (`resourceArn`).
    Model,
    /// The PascalCase an integration's parameters are written in (`ResourceArn`).
    Pascal,
}

/// What the row's execution role holds besides the dead-letter write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// The action the row's own call needs, on the resource its request names.
    TheCall,
    /// Nothing at all beyond the dead-letter write.
    Nothing,
    /// The action the row's call needs, but on ANOTHER template of the same account and
    /// Region.
    TheCallElsewhere,
}

/// One row of the table.
struct Row {
    case: &'static str,
    operation: Operation,
    spelling: Spelling,
    held: Held,
}

const ROWS: &[Row] = &[
    Row {
        case: "a tag write the role allows, written in the model's own spelling",
        operation: Operation::TagResource,
        spelling: Spelling::Model,
        held: Held::TheCall,
    },
    Row {
        case: "a tag write the role holds only on another template",
        operation: Operation::TagResource,
        spelling: Spelling::Pascal,
        held: Held::TheCallElsewhere,
    },
    Row {
        case: "an experiment start the role allows",
        operation: Operation::StartExperiment,
        spelling: Spelling::Model,
        held: Held::TheCall,
    },
    Row {
        case: "an experiment start whose role holds nothing of that action",
        operation: Operation::StartExperiment,
        spelling: Spelling::Pascal,
        held: Held::Nothing,
    },
];

impl Operation {
    /// The operation field of the target's ARN, in the lowerCamelCase the AWS SDK family
    /// names an operation in.
    pub(crate) fn named(self) -> &'static str {
        match self {
            Self::TagResource => "tagResource",
            Self::StartExperiment => "startExperiment",
        }
    }

    /// The IAM action this operation publishes.
    pub(crate) fn action(self) -> &'static str {
        match self {
            Self::TagResource => TAG_RESOURCE,
            Self::StartExperiment => START_EXPERIMENT,
        }
    }
}

/// The marker value the tag rows apply, derived from the row's index so one row's tag is
/// never another's.
pub(crate) fn marker(index: usize) -> String {
    format!("fired-{index}")
}

/// The tag key a tag row writes.
pub(crate) const TAG_KEY: &str = "fired";

/// What one prepared row carries into the assertions.
struct Prepared {
    row: &'static Row,
    index: usize,
    template_id: String,
    template_arn: String,
    dead_letter_url: String,
    input: String,
    target: String,
    role: String,
    schedule: String,
}

/// Every row: the occurrence makes the call the universal target names, under the
/// permissions `Target.RoleArn` carries — so an allowed call leaves the invoked
/// operation's own effect in FIS and dead-letters nothing, and a withheld one is reported
/// on the schedule's dead-letter queue and leaves FIS untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_fis_target_occurrence_is_delivered_or_dead_lettered() {
    let emulator = emulator();
    // Another template of the same account and Region, for the row whose grant is scoped
    // to a resource its own request does not name.
    let (_, other_arn) = given_template(&emulator, "the universal FIS table", "tpl-other").await;
    let mut prepared = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (template_id, template_arn) =
            given_template(&emulator, case, &format!("tpl-{index}")).await;
        let (dead_letter_url, dead_letter_arn) =
            given_queue(&emulator, case, &format!("fis-dlq-{index}")).await;
        // The role may always write to the row's dead-letter queue, so the report is
        // delivered whatever withheld the call itself.
        let mut grants = vec![(SEND_MESSAGE.to_string(), dead_letter_arn.clone())];
        // Either call acts on the row's own template: the tag write on the resource its
        // `resourceArn` names, the start on the template its `experimentTemplateId` names.
        let called_on = template_arn.clone();
        match row.held {
            Held::TheCall => grants.push((row.operation.action().to_string(), called_on)),
            Held::TheCallElsewhere => {
                grants.push((row.operation.action().to_string(), other_arn.clone()));
            }
            Held::Nothing => {}
        }
        let held: Vec<(&str, &str)> = grants
            .iter()
            .map(|(action, resource)| (action.as_str(), resource.as_str()))
            .collect();
        let role = given_execution_role_granting(
            &emulator,
            case,
            &format!("fis-universal-role-{index}"),
            &held,
        )
        .await;
        let input = match (row.operation, row.spelling) {
            (Operation::TagResource, Spelling::Model) => json!({
                "resourceArn": template_arn,
                "tags": { TAG_KEY: marker(index) },
            }),
            (Operation::TagResource, Spelling::Pascal) => json!({
                "ResourceArn": template_arn,
                "Tags": { TAG_KEY: marker(index) },
            }),
            (Operation::StartExperiment, Spelling::Model) => json!({
                "clientToken": format!("occurrence-{index}"),
                "experimentTemplateId": template_id,
            }),
            (Operation::StartExperiment, Spelling::Pascal) => json!({
                "ClientToken": format!("occurrence-{index}"),
                "ExperimentTemplateId": template_id,
            }),
        }
        .to_string();
        let target = format!("arn:aws:scheduler:::aws-sdk:fis:{}", row.operation.named());
        let schedule = format!("fis-universal-{index}");
        given_schedule(
            &emulator,
            case,
            &schedule,
            &target,
            &role,
            &input,
            &dead_letter_arn,
        )
        .await;
        prepared.push(Prepared {
            row,
            index,
            template_id,
            template_arn,
            dead_letter_url,
            input,
            target,
            role,
            schedule,
        });
    }

    // Each row's own assertion waits for the condition it expects; nothing is asserted
    // about how long the occurrence took.
    for state in &prepared {
        match state.row.held {
            Held::TheCall => assert_allowed(&emulator, state).await,
            Held::Nothing | Held::TheCallElsewhere => assert_withheld(&emulator, state).await,
        }
    }

    // Each allowed row's queue holds nothing and each withheld row's holds that ONE
    // report: a refusal of the request itself is reported once.
    let deadline = Instant::now() + QUIET_WINDOW;
    while Instant::now() < deadline {
        for state in &prepared {
            let case = state.row.case;
            let expected = match state.row.held {
                Held::TheCall => 0,
                Held::Nothing | Held::TheCallElsewhere => 1,
            };
            let held = received(&emulator, &state.dead_letter_url).await;
            assert_eq!(
                held.len(),
                expected,
                "case {case:?}: expected {expected} report(s) on the dead-letter queue, got \
                 {held:?}"
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A row whose role ALLOWS the call: the invoked operation's own effect is in FIS, read
/// through FIS's own reader.
async fn assert_allowed(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let deadline = Instant::now() + PATIENCE;
    loop {
        let observed = match state.row.operation {
            Operation::TagResource => {
                let tags = template_tags(emulator, case, &state.template_id).await;
                tags[TAG_KEY].as_str() == Some(marker(state.index).as_str())
            }
            Operation::StartExperiment => {
                experiments_of(emulator, case, &state.template_id).await == 1
            }
        };
        if observed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the universal target {:?} to make its call, got tags {:?} \
             and {} experiment(s)",
            state.target,
            template_tags(emulator, case, &state.template_id).await,
            experiments_of(emulator, case, &state.template_id).await
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A row whose role WITHHOLDS the call: the schedule's dead-letter queue holds one report
/// carrying the request the attempt made and the refusal that ended it, and FIS holds no
/// effect of the call at all.
async fn assert_withheld(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let reported = messages_once(emulator, &state.dead_letter_url, 1, PATIENCE).await;
    let message = reported.first().unwrap_or_else(|| {
        panic!(
            "case {case:?}: nothing reached the dead-letter queue of {:?}",
            state.target
        )
    });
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
        ACCESS_DENIED,
        "case {case:?}: expected the invoked service's own refusal code, got {message}"
    );
    assert_eq!(
        attribute("TARGET_ARN"),
        state.target,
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
    // The policy admitted no retry, so the report is of the occurrence's first and only
    // attempt.
    assert_eq!(
        attribute("RETRY_ATTEMPTS"),
        "0",
        "case {case:?}: expected no retry to be reported, got {message}"
    );
    // AWS's authorization sentence: the session the execution role was assumed under, the
    // action the operation publishes and the resource the request named.
    let detail = attribute("ERROR_MESSAGE");
    let role_name = state.role.rsplit('/').next().unwrap_or_default();
    let session = format!("arn:aws:sts::{}:assumed-role/{role_name}/", account_id());
    let action = state.row.operation.action();
    let sentence = format!(
        " is not authorized to perform: {action} on resource: {} because no identity-based \
         policy allows the {action} action",
        state.template_arn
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
    let tags = template_tags(emulator, case, &state.template_id).await;
    assert!(
        tags[TAG_KEY].is_null(),
        "case {case:?}: expected the withheld call to leave the template untagged, got {tags:?}"
    );
    let experiments = experiments_of(emulator, case, &state.template_id).await;
    assert_eq!(
        experiments, 0,
        "case {case:?}: expected the withheld call to start no experiment, got {experiments}"
    );
}
