// SPDX-License-Identifier: CC0-1.0

//! A UNIVERSAL target naming an operation of AWS Batch is INVOKED: end to end over the
//! wire through the real `MultiServiceRouter`, with AWS Batch, Amazon SQS and IAM mounted
//! beside EventBridge Scheduler on ONE engine — so the occurrence is asserted where a
//! client observes it, in the tags AWS Batch's own `ListTagsForResource` reports for the
//! resource the call acts on.
//!
//! RULE: a universal target names the CALL itself
//! (`arn:<partition>:scheduler:::aws-sdk:<service>:<operation>`), and at each occurrence
//! EventBridge Scheduler makes that call under `Target.RoleArn`, with `Target.Input` —
//! its schedule context attributes substituted — as the operation's own request, for
//! EVERY service this emulator states the wire facts and the operation's bindings of. The
//! call is subject to the IAM action that operation publishes over the resource its
//! REQUEST names, so a role whose permissions allow it sees the operation's own effect in
//! the called service and a role whose permissions do not withholds the call, which is
//! then reported to the queue `Target.DeadLetterConfig.Arn` names.
//!
//! The rows span the class rather than one recorded case: they differ along the GROUP the
//! firing schedule lives in (the built-in one and a created one, which is what the
//! schedule's own ARN carries), along the SPELLING `Target.Input` writes the invoked
//! operation's members in (the model's own lowerCamelCase and the PascalCase an
//! integration writes), along the context attribute the tag VALUE is written with (the
//! firing schedule's ARN, the occurrence's scheduled time, and a literal carrying no
//! attribute at all), along how many tags one request carries (one and two), and along
//! whether the role allows the call (allowed, withheld because the role holds nothing of
//! that action, and withheld because it holds the action on ANOTHER resource of the same
//! service).
//!
//! Nothing here waits for a fixed span: each wait watches for the CONDITION it expects
//! until a generous deadline.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::dead_letter_delivery::{messages_once, received};
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, given_queue, scheduler, seconds_from_now,
    POLL_INTERVAL, REGION,
};
use crate::wire_harness::{account_id, encode_label};

/// How long a wait watches for the condition it expects. Every schedule below states its
/// one occurrence [`OCCURRENCE_IN`] seconds ahead, so this is room for the clock's tick,
/// the call and the dead-letter delivery rather than a latency expectation.
const PATIENCE: Duration = Duration::from_secs(90);

/// How long a check of an ABSENCE keeps looking, so a delivery this emulator would have
/// made has had its chance. Nothing is asserted about how long anything took.
const QUIET_WINDOW: Duration = Duration::from_secs(10);

/// How far ahead of the clock every schedule below states its one occurrence.
const OCCURRENCE_IN: u64 = 6;

/// The IAM action the delivery of a dead-letter message is authorized by — the
/// `sqs:SendMessage` AWS documents for a schedule's dead-letter queue.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The IAM action the invoked AWS Batch operation publishes, which is the one a universal
/// target naming it is subject to ("Actions defined by AWS Batch", IAM Service
/// Authorization Reference: this service publishes its tag write under its own operation
/// name).
pub(crate) const TAG_RESOURCE: &str = "batch:TagResource";

/// The code AWS's authorization layer names a refusal by for a service whose invoked
/// operation models no access error of its own — the AWS-common code, which is what a
/// report of a withheld AWS Batch call carries.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The tag every scheduling policy below is CREATED with: a universal target's tag write
/// merges over the tags the resource already holds, so this one survives every row.
const BASE_TAG: (&str, &str) = ("owner", "the-universal-batch-suite");

/// The context attribute that stands for the firing schedule's own ARN.
pub(crate) const SCHEDULE_ARN_ATTRIBUTE: &str = "<aws.scheduler.schedule-arn>";

/// The context attribute that stands for the occurrence's scheduled time.
const SCHEDULED_TIME_ATTRIBUTE: &str = "<aws.scheduler.scheduled-time>";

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
        service_com_amazonaws_batch_awsbatchv20160810::EmulatedService::new(engine),
    );
    router
}

/// One restJson1 call against AWS Batch, the way a signed SDK call is addressed: the
/// service's own host and credential scope, which is what routes it.
async fn batch(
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
        .header("host", format!("batch.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/batch/\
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

/// A scheduling policy called `name`, created carrying [`BASE_TAG`]: its ARN, which is
/// what a universal target's request names it by.
pub(crate) async fn given_scheduling_policy(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let (status, created) = batch(
        router,
        "POST",
        "/v1/createschedulingpolicy",
        Some(json!({
            "name": name,
            "fairsharePolicy": { "shareDistribution": [] },
            "tags": { BASE_TAG.0: BASE_TAG.1 },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedulingPolicy answered {status} {created}"
    );
    created["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no arn in {created}"))
        .to_string()
}

/// The tags AWS Batch's own `ListTagsForResource` reports for `resource_arn`, as an
/// ordered map so an assertion reads them in one stable order.
pub(crate) async fn listed_tags(
    router: &MultiServiceRouter,
    case: &str,
    resource_arn: &str,
) -> BTreeMap<String, String> {
    let (status, read) = batch(
        router,
        "GET",
        &format!("/v1/tags/{}", encode_label(resource_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource answered {status} {read}"
    );
    read["tags"]
        .as_object()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|(key, value)| (key, value.as_str().unwrap_or_default().to_string()))
        .collect()
}

/// A schedule group called `name`, for the rows whose firing schedule does not live in the
/// built-in one.
pub(crate) async fn given_group(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, created) =
        scheduler(router, "POST", &format!("/schedule-groups/{name}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateScheduleGroup answered {status} {created}"
    );
}

/// The universal target every row below points at: the AWS SDK family's own name for one
/// operation of one service, under this service's ARN namespace and with neither Region
/// nor account.
pub(crate) const UNIVERSAL_TARGET: &str = "arn:aws:scheduler:::aws-sdk:batch:tagResource";

/// What one row's schedule is written as.
struct Plan<'a> {
    name: &'a str,
    /// The group it is written in, which is what its own ARN carries.
    group: &'a str,
    /// The instant its one occurrence falls at.
    at: SystemTime,
    role: &'a str,
    /// `Target.Input`, the invoked operation's own request.
    input: &'a str,
    /// The ARN of the queue a failed occurrence is reported to.
    dead_letter: &'a str,
}

/// The schedule `plan` describes, pointed at [`UNIVERSAL_TARGET`]; the ARN the create
/// reports for it.
///
/// `GroupName` travels in the request BODY, which is where this operation's own model
/// binds it (`smithy_query(query="operation",operation="CreateSchedule")`: `Name` is its
/// one `httpLabel` and `GroupName` carries no binding of its own).
async fn given_schedule(router: &MultiServiceRouter, case: &str, plan: &Plan<'_>) -> String {
    let (status, created) = scheduler(
        router,
        "POST",
        &format!("/schedules/{}", plan.name),
        Some(json!({
            "GroupName": plan.group,
            "ScheduleExpression": format!("at({})", at_expression_body(plan.at)),
            "ScheduleExpressionTimezone": "UTC",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": UNIVERSAL_TARGET,
                "RoleArn": plan.role,
                "Input": plan.input,
                // A refusal of the request itself is the occurrence's last attempt
                // whatever the policy admits; the policy is stated all the same, so the
                // report is of an occurrence that retried nothing.
                "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 300 },
                "DeadLetterConfig": { "Arn": plan.dead_letter },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule answered {status} {created}"
    );
    created["ScheduleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no ScheduleArn in {created}"))
        .to_string()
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

/// What the row writes as the VALUE of each tag it applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// The context attribute standing for the firing schedule's own ARN.
    ScheduleArn,
    /// The context attribute standing for the occurrence's scheduled time.
    ScheduledTime,
    /// Text carrying no context attribute at all.
    Literal,
}

/// What the row's execution role holds besides the dead-letter write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    /// The action the row's own call needs, on the resource its request names.
    TheCall,
    /// Nothing at all beyond the dead-letter write.
    Nothing,
    /// The action the row's call needs, but on ANOTHER scheduling policy of the same
    /// account and Region.
    TheCallElsewhere,
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The group the firing schedule lives in, which is what its own ARN carries.
    group: &'static str,
    spelling: Spelling,
    written: Written,
    /// How many tags the row's one request carries.
    tags: usize,
    held: Held,
}

/// The group every row that does not use the built-in one fires from.
const CREATED_GROUP: &str = "batch-universal-group";

const ROWS: &[Row] = &[
    Row {
        case: "the firing schedule's own ARN, from the built-in group, in the model's \
               spelling",
        group: "default",
        spelling: Spelling::Model,
        written: Written::ScheduleArn,
        tags: 1,
        held: Held::TheCall,
    },
    Row {
        case: "the firing schedule's own ARN, from a created group, in an integration's \
               spelling",
        group: CREATED_GROUP,
        spelling: Spelling::Pascal,
        written: Written::ScheduleArn,
        tags: 1,
        held: Held::TheCall,
    },
    Row {
        case: "two tags carrying the occurrence's scheduled time",
        group: CREATED_GROUP,
        spelling: Spelling::Model,
        written: Written::ScheduledTime,
        tags: 2,
        held: Held::TheCall,
    },
    Row {
        case: "a literal value, whose role holds nothing of that action",
        group: "default",
        spelling: Spelling::Pascal,
        written: Written::Literal,
        tags: 1,
        held: Held::Nothing,
    },
    Row {
        case: "the firing schedule's own ARN, whose role holds the action on another \
               policy",
        group: CREATED_GROUP,
        spelling: Spelling::Model,
        written: Written::ScheduleArn,
        tags: 1,
        held: Held::TheCallElsewhere,
    },
];

/// The tag keys row `index` writes, one per tag it carries.
fn keys(index: usize, tags: usize) -> Vec<String> {
    (0..tags)
        .map(|which| format!("fired-{index}-{which}"))
        .collect()
}

/// What one prepared row carries into the assertions.
struct Prepared {
    row: &'static Row,
    /// The tag keys this row's request applies, each with the value the occurrence must
    /// have written for it.
    expected: Vec<(String, String)>,
    dead_letter_url: String,
    policy_arn: String,
}

/// Every row: the occurrence makes the AWS SDK call the universal target names, with
/// `Target.Input`'s context attributes substituted, under the permissions
/// `Target.RoleArn` carries — so an allowed call leaves the invoked operation's own effect
/// in AWS Batch and dead-letters nothing, and a withheld one is reported on the schedule's
/// dead-letter queue and leaves the resource's tags alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_batch_target_occurrence_tags_the_resource_its_input_names() {
    let emulator = emulator();
    let table = "the universal AWS Batch table";
    given_group(&emulator, table, CREATED_GROUP).await;
    // ONE policy every row's call acts on, so the merge every row's tag write performs is
    // asserted over the same resource, and a second policy for the row whose grant is
    // scoped to a resource its own request does not name.
    let policy_arn = given_scheduling_policy(&emulator, table, "universal-batch-policy").await;
    let other_arn = given_scheduling_policy(&emulator, table, "another-batch-policy").await;
    let mut prepared = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (dead_letter_url, dead_letter_arn) =
            given_queue(&emulator, case, &format!("batch-dlq-{index}")).await;
        // The role may always write to the row's dead-letter queue, so the report is
        // delivered whatever withheld the call itself.
        let mut grants = vec![(SEND_MESSAGE.to_string(), dead_letter_arn.clone())];
        match row.held {
            Held::TheCall => grants.push((TAG_RESOURCE.to_string(), policy_arn.clone())),
            Held::TheCallElsewhere => grants.push((TAG_RESOURCE.to_string(), other_arn.clone())),
            Held::Nothing => {}
        }
        let held: Vec<(&str, &str)> = grants
            .iter()
            .map(|(action, resource)| (action.as_str(), resource.as_str()))
            .collect();
        let role = given_execution_role_granting(
            &emulator,
            case,
            &format!("batch-universal-role-{index}"),
            &held,
        )
        .await;
        let schedule = format!("batch-universal-{index}");
        let at = seconds_from_now(OCCURRENCE_IN);
        // What the row writes for each tag, and what the occurrence must leave behind for
        // it: a context attribute is substituted, and a literal travels as it stands.
        let (value, expected_value) = match row.written {
            Written::ScheduleArn => (
                SCHEDULE_ARN_ATTRIBUTE.to_string(),
                format!(
                    "arn:aws:scheduler:{REGION}:{}:schedule/{}/{schedule}",
                    account_id(),
                    row.group
                ),
            ),
            Written::ScheduledTime => {
                // The scheduled-time attribute is the occurrence's own instant in UTC to
                // the second, which is the instant the `at(...)` expression names.
                let published = format!("{}Z", at_expression_body(at));
                (SCHEDULED_TIME_ATTRIBUTE.to_string(), published)
            }
            Written::Literal => {
                let literal = format!("literal-{index}");
                (literal.clone(), literal)
            }
        };
        let expected: Vec<(String, String)> = keys(index, row.tags)
            .into_iter()
            .map(|key| (key, expected_value.clone()))
            .collect();
        let mut tags = serde_json::Map::new();
        for (key, _) in &expected {
            tags.insert(key.clone(), Value::String(value.clone()));
        }
        let tags = Value::Object(tags);
        let input = match row.spelling {
            Spelling::Model => json!({ "resourceArn": policy_arn, "tags": tags }),
            Spelling::Pascal => json!({ "ResourceArn": policy_arn, "Tags": tags }),
        }
        .to_string();
        let schedule_arn = given_schedule(
            &emulator,
            case,
            &Plan {
                name: &schedule,
                group: row.group,
                at,
                role: &role,
                input: &input,
                dead_letter: &dead_letter_arn,
            },
        )
        .await;
        // The ARN the schedule-arn attribute stands for is the schedule's own, which
        // carries the group it was written in: the expectation is the total function of
        // the account, the Region, the group and the name a schedule ARN is, and the
        // create's own answer is held to it.
        assert_eq!(
            schedule_arn,
            format!(
                "arn:aws:scheduler:{REGION}:{}:schedule/{}/{schedule}",
                account_id(),
                row.group
            ),
            "case {case:?}: expected the schedule's ARN to carry its own group"
        );
        prepared.push(Prepared {
            row,
            expected,
            dead_letter_url,
            policy_arn: policy_arn.clone(),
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

    // The tag the policy was CREATED with is still on it: a tag write merges over what the
    // resource already holds rather than replacing it.
    let tags = listed_tags(&emulator, table, &policy_arn).await;
    assert_eq!(
        tags.get(BASE_TAG.0).map(String::as_str),
        Some(BASE_TAG.1),
        "case {table:?}: expected the policy's own tag to survive every occurrence, got \
         {tags:?}"
    );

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

/// A row whose role ALLOWS the call: every tag its `Target.Input` named is on the policy,
/// carrying the value the substituted attribute stands for, read through AWS Batch's own
/// `ListTagsForResource`.
async fn assert_allowed(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let deadline = Instant::now() + PATIENCE;
    loop {
        let tags = listed_tags(emulator, case, &state.policy_arn).await;
        let observed = state
            .expected
            .iter()
            .all(|(key, value)| tags.get(key) == Some(value));
        if observed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the universal target to apply {:?}, got {tags:?}",
            state.expected
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A row whose role WITHHOLDS the call: the schedule's dead-letter queue holds one report
/// naming the refusal that ended the occurrence, and the policy carries none of the tags
/// the call would have written.
async fn assert_withheld(emulator: &MultiServiceRouter, state: &Prepared) {
    let case = state.row.case;
    let reported = messages_once(emulator, &state.dead_letter_url, 1, PATIENCE).await;
    let message = reported
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: nothing reached the dead-letter queue"));
    let code = message["MessageAttributes"]["ERROR_CODE"]["StringValue"]
        .as_str()
        .unwrap_or_default();
    assert_eq!(
        code, ACCESS_DENIED,
        "case {case:?}: expected the invoked service's own refusal code, got {message}"
    );
    let tags = listed_tags(emulator, case, &state.policy_arn).await;
    for (key, _) in &state.expected {
        assert!(
            !tags.contains_key(key),
            "case {case:?}: expected the withheld call to write no {key:?}, got {tags:?}"
        );
    }
}
