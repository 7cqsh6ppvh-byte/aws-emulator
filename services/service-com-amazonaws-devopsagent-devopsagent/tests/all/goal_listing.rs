// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListGoals`
//! (POST `/backlog/agent-space/{agentSpaceId}/goals/list`).
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.
//!
//! The rules under test:
//!
//! * The listing reports exactly the goals stored in the named agent space, each
//!   rendered from the stored record, and reporting them changes nothing a later
//!   caller sees.
//! * An agent space is created holding the service's own on-call report goal: no
//!   operation of this service creates a goal, so that goal is what a listing of a
//!   freshly created space reports.
//! * `status` and `goalType` each narrow the listing to the goals whose stored value
//!   is the one named, and narrow it together when both are named.
//! * A page is bounded by `limit` and resumed by an opaque `nextToken` that names the
//!   position the page stopped after, exclusively; the last page carries no token,
//!   and walking the pages yields the whole listing once.
//! * A `nextToken` this service did not issue names no position in the listing and is
//!   refused as invalid (400 `ValidationException`).
//! * A goal is reachable only through the agent space that owns it, so a listing
//!   addressed to a space the caller cannot reach fails closed (403).
//!
//! Each table spans its class rather than one row: the seeded goals differ in status
//! (every value the model declares), in goal type (both values), in which optional
//! members they carry, in whether they are evaluated on a schedule at all and in the
//! revision they are at; the page sizes cover both published bounds of `limit`, sizes
//! that do and do not divide the listing, and one past either bound.
//!
//! Only the agent-space create mints a goal, so the rows beyond that one goal are
//! seeded into the same shared store the handler reads through — which is what makes
//! the 200 path a read of persisted state rather than a value the request carried.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::ops::types::GoalSchedule;
use service_com_amazonaws_devopsagent_devopsagent::state::{
    service_state, GoalRecord, INVALID_PAGINATION_TOKEN_MESSAGE,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The region the credential scope above names, which is the region every ARN these
/// requests report is minted in.
const REGION: &str = "us-west-2";

/// The published bounds of `ListGoalsInput$limit` (`@range(min: 1, max: 100)`), from
/// `smithy_query(query="operation", operation="ListGoals")`.
const LIMIT_MIN: i64 = 1;
const LIMIT_MAX: i64 = 100;

/// The published bound of `ListGoalsInput$nextToken` (`NextToken`,
/// `@length(min: 1, max: 2048)`), from
/// `smithy_query(query="operation", operation="ListGoals")`.
const NEXT_TOKEN_MAX_LEN: usize = 2048;

/// The values `GoalStatus` declares — `smithy_query(query="shape",
/// shape="GoalStatus")`.
const STATUS_VALUES: [&str; 3] = ["ACTIVE", "PAUSED", "COMPLETE"];

/// The values `GoalType` declares — `smithy_query(query="shape", shape="GoalType")`.
const TYPE_VALUES: [&str; 2] = ["CUSTOMER_DEFINED", "ONCALL_REPORT"];

/// One emulator: a single shared engine behind the production router, handed back so a
/// test can seed the SAME store the handlers read through.
fn new_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(engine.clone()),
    );
    (router, engine)
}

/// Send one request and return its status and parsed body (`Value::Null` for an empty
/// body).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` of an error response.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// Create an agent space and return its minted id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(status, 201, "case {name:?}: expected 201, got {status}");
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

/// The ARN a goal of `agent_space_id` reports its agent space by: the resource type
/// the model's `AgentSpaceArn` states (its pattern ends `:agentspace/[a-z0-9-]+$`,
/// from `smithy_query(query="shape", shape="AgentSpaceArn")`).
fn agent_space_arn(agent_space_id: &str) -> String {
    format!(
        "arn:aws:aidevops:{REGION}:{}:agentspace/{agent_space_id}",
        engine::emulator_account_id()
    )
}

/// `POST .../goals/list` in `space`, with `request` as the body.
async fn list_goals(router: &MultiServiceRouter, space: &str, request: Value) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/backlog/agent-space/{space}/goals/list"),
        Some(request),
    )
    .await
}

/// The `goals` of a successful listing.
fn goals(case: &str, body: &Value) -> Vec<Value> {
    body["goals"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: goals must be a list, got {body}"))
        .clone()
}

/// The `goalId`s of a listing's goals, in the order they were reported.
fn listed_ids(case: &str, body: &Value) -> Vec<String> {
    goals(case, body)
        .iter()
        .map(|goal| {
            goal["goalId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no goalId in {goal}"))
                .to_string()
        })
        .collect()
}

/// A fixed instant, so a seeded record carries no value that varies between runs.
fn instant(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// One seeded goal: the members a listing selects on, and the optional members it
/// does or does not carry.
struct Seed {
    case: &'static str,
    goal_id: &'static str,
    status: &'static str,
    goal_type: &'static str,
    version: i32,
    /// Whether this goal has been evaluated, which is what makes it carry
    /// `lastEvaluatedAt` and the task identifiers beside it.
    evaluated: bool,
    /// The state of the schedule this goal is evaluated on, and the expression it
    /// runs on; `None` for a goal that is not evaluated on a schedule at all.
    schedule_state: Option<&'static str>,
    schedule_expression: Option<&'static str>,
}

impl Seed {
    /// The record this seed persists.
    fn record(&self) -> GoalRecord {
        GoalRecord {
            goal_id: self.goal_id.to_string(),
            title: format!("{} title", self.case),
            description: format!("{} description", self.case),
            objectives: format!("{} objectives", self.case),
            status: self.status.to_string(),
            goal_type: self.goal_type.to_string(),
            created_at: instant(1_000),
            updated_at: instant(2_000),
            last_evaluated_at: self.evaluated.then(|| instant(3_000)),
            last_task_id: self.evaluated.then(|| format!("task-{}", self.version)),
            last_successful_task_id: self.evaluated.then(|| "task-1".to_string()),
            version: self.version,
            evaluation_schedule: self.schedule_state.map(|state| GoalSchedule {
                state: state.to_string(),
                expression: self.schedule_expression.map(str::to_string),
            }),
        }
    }

    /// The goal document a listing must report for this seed, in `space`.
    fn expected(&self, space: &str) -> Value {
        let record = self.record();
        let mut expected = json!({
            "agentSpaceArn": agent_space_arn(space),
            "goalId": self.goal_id,
            "title": record.title,
            "content": {
                "description": record.description,
                "objectives": record.objectives,
            },
            "status": self.status,
            "goalType": self.goal_type,
            "version": self.version,
        });
        if let Some(state) = self.schedule_state {
            let mut schedule = json!({"state": state});
            if let Some(expression) = self.schedule_expression {
                schedule["expression"] = json!(expression);
            }
            expected["evaluationSchedule"] = schedule;
        }
        if self.evaluated {
            expected["lastTaskId"] = json!(record.last_task_id);
            expected["lastSuccessfulTaskId"] = json!(record.last_successful_task_id);
        }
        expected
    }
}

/// The seeded goals: rows differing in status (every declared value), in goal type
/// (both declared values), in which optional members they carry, in whether they are
/// evaluated on a schedule at all, and in the revision they are at.
fn seeds() -> Vec<Seed> {
    vec![
        Seed {
            case: "customer goal, active, cron schedule, evaluated",
            goal_id: "goal-00000000-0000-0000-0000-00000000000a",
            status: "ACTIVE",
            goal_type: "CUSTOMER_DEFINED",
            version: 4,
            evaluated: true,
            schedule_state: Some("ENABLED"),
            schedule_expression: Some("cron(0 9 * * ? *)"),
        },
        Seed {
            case: "customer goal paused with a disabled schedule",
            goal_id: "goal-0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
            status: "PAUSED",
            goal_type: "CUSTOMER_DEFINED",
            version: 2,
            evaluated: true,
            schedule_state: Some("DISABLED"),
            schedule_expression: Some("rate(1 day)"),
        },
        Seed {
            case: "oncall goal paused, schedule carrying no expression",
            goal_id: "goal-abcdef01-2345-6789-abcd-ef0123456789",
            status: "PAUSED",
            goal_type: "ONCALL_REPORT",
            version: 7,
            evaluated: false,
            schedule_state: Some("DISABLED"),
            schedule_expression: None,
        },
        Seed {
            case: "completed customer goal with no schedule at all",
            goal_id: "goal-ffffffff-ffff-ffff-ffff-ffffffffffff",
            status: "COMPLETE",
            goal_type: "CUSTOMER_DEFINED",
            version: 12,
            evaluated: true,
            schedule_state: None,
            schedule_expression: None,
        },
        Seed {
            case: "completed oncall goal, identifier in upper-case hexadecimal",
            goal_id: "goal-ABCDEF01-2345-6789-ABCD-EF0123456789",
            status: "COMPLETE",
            goal_type: "ONCALL_REPORT",
            version: 1,
            evaluated: false,
            schedule_state: Some("ENABLED"),
            schedule_expression: Some("rate(30 minutes)"),
        },
    ]
}

/// Persist `seed` in `agent_space_id`, through the same store the handlers read.
fn seed_into(engine: &Arc<engine::InMemoryEngine>, agent_space_id: &str, seed: &Seed) {
    let state = service_state(&**engine).expect("the service store is reachable");
    let mut store = state.lock();
    let space = store
        .agent_spaces
        .get_mut(agent_space_id)
        .unwrap_or_else(|| panic!("agent space {agent_space_id} was created"));
    space.goals.insert(seed.goal_id.to_string(), seed.record());
}

/// The fixture every listing case shares: one agent space holding the goal its create
/// put there plus every seeded row, beside a second space whose own goal must never be
/// listed with them.
///
/// Returns the two space ids and the identifier of the goal the first space's create
/// made, which is the one goal in it nothing seeded.
async fn fixture(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
) -> (String, String, String) {
    let space = create_space(router, name).await;
    let other = create_space(router, &format!("{name}-other")).await;

    let (status, body) = list_goals(router, &space, json!({})).await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected 200 from the first listing, got {status} with {body}"
    );
    let created = listed_ids(name, &body);
    assert_eq!(
        created.len(),
        1,
        "case {name:?}: a created space holds exactly the goal the service put there, got {body}"
    );

    for seed in seeds() {
        seed_into(engine, &space, &seed);
    }
    (space, other, created[0].clone())
}

/// Every goal of the fixture space, in the order the listing reports them: by
/// identifier.
fn expected_order(created_goal: &str) -> Vec<String> {
    let mut ids: Vec<String> = seeds()
        .iter()
        .map(|seed| seed.goal_id.to_string())
        .collect();
    ids.push(created_goal.to_string());
    ids.sort();
    ids
}

/// An agent space is created holding the service's own on-call report goal, and a
/// listing reports it out of the store.
#[tokio::test]
async fn a_created_agent_space_holds_the_services_oncall_report_goal() {
    let (router, _engine) = new_router();
    let space = create_space(&router, "goal-listing-seeded").await;
    let other = create_space(&router, "goal-listing-seeded-other").await;

    let (status, body) = list_goals(&router, &space, json!({})).await;
    assert_eq!(
        status, 200,
        "case created space: expected 200, got {status} with {body}"
    );
    let listed = goals("created space", &body);
    assert_eq!(
        listed.len(),
        1,
        "case created space: expected exactly the goal the create made, got {body}"
    );
    let goal = &listed[0];
    assert!(
        body.get("nextToken").is_none(),
        "case created space: a listing that fits one page carries no token, got {body}"
    );
    assert_eq!(
        goal["agentSpaceArn"].as_str(),
        Some(agent_space_arn(&space).as_str()),
        "case created space: expected the space's ARN, got {goal}"
    );
    assert_eq!(
        goal["goalType"].as_str(),
        Some("ONCALL_REPORT"),
        "case created space: the goal a space is created with is the on-call report goal, got {goal}"
    );
    assert_eq!(
        goal["status"].as_str(),
        Some("ACTIVE"),
        "case created space: expected an active goal, got {goal}"
    );
    assert_eq!(
        goal["version"].as_i64(),
        Some(1),
        "case created space: expected the first revision, got {goal}"
    );
    assert_eq!(
        goal["evaluationSchedule"]["state"].as_str(),
        Some("ENABLED"),
        "case created space: expected an enabled schedule, got {goal}"
    );
    assert_eq!(
        goal["evaluationSchedule"]["expression"].as_str(),
        Some("rate(7 days)"),
        "case created space: expected the weekly schedule expression, got {goal}"
    );
    for member in ["title", "goalId"] {
        assert!(
            goal[member].as_str().is_some_and(|text| !text.is_empty()),
            "case created space: expected a {member}, got {goal}"
        );
    }
    for member in ["description", "objectives"] {
        assert!(
            goal["content"][member]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "case created space: expected content.{member}, got {goal}"
        );
    }
    for member in ["createdAt", "updatedAt"] {
        assert!(
            goal[member].is_string() || goal[member].is_number(),
            "case created space: expected a {member} timestamp, got {goal}"
        );
    }
    // The goal has never been evaluated, so it names neither an evaluation instant
    // nor a task.
    for member in ["lastEvaluatedAt", "lastTaskId", "lastSuccessfulTaskId"] {
        assert!(
            goal[member].is_null(),
            "case created space: an unevaluated goal reports no {member}, got {goal}"
        );
    }

    // Reporting a goal changes nothing a later caller sees.
    let (_, again) = list_goals(&router, &space, json!({})).await;
    assert_eq!(
        again, body,
        "case repeated listing: two listings of one space must agree"
    );

    // Each space holds its own goal, and only that one.
    let (status, listed_other) = list_goals(&router, &other, json!({})).await;
    assert_eq!(
        status, 200,
        "case other space: expected 200, got {status} with {listed_other}"
    );
    let other_ids = listed_ids("other space", &listed_other);
    assert_eq!(
        other_ids.len(),
        1,
        "case other space: expected only its own goal, got {listed_other}"
    );
    assert_ne!(
        other_ids, listed_ids("created space", &body),
        "case other space: the goal of one space is never the goal of another"
    );
    assert_eq!(
        listed_other["goals"][0]["agentSpaceArn"].as_str(),
        Some(agent_space_arn(&other).as_str()),
        "case other space: expected its own ARN, got {listed_other}"
    );
}

/// A listing reports exactly the goals stored in the named space, each rendered from
/// the stored record.
#[tokio::test]
async fn list_goals_reports_the_stored_goals_of_one_space() {
    let (router, engine) = new_router();
    let (space, other, created_goal) = fixture(&router, &engine, "goal-listing").await;
    let expected = expected_order(&created_goal);

    let (status, body) = list_goals(&router, &space, json!({})).await;
    assert_eq!(
        status, 200,
        "case whole listing: expected 200, got {status} with {body}"
    );
    assert_eq!(
        listed_ids("whole listing", &body),
        expected,
        "case whole listing: expected every stored goal in order, got {body}"
    );
    assert!(
        body.get("nextToken").is_none(),
        "case whole listing: a listing that fits one page carries no token, got {body}"
    );

    // Each seeded row is reported exactly as it was stored.
    for seed in seeds() {
        let case = seed.case;
        let listed = goals(case, &body)
            .into_iter()
            .find(|goal| goal["goalId"].as_str() == Some(seed.goal_id))
            .unwrap_or_else(|| panic!("case {case:?}: the listing must report this goal"));
        let expected = seed.expected(&space);
        for (member, value) in expected.as_object().expect("an object of members") {
            assert_eq!(
                &listed[member], value,
                "case {case:?}: expected {member} {value}, got {listed}"
            );
        }
        assert_eq!(
            listed["lastEvaluatedAt"].is_null(),
            !seed.evaluated,
            "case {case:?}: lastEvaluatedAt is reported exactly for an evaluated goal, got {listed}"
        );
        assert_eq!(
            listed["evaluationSchedule"].is_null(),
            seed.schedule_state.is_none(),
            "case {case:?}: evaluationSchedule is reported exactly for a scheduled goal, got {listed}"
        );
        assert_eq!(
            listed["evaluationSchedule"]["expression"].as_str(),
            seed.schedule_expression,
            "case {case:?}: unexpected schedule expression, got {listed}"
        );
    }

    // A goal of another space is never listed with this one's.
    let (status, listed_other) = list_goals(&router, &other, json!({})).await;
    assert_eq!(
        status, 200,
        "case other space: expected 200, got {status} with {listed_other}"
    );
    for id in listed_ids("other space", &listed_other) {
        assert!(
            !expected.contains(&id),
            "case other space: {id:?} belongs to the first space"
        );
    }
}

/// `status` and `goalType` each narrow the listing to the goals whose stored value is
/// the one named, and narrow it together when both are named.
#[tokio::test]
async fn list_goals_filters_by_status_and_goal_type() {
    let (router, engine) = new_router();
    let (space, _, created_goal) = fixture(&router, &engine, "goal-listing-filters").await;

    // What the fixture stores, as (goalId, status, goalType): the seeded rows plus the
    // goal the create made, which is the active on-call report goal.
    let mut stored: Vec<(String, String, String)> = seeds()
        .iter()
        .map(|seed| {
            (
                seed.goal_id.to_string(),
                seed.status.to_string(),
                seed.goal_type.to_string(),
            )
        })
        .collect();
    stored.push((
        created_goal.clone(),
        "ACTIVE".to_string(),
        "ONCALL_REPORT".to_string(),
    ));
    stored.sort();

    // Every value of each enum on its own, and every pairing of the two — including
    // pairings no stored goal satisfies, which select none rather than failing.
    let mut filters: Vec<(Option<&str>, Option<&str>)> = vec![(None, None)];
    for status in STATUS_VALUES {
        filters.push((Some(status), None));
    }
    for goal_type in TYPE_VALUES {
        filters.push((None, Some(goal_type)));
    }
    for status in STATUS_VALUES {
        for goal_type in TYPE_VALUES {
            filters.push((Some(status), Some(goal_type)));
        }
    }

    for (status, goal_type) in filters {
        let case = format!("status={status:?} goalType={goal_type:?}");
        let want: Vec<String> = stored
            .iter()
            .filter(|(_, stored_status, stored_type)| {
                status.is_none_or(|status| stored_status == status)
                    && goal_type.is_none_or(|goal_type| stored_type == goal_type)
            })
            .map(|(id, _, _)| id.clone())
            .collect();

        let mut request = json!({});
        if let Some(status) = status {
            request["status"] = json!(status);
        }
        if let Some(goal_type) = goal_type {
            request["goalType"] = json!(goal_type);
        }
        let (code, body) = list_goals(&router, &space, request.clone()).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected 200, got {code} with {body}"
        );
        assert_eq!(
            listed_ids(&case, &body),
            want,
            "case {case:?}: expected exactly the goals the filter names, got {body}"
        );

        // The filter holds across pages too: one goal at a time still yields exactly
        // the goals the filter names.
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        for page in 0..=stored.len() {
            let mut paged = request.clone();
            paged["limit"] = json!(LIMIT_MIN);
            if let Some(token) = token.as_deref() {
                paged["nextToken"] = json!(token);
            }
            let (code, body) = list_goals(&router, &space, paged).await;
            assert_eq!(
                code, 200,
                "case {case:?} page {page}: expected 200, got {code} with {body}"
            );
            walked.extend(listed_ids(&case, &body));
            match body.get("nextToken").and_then(Value::as_str) {
                None => {
                    token = None;
                    break;
                }
                Some(next) => token = Some(next.to_string()),
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the filtered walk must reach a page carrying no token"
        );
        assert_eq!(
            walked, want,
            "case {case:?}: the filtered pages must yield exactly the goals the filter names"
        );
    }

    // A value outside either enum is not a goal status or type this service stores, so
    // it is refused rather than served an empty listing.
    for (member, value) in [("status", "RETIRED"), ("goalType", "active"), ("status", "active")] {
        let case = format!("{member}={value}");
        let (code, body) = list_goals(&router, &space, json!({member: value})).await;
        assert_eq!(
            code, 400,
            "case {case:?}: expected 400, got {code} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
    }
}

/// `limit` bounds a page, the token resumes exclusively after it, and walking the
/// pages yields the whole listing once.
#[tokio::test]
async fn list_goals_pages_the_listing_by_limit() {
    let (router, engine) = new_router();
    let (space, _, created_goal) = fixture(&router, &engine, "goal-listing-pages").await;
    let expected = expected_order(&created_goal);

    // The rows differ along the page size: the published minimum, sizes that divide
    // the listing and sizes that do not, exactly the stored count, one more than it,
    // and the published maximum.
    for page_size in [
        LIMIT_MIN,
        2,
        4,
        expected.len() as i64,
        expected.len() as i64 + 1,
        LIMIT_MAX,
    ] {
        let case = format!("limit={page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // Every page serves at least one goal, so the walk cannot run longer than the
        // listing itself; a page past that is the bug this bound catches.
        for page in 0..=expected.len() {
            let mut request = json!({"limit": page_size});
            if let Some(token) = token.as_deref() {
                request["nextToken"] = json!(token);
            }
            let (status, body) = list_goals(&router, &space, request).await;
            assert_eq!(
                status, 200,
                "case {case:?} page {page}: expected 200, got {status} with {body}"
            );
            let ids = listed_ids(&case, &body);
            assert!(
                ids.len() <= page_size as usize,
                "case {case:?} page {page}: expected at most {page_size} goals, got {}",
                ids.len()
            );
            walked.extend(ids.iter().cloned());
            match body.get("nextToken").and_then(Value::as_str) {
                None => {
                    token = None;
                    break;
                }
                Some(next) => {
                    let last = ids.last().unwrap_or_else(|| {
                        panic!("case {case:?} page {page}: a token with no goal")
                    });
                    assert_ne!(
                        next,
                        last.as_str(),
                        "case {case:?} page {page}: the token must be opaque, not the identifier it stopped after"
                    );
                    token = Some(next.to_string());
                }
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the walk must reach a page carrying no token, got {token:?}"
        );
        assert_eq!(
            walked, expected,
            "case {case:?}: the pages must yield the whole listing once, in order"
        );
        assert_eq!(
            walked.iter().collect::<BTreeSet<_>>().len(),
            walked.len(),
            "case {case:?}: no goal may be served twice"
        );
    }

    // A request naming no page size is served the default page, which is larger than
    // this listing — so it carries the whole of it and no token.
    let (status, body) = list_goals(&router, &space, json!({})).await;
    assert_eq!(
        status, 200,
        "case no limit: expected 200, got {status} with {body}"
    );
    assert_eq!(
        listed_ids("no limit", &body),
        expected,
        "case no limit: expected the whole listing, got {body}"
    );

    // One past either published bound of `limit` is outside the modelled range, so the
    // request is refused instead of served.
    for out_of_range in [LIMIT_MIN - 1, LIMIT_MAX + 1] {
        let case = format!("limit={out_of_range}");
        let (status, body) = list_goals(&router, &space, json!({"limit": out_of_range})).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
    }
}

/// A `nextToken` this service did not issue names no position in the listing, and a
/// listing addressed to an agent space the caller cannot reach fails closed.
#[tokio::test]
async fn list_goals_refuses_a_token_it_did_not_issue() {
    let (router, engine) = new_router();
    let (space, _, created_goal) = fixture(&router, &engine, "goal-listing-refusals").await;
    let expected = expected_order(&created_goal);
    let stored_id = expected
        .first()
        .cloned()
        .expect("the fixture stores at least one goal");

    // A token this service DID issue over this listing resumes it, which is what the
    // malformed rows below are measured against.
    let (status, page) = list_goals(&router, &space, json!({"limit": LIMIT_MIN})).await;
    assert_eq!(
        status, 200,
        "case issued token: expected 200, got {status} with {page}"
    );
    let issued = page["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case issued token: expected a token, got {page}"))
        .to_string();
    let (status, resumed) = list_goals(&router, &space, json!({"nextToken": issued})).await;
    assert_eq!(
        status, 200,
        "case issued token: expected 200, got {status} with {resumed}"
    );
    assert!(
        listed_ids("issued token", &resumed)
            .iter()
            .all(|id| expected.contains(id)),
        "case issued token: the resumed page must hold goals of this space"
    );
    assert!(
        !listed_ids("issued token", &resumed).contains(&stored_id),
        "case issued token: the cursor is exclusive, so the goal it names is not served again"
    );

    // Each row satisfies the modelled length of `nextToken`, so the boundary validator
    // passes it and the handler is what refuses it: a bare word, the cursor with no
    // version marker, the cursor hex-encoded without one, the marker with nothing
    // after it, a marker followed by non-hexadecimal text, an unknown marker, a cursor
    // that is not a goal identifier, a cursor that is no identifier at all, and a
    // token sitting exactly on the published length bound.
    let longest = format!("v1:{}", "a".repeat(NEXT_TOKEN_MAX_LEN - "v1:".len()));
    let malformed = [
        "not-a-token".to_string(),
        stored_id.clone(),
        hex::encode(stored_id.as_bytes()),
        "v1:".to_string(),
        "v1:zzzz".to_string(),
        format!("v2:{}", hex::encode(stored_id.as_bytes())),
        format!("v1:{}", hex::encode(b"goal-not-a-uuid")),
        format!("v1:{}", hex::encode(b"0")),
        longest,
    ];
    for case in malformed {
        let (status, body) = list_goals(&router, &space, json!({"nextToken": case})).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            INVALID_PAGINATION_TOKEN_MESSAGE,
            "case {case:?}: unexpected refusal message"
        );
        assert!(
            body.get("fieldList").is_none(),
            "case {case:?}: a token that violates no modelled constraint reports no fieldList, got {body}"
        );
    }

    // One character past the published length bound is outside the modelled
    // constraint, so the boundary validator refuses it before the handler sees it —
    // still a 400, by the modelled constraint rather than by the token's form.
    let too_long = "a".repeat(NEXT_TOKEN_MAX_LEN + 1);
    let (status, body) = list_goals(&router, &space, json!({"nextToken": too_long})).await;
    assert_eq!(
        status, 400,
        "case token past its length bound: expected 400, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case token past its length bound: expected ValidationException, got {body}"
    );

    // A goal lives inside the agent space that owns it, so a listing addressed to a
    // space the caller cannot reach fails closed and names no identifier at all.
    let (status, body) = list_goals(&router, "00000000-0000-0000-0000-000000000000", json!({})).await;
    assert_eq!(
        status, 403,
        "case absent space: expected 403, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "AccessDeniedException",
        "case absent space: expected AccessDeniedException, got {body}"
    );
    assert_eq!(
        error_message(&body),
        "Access denied",
        "case absent space: unexpected refusal message"
    );

    // Refusing a listing stores nothing: the space still holds exactly its goals.
    let (status, after) = list_goals(&router, &space, json!({})).await;
    assert_eq!(
        status, 200,
        "case after refusals: expected 200, got {status} with {after}"
    );
    assert_eq!(
        listed_ids("after refusals", &after),
        expected,
        "case after refusals: a refused listing must change nothing, got {after}"
    );
}
