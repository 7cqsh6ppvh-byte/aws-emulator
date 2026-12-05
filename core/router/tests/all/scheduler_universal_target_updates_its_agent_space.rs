// SPDX-License-Identifier: CC0-1.0

//! EventBridge Scheduler's UNIVERSAL target makes the API call its ARN names: here
//! Security Agent's own `UpdateAgentSpace`, over the assembled router.
//!
//! RULE: a `Target.Arn` of the form `arn:<partition>:scheduler:::aws-sdk:<service>:
//! <operation>` names a CALL rather than a resource — EventBridge Scheduler "supports
//! templated target that invoke common API operations, as well as universal targets that
//! you can customize to invoke over 6,000 API operations across more than 270 services"
//! (`Target`) — so at each occurrence Scheduler acts as `Target.RoleArn` and makes THAT
//! operation's call with `Target.Input` ("the text, or well-formed JSON, passed to the
//! target") as the operation's own request, keyed as an AWS SDK request document keys that
//! operation's members. The effect a client then observes is the one that operation has,
//! read through the invoked service's own API; a request that operation REFUSES has no
//! effect at all and the failed event reaches the queue the schedule names for one, under
//! the code that operation answered. A one-time schedule whose
//! `ActionAfterCompletion` is `DELETE` is gone once its occurrence has been delivered.
//!
//! Only a cross-service suite can pin this: the schedule and the occurrence are
//! EventBridge Scheduler's, the agent space and every refusal about one are Security
//! Agent's own records, the execution role is IAM's, and the dead-letter queue is Amazon
//! SQS's.
//!
//! The rows differ along what the rule generalises over: WHICH members of the invoked
//! operation's request the `Input` carries (the name and the description together, the
//! description alone, the name alone), the SPELLING those members are keyed under (the
//! PascalCase an SDK request document uses, and the invoked model's own lowerCamelCase
//! beside it), what the schedule does with itself afterwards (`DELETE`, and the default
//! that leaves it), and whether the request names a record the invoked service holds at
//! all.
//!
//! Nothing here waits for a fixed span: every schedule names an instant seconds ahead, and
//! the suite watches for the CONDITION — the agent space the invoked operation changed,
//! the message the dead-letter queue holds — until a generous deadline.

use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lambda_handler_invalidates_its_distribution::{build_router, call, REGION};
use crate::scheduler_universal_target_invalidates_its_distribution::{
    dead_lettered, given_execution_role, given_queue,
};

/// How long this suite watches for the condition it expects, and how often it looks. Every
/// schedule below names an instant seconds ahead, so the deadline is room for the clock's
/// tick and the calls on a loaded host rather than a latency expectation of its own — it is
/// reached only where nothing was invoked at all.
const PATIENCE: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How far ahead each schedule's one occurrence is placed.
const OCCURRENCE_IN: Duration = Duration::from_secs(5);

/// The universal target every row names: Security Agent's `UpdateAgentSpace`, written the
/// way the AWS SDK integration family names an operation — the SDK SERVICE ID and that
/// SDK's own operation name in lowerCamelCase.
const UNIVERSAL_TARGET: &str = "arn:aws:scheduler:::aws-sdk:securityagent:updateAgentSpace";

/// The IAM action that operation publishes, which is what an execution role making the
/// call has to be allowed ("Actions defined by AWS Security Agent", IAM Service
/// Authorization Reference: each operation publishes its permission under its own name).
const UPDATE_AGENT_SPACE: &str = "securityagent:UpdateAgentSpace";

/// The IAM action the delivery of a dead-letter message is authorized by — the
/// `sqs:SendMessage` AWS documents for a schedule's dead-letter queue.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The error code Security Agent's `UpdateAgentSpace` answers a request naming an agent
/// space it does not hold with (`ResourceNotFoundException`, HTTP 404).
const NOT_FOUND_CODE: &str = "ResourceNotFoundException";

/// An agent-space id no `CreateAgentSpace` minted, which is what the row naming a record
/// the invoked operation holds nothing for carries.
const ABSENT_AGENT_SPACE: &str = "as-no-such-agent-space";

/// The name and the description every agent space is created with, so what a row's
/// occurrence changed is told from what it was created as.
const CREATED_NAME: &str = "before-the-schedule";
const CREATED_DESCRIPTION: &str = "before";

/// One Security Agent call (`restJson1`), as its status and the parsed body.
async fn securityagent(router: &MultiServiceRouter, path: &str, body: &Value) -> (u16, Value) {
    let answered = call(
        router,
        "securityagent",
        &format!("securityagent.{REGION}.amazonaws.com"),
        "POST",
        path,
        "application/json",
        &body.to_string(),
    )
    .await;
    let parsed = match answered.body.is_empty() {
        true => Value::Null,
        false => serde_json::from_str(&answered.body).unwrap_or(Value::Null),
    };
    (answered.status, parsed)
}

/// One EventBridge Scheduler control-plane call (`restJson1`), as its status and the parsed
/// body.
async fn scheduler(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|body| body.to_string()).unwrap_or_default();
    let answered = call(
        router,
        "scheduler",
        &format!("scheduler.{REGION}.amazonaws.com"),
        method,
        path,
        "application/json",
        &payload,
    )
    .await;
    let parsed = match answered.body.is_empty() {
        true => Value::Null,
        false => serde_json::from_str(&answered.body).unwrap_or(Value::Null),
    };
    (answered.status, parsed)
}

/// An agent space of this account, created through Security Agent's own API: its id.
async fn given_agent_space(router: &MultiServiceRouter, case: &str) -> String {
    let (status, created) = securityagent(
        router,
        "/CreateAgentSpace",
        &json!({ "name": CREATED_NAME, "description": CREATED_DESCRIPTION }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAgentSpace must succeed, got {status} with {created}"
    );
    created["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no agentSpaceId in {created}"))
        .to_string()
}

/// The name and the description Security Agent's own reader reports for the agent space
/// `id`, or `None` when it holds no such record.
async fn agent_space(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
) -> Option<(String, String)> {
    let (status, read) = securityagent(
        router,
        "/BatchGetAgentSpaces",
        &json!({ "agentSpaceIds": [id] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: BatchGetAgentSpaces must answer, got {status} with {read}"
    );
    let held = read["agentSpaces"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|space| space["agentSpaceId"].as_str() == Some(id))?;
    Some((
        held["name"].as_str().unwrap_or_default().to_string(),
        held["description"].as_str().unwrap_or_default().to_string(),
    ))
}

/// `at` as an `at(...)` expression's body states it: a local date and time with no offset,
/// which with `ScheduleExpressionTimezone` `UTC` is read in UTC.
fn at_expression_body(at: SystemTime) -> String {
    let rendered = ::aws_smithy_types::DateTime::from(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("an instant renders as ISO-8601");
    rendered.trim_end_matches('Z').to_string()
}

/// A whole number of seconds ahead of now, which is the resolution an `at(...)` expression
/// states an instant at.
fn whole_seconds_ahead(ahead: Duration) -> SystemTime {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    SystemTime::UNIX_EPOCH + Duration::from_secs(now) + ahead
}

/// A one-time schedule whose universal target carries `input` as the invoked operation's
/// request, with `queue` as the queue its failed events go to and `after` as what the
/// schedule does with itself once its occurrence is done.
async fn given_schedule(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role: &str,
    queue: &str,
    input: &str,
    after: Option<&str>,
) {
    let mut written = json!({
        "ScheduleExpression":
            format!("at({})", at_expression_body(whole_seconds_ahead(OCCURRENCE_IN))),
        "ScheduleExpressionTimezone": "UTC",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "ENABLED",
        "Target": {
            "Arn": UNIVERSAL_TARGET,
            "RoleArn": role,
            "Input": input,
            // A refusal of the request itself is the occurrence's last attempt whatever
            // the policy admits; the policy is stated all the same, so a report is of an
            // occurrence that retried nothing.
            "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 300 },
            "DeadLetterConfig": { "Arn": queue },
        },
    });
    if let Some(after) = after {
        written["ActionAfterCompletion"] = json!(after);
    }
    let (status, created) = scheduler(
        router,
        "POST",
        &format!("/schedules/{name}"),
        Some(written),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule must succeed, got {status} with {created}"
    );
}

/// WHICH members of the invoked operation's request a row's `Input` carries, and under
/// which spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carries {
    /// The name and the description, keyed as an AWS SDK request document keys them.
    NameAndDescription,
    /// The same two members keyed as the invoked model's own wire form spells them,
    /// beside the one member the request requires.
    ModelSpelling,
    /// The description alone, leaving the name as the agent space was created with.
    DescriptionOnly,
    /// The name alone, leaving the description as it was.
    NameOnly,
}

/// One row: what the request carries, what the schedule does with itself afterwards, and
/// whether it names an agent space the invoked service holds.
struct Row {
    case: &'static str,
    carries: Carries,
    /// `Target.Input`'s own `ActionAfterCompletion`, `None` for the default.
    after: Option<&'static str>,
    /// Whether the request names the row's own agent space, rather than one no create
    /// minted.
    names_the_record: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the name and the description, on a schedule that deletes itself afterwards",
        carries: Carries::NameAndDescription,
        after: Some("DELETE"),
        names_the_record: true,
    },
    Row {
        case: "the same two members in the invoked model's own spelling",
        carries: Carries::ModelSpelling,
        after: None,
        names_the_record: true,
    },
    Row {
        case: "the description alone, leaving the name as created",
        carries: Carries::DescriptionOnly,
        after: None,
        names_the_record: true,
    },
    Row {
        case: "the name alone, leaving the description as created",
        carries: Carries::NameOnly,
        after: Some("NONE"),
        names_the_record: true,
    },
    Row {
        case: "a request naming an agent space the invoked service does not hold",
        carries: Carries::NameAndDescription,
        after: None,
        names_the_record: false,
    },
];

/// The name a row's occurrence sets, derived from the row's index so one row's value is
/// never another's.
fn updated_name(index: usize) -> String {
    format!("after-the-schedule-{index}")
}

/// The description a row's occurrence sets, likewise its own.
fn updated_description(index: usize) -> String {
    format!("updated-by-schedule-{index}")
}

impl Row {
    /// The request this row's `Target.Input` carries for the agent space `id`.
    fn input(&self, id: &str, index: usize) -> String {
        match self.carries {
            Carries::NameAndDescription => json!({
                "AgentSpaceId": id,
                "Name": updated_name(index),
                "Description": updated_description(index),
            }),
            Carries::ModelSpelling => json!({
                "AgentSpaceId": id,
                "name": updated_name(index),
                "description": updated_description(index),
            }),
            Carries::DescriptionOnly => json!({
                "AgentSpaceId": id,
                "Description": updated_description(index),
            }),
            Carries::NameOnly => json!({
                "AgentSpaceId": id,
                "Name": updated_name(index),
            }),
        }
        .to_string()
    }

    /// What Security Agent's own reader must report for this row's agent space once the
    /// occurrence has been delivered: every member the request carried, and what the agent
    /// space was created with for every member it did not.
    fn expected(&self, index: usize) -> (String, String) {
        match self.carries {
            Carries::NameAndDescription | Carries::ModelSpelling => {
                (updated_name(index), updated_description(index))
            }
            Carries::DescriptionOnly => {
                (CREATED_NAME.to_string(), updated_description(index))
            }
            Carries::NameOnly => (updated_name(index), CREATED_DESCRIPTION.to_string()),
        }
    }
}

/// What one prepared row carries into the assertions.
struct Prepared {
    row: &'static Row,
    index: usize,
    agent_space: String,
    schedule: String,
    input: String,
}

/// Every row: the occurrence makes the `UpdateAgentSpace` call the universal target names,
/// so Security Agent's own reader reports the members the `Input` carried and leaves the
/// rest as they were — and the row whose request names no agent space of the account
/// changes nothing, its failed event reaching the queue the schedule names under the code
/// that operation itself answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_universal_target_updates_the_agent_space_its_input_names() {
    let router = build_router();
    let (dead_letter_url, dead_letter_arn) =
        given_queue(&router, "scheduler-universal-agent-space-failures").await;
    // One execution role for every row: the call AWS documents for this target, and the
    // write of a failed event. What each row reads is the ANSWER the invoked operation
    // gave its request, so no row is stopped short by the role's own permissions.
    let role = given_execution_role(
        &router,
        "every row",
        "scheduler-universal-agent-space-role",
        &[
            (UPDATE_AGENT_SPACE, "*"),
            (SEND_MESSAGE, dead_letter_arn.as_str()),
        ],
    )
    .await;

    let mut prepared: Vec<Prepared> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let agent_space_id = given_agent_space(&router, case).await;
        let named = match row.names_the_record {
            true => agent_space_id.as_str(),
            false => ABSENT_AGENT_SPACE,
        };
        let input = row.input(named, index);
        let schedule = format!("universal-agent-space-{index}");
        given_schedule(
            &router,
            case,
            &schedule,
            &role,
            &dead_letter_arn,
            &input,
            row.after,
        )
        .await;
        prepared.push(Prepared {
            row,
            index,
            agent_space: agent_space_id,
            schedule,
            input,
        });
    }

    let served: Vec<&Prepared> = prepared
        .iter()
        .filter(|state| state.row.names_the_record)
        .collect();
    let refused = prepared.len() - served.len();

    // Wait for the CONDITION each row expects: the agent space every served row's call
    // changed, and one failed event per refused one. Nothing is asserted about how long
    // the occurrence took.
    let mut failures: Vec<Value> = Vec::new();
    let began = Instant::now();
    loop {
        let mut delivered = 0;
        for state in &served {
            let read = agent_space(&router, state.row.case, &state.agent_space).await;
            if read == Some(state.row.expected(state.index)) {
                delivered += 1;
            }
        }
        if failures.len() < refused {
            failures.extend(dead_lettered(&router, &dead_letter_url).await);
        }
        if delivered == served.len() && failures.len() >= refused {
            break;
        }
        assert!(
            began.elapsed() < PATIENCE,
            "the universal target did not make its call for every schedule: expected \
             {} agent space(s) updated and {refused} failed event(s), got {delivered} and \
             {failures:?}",
            served.len()
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }

    // Each served row's agent space carries exactly the members its request named, and
    // what the request left out is what the create left there.
    for state in &served {
        let case = state.row.case;
        let read = agent_space(&router, case, &state.agent_space).await;
        let expected = state.row.expected(state.index);
        assert_eq!(
            read,
            Some(expected.clone()),
            "case {case:?}: expected the agent space to read {expected:?} after the \
             occurrence, got {read:?}"
        );
    }

    // The refused row's call had no effect on the record it named — there is none — and
    // every agent space of a served row is still its own, so no row's call reached
    // another's record.
    for state in &prepared {
        if state.row.names_the_record {
            continue;
        }
        let case = state.row.case;
        let read = agent_space(&router, case, &state.agent_space).await;
        assert_eq!(
            read,
            Some((CREATED_NAME.to_string(), CREATED_DESCRIPTION.to_string())),
            "case {case:?}: the refused call must leave this row's own agent space as it \
             was created, got {read:?}"
        );
        let absent = agent_space(&router, case, ABSENT_AGENT_SPACE).await;
        assert_eq!(
            absent, None,
            "case {case:?}: the refused call must create no record for the id it named, got \
             {absent:?}"
        );
    }

    // The refused row's failed event is the request the invocation made, reported under
    // the code the invoked operation itself answered and naming the target it was for.
    assert_eq!(
        failures.len(),
        refused,
        "expected one failed event per refused call, got {failures:?}"
    );
    let denied = prepared
        .iter()
        .find(|state| !state.row.names_the_record)
        .expect("the table carries a refused row");
    for message in &failures {
        let attribute = |name: &str| {
            message["MessageAttributes"][name]["StringValue"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        assert_eq!(
            (
                message["Body"].as_str(),
                attribute("TARGET_ARN").as_str(),
                attribute("ERROR_CODE").as_str()
            ),
            (
                Some(denied.input.as_str()),
                UNIVERSAL_TARGET,
                NOT_FOUND_CODE
            ),
            "the failed event must be the request the invocation made, under the code the \
             invoked operation answered and naming the target, got {message}"
        );
    }

    // A schedule whose `ActionAfterCompletion` is `DELETE` is gone once its occurrence has
    // been delivered; every other row's schedule is still there.
    for state in &prepared {
        let case = state.row.case;
        let deletes_itself = state.row.after == Some("DELETE");
        let expected = if deletes_itself { 404 } else { 200 };
        let began = Instant::now();
        loop {
            let (status, read) =
                scheduler(&router, "GET", &format!("/schedules/{}", state.schedule), None).await;
            if status == expected {
                break;
            }
            assert!(
                began.elapsed() < PATIENCE,
                "case {case:?}: expected GetSchedule({}) to answer {expected} after the \
                 occurrence, last saw {status} with {read}",
                state.schedule
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }
}
