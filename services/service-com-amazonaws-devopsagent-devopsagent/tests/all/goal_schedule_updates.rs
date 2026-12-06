// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `UpdateGoal`
//! (PATCH `/backlog/agent-space/{agentSpaceId}/goals/{goalId}`).
//!
//! Every case drives the service through the same router the emulator serves, so the
//! route, status code, protocol envelope and state are all exercised.
//!
//! The rules under test:
//!
//! * An update applies the schedule state its `evaluationSchedule` names to the goal
//!   the request addresses, mints that goal's next revision (`Goal$version`, the
//!   "version number for optimistic locking"), moves `updatedAt`, leaves every other
//!   member of the goal as it stood, and reports the record as it now stands — so
//!   `ListGoals` reads back exactly what the update applied.
//! * `GoalScheduleInput` carries the state and nothing else, so the expression the
//!   goal was evaluated on survives the update; a goal evaluated on no schedule at
//!   all comes to be evaluated on one in the named state, carrying no expression.
//! * A request naming no schedule changes nothing: no member moves and no revision is
//!   minted.
//! * A repeat under the `@idempotencyToken` a previous update of the same goal
//!   recorded applies nothing a second time; another token, the same token for
//!   another goal, and a token first presented on a request that applied nothing, are
//!   each a different request and apply.
//! * A `goalId` without the form of a goal identifier is refused as invalid (400
//!   `ValidationException`) before anything is looked up or written; a well-formed one
//!   that names no goal in the space is reported absent (404
//!   `ResourceNotFoundException`); and a space the caller cannot reach fails closed
//!   (403). None of the three writes anything.
//!
//! Each table spans its class rather than one row: the goals updated differ in the
//! state their schedule starts in, in whether they carry an expression, in whether
//! they are evaluated on a schedule at all, in status (every value the model
//! declares), in goal type (both values) and in the revision they are at; the target
//! state covers both values `SchedulerState` declares, so a row both flips and
//! re-writes each state.
//!
//! No operation of this service creates a goal, so the rows beyond the goal an
//! agent-space create mints are seeded into the same shared store the handler writes
//! through — which is what makes the 200 path a write to persisted state rather than
//! an echo of the request.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::ops::types::GoalSchedule;
use service_com_amazonaws_devopsagent_devopsagent::state::{
    goal_resource_not_found_message, pattern_constraint_message, pattern_validation_message,
    service_state, GoalRecord, ACCESS_DENIED_MESSAGE, GOAL_ID_PATH, GOAL_ID_PATTERN,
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

/// The values `SchedulerState` declares — `smithy_query(query="shape",
/// shape="SchedulerState")`.
const SCHEDULE_STATES: [&str; 2] = ["ENABLED", "DISABLED"];

/// The members of a reported goal that an update of its schedule never touches.
const UNTOUCHED_MEMBERS: [&str; 9] = [
    "agentSpaceArn",
    "goalId",
    "title",
    "content",
    "status",
    "goalType",
    "lastEvaluatedAt",
    "lastTaskId",
    "lastSuccessfulTaskId",
];

/// One emulator: a single shared engine behind the production router, handed back so a
/// test can seed the SAME store the handlers read and write through.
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

/// `PATCH .../goals/{goal_id}` in `space`, with `request` as the body.
async fn update_goal(
    router: &MultiServiceRouter,
    space: &str,
    goal_id: &str,
    request: Value,
) -> (u16, Value) {
    call(
        router,
        "PATCH",
        &format!("/backlog/agent-space/{space}/goals/{goal_id}"),
        Some(request),
    )
    .await
}

/// The goal `goal_id` as `ListGoals` reports it, which is the reader this update is
/// rounded back through.
async fn listed_goal(router: &MultiServiceRouter, space: &str, goal_id: &str) -> Value {
    let (status, body) = call(
        router,
        "POST",
        &format!("/backlog/agent-space/{space}/goals/list"),
        Some(json!({"limit": 100})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {goal_id:?}: expected the listing to answer 200, got {status}: {body}"
    );
    body["goals"]
        .as_array()
        .unwrap_or_else(|| panic!("case {goal_id:?}: goals must be a list, got {body}"))
        .iter()
        .find(|goal| goal["goalId"].as_str() == Some(goal_id))
        .cloned()
        .unwrap_or_else(|| panic!("case {goal_id:?}: the listing must report this goal: {body}"))
}

/// A fixed instant, so a seeded record carries no value that varies between runs.
fn instant(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// One seeded goal: the schedule it is evaluated on when the update arrives, and the
/// members the update must leave alone.
struct Seed {
    case: &'static str,
    goal_id: &'static str,
    status: &'static str,
    goal_type: &'static str,
    version: i32,
    /// Whether this goal has been evaluated, which is what makes it carry
    /// `lastEvaluatedAt` and the task identifiers beside it.
    evaluated: bool,
    /// The state of the schedule this goal is evaluated on, and the expression it runs
    /// on; `None` for a goal that is not evaluated on a schedule at all.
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
}

/// The seeded goals: rows differing in the state their schedule starts in, in whether
/// that schedule carries an expression, in whether the goal is evaluated on one at
/// all, in status (every declared value), in goal type (both declared values) and in
/// the revision they are at.
fn seeds() -> Vec<Seed> {
    vec![
        Seed {
            case: "active customer goal on an enabled cron schedule",
            goal_id: "goal-00000000-0000-0000-0000-00000000000a",
            status: "ACTIVE",
            goal_type: "CUSTOMER_DEFINED",
            version: 4,
            evaluated: true,
            schedule_state: Some("ENABLED"),
            schedule_expression: Some("cron(0 9 * * ? *)"),
        },
        Seed {
            case: "paused customer goal on a disabled rate schedule",
            goal_id: "goal-0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
            status: "PAUSED",
            goal_type: "CUSTOMER_DEFINED",
            version: 2,
            evaluated: true,
            schedule_state: Some("DISABLED"),
            schedule_expression: Some("rate(1 day)"),
        },
        Seed {
            case: "paused oncall goal whose schedule carries no expression",
            goal_id: "goal-abcdef01-2345-6789-abcd-ef0123456789",
            status: "PAUSED",
            goal_type: "ONCALL_REPORT",
            version: 7,
            evaluated: false,
            schedule_state: Some("DISABLED"),
            schedule_expression: None,
        },
        Seed {
            case: "completed customer goal evaluated on no schedule at all",
            goal_id: "goal-ffffffff-ffff-ffff-ffff-ffffffffffff",
            status: "COMPLETE",
            goal_type: "CUSTOMER_DEFINED",
            version: 12,
            evaluated: true,
            schedule_state: None,
            schedule_expression: None,
        },
        Seed {
            case: "completed oncall goal identified in upper-case hexadecimal",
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

/// Persist `seed` in `agent_space_id`, through the same store the handlers reach.
fn seed_into(engine: &Arc<engine::InMemoryEngine>, agent_space_id: &str, seed: &Seed) {
    let state = service_state(&**engine).expect("the service store is reachable");
    let mut store = state.lock();
    let space = store
        .agent_spaces
        .get_mut(agent_space_id)
        .unwrap_or_else(|| panic!("agent space {agent_space_id} was created"));
    space.goals.insert(seed.goal_id.to_string(), seed.record());
}

/// The identifier of the goal an agent-space create minted, which is the one goal a
/// fresh space holds.
async fn created_goal_id(router: &MultiServiceRouter, space: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        &format!("/backlog/agent-space/{space}/goals/list"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {space:?}: expected the listing to answer 200, got {status}: {body}"
    );
    body["goals"][0]["goalId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {space:?}: a created space holds a goal, got {body}"))
        .to_string()
}

/// An update applies the state it names to the goal it addresses, mints the next
/// revision, leaves every other member alone, and is read back by `ListGoals`.
#[tokio::test]
async fn an_update_applies_the_named_schedule_state_and_mints_the_next_revision() {
    for seed in seeds() {
        for target in SCHEDULE_STATES {
            let case = format!("{} -> {target}", seed.case);
            let (router, engine) = new_router();
            let space = create_space(&router, "goal-schedule-updates").await;
            seed_into(&engine, &space, &seed);

            let before = listed_goal(&router, &space, seed.goal_id).await;
            let (status, body) = update_goal(
                &router,
                &space,
                seed.goal_id,
                json!({"evaluationSchedule": {"state": target}}),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {body}"
            );
            let updated = body["goal"].clone();

            assert_eq!(
                updated["evaluationSchedule"]["state"].as_str(),
                Some(target),
                "case {case:?}: expected the schedule state the request named, got {updated}"
            );
            // The input carries the state and nothing else, so the expression the goal
            // was evaluated on is the one it keeps — and a goal that was evaluated on
            // no schedule comes to carry one with no expression of its own.
            assert_eq!(
                updated["evaluationSchedule"]["expression"],
                json!(seed.schedule_expression),
                "case {case:?}: expected the stored schedule expression, got {updated}"
            );
            assert_eq!(
                updated["version"].as_i64(),
                Some(i64::from(seed.version) + 1),
                "case {case:?}: expected the goal's next revision, got {updated}"
            );
            assert_eq!(
                updated["createdAt"], before["createdAt"],
                "case {case:?}: createdAt must not move, got {updated}"
            );
            assert_ne!(
                updated["updatedAt"], before["updatedAt"],
                "case {case:?}: updatedAt must move with the write, got {updated}"
            );
            for member in UNTOUCHED_MEMBERS {
                assert_eq!(
                    updated[member], before[member],
                    "case {case:?}: {member} must be left as it stood, got {updated}"
                );
            }
            assert_eq!(
                updated["agentSpaceArn"].as_str(),
                Some(agent_space_arn(&space).as_str()),
                "case {case:?}: expected the agent space's own ARN, got {updated}"
            );

            // Round trip: the reader reports exactly the record the update wrote.
            let read_back = listed_goal(&router, &space, seed.goal_id).await;
            assert_eq!(
                read_back, updated,
                "case {case:?}: the listing must report what the update persisted"
            );
        }
    }
}

/// Two updates of one goal each mint a revision, and the second state is the one that
/// stands: the write is applied to stored state rather than to the request.
#[tokio::test]
async fn successive_updates_each_mint_a_revision_and_the_last_state_stands() {
    let (router, engine) = new_router();
    let space = create_space(&router, "goal-schedule-updates-successive").await;
    let seed = &seeds()[0];
    seed_into(&engine, &space, seed);

    let mut expected_version = i64::from(seed.version);
    // ENABLED -> DISABLED -> ENABLED -> ENABLED: a flip, a flip back, and a re-write
    // of the state the goal already carries.
    for (step, target) in ["DISABLED", "ENABLED", "ENABLED"].into_iter().enumerate() {
        let case = format!("step {step} -> {target}");
        let (status, body) = update_goal(
            &router,
            &space,
            seed.goal_id,
            json!({"evaluationSchedule": {"state": target}}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {body}"
        );
        expected_version += 1;
        assert_eq!(
            body["goal"]["version"].as_i64(),
            Some(expected_version),
            "case {case:?}: expected revision {expected_version}, got {}",
            body["goal"]
        );
        let read_back = listed_goal(&router, &space, seed.goal_id).await;
        assert_eq!(
            read_back["evaluationSchedule"]["state"].as_str(),
            Some(target),
            "case {case:?}: the stored state must be the one last written, got {read_back}"
        );
    }
}

/// An update naming no schedule changes nothing at all.
#[tokio::test]
async fn an_update_naming_no_schedule_changes_nothing() {
    for seed in seeds() {
        let case = seed.case;
        let (router, engine) = new_router();
        let space = create_space(&router, "goal-schedule-updates-empty").await;
        seed_into(&engine, &space, &seed);

        let before = listed_goal(&router, &space, seed.goal_id).await;
        let (status, body) = update_goal(&router, &space, seed.goal_id, json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {body}"
        );
        assert_eq!(
            body["goal"], before,
            "case {case:?}: a request naming no schedule reports the goal as it stood"
        );
        let read_back = listed_goal(&router, &space, seed.goal_id).await;
        assert_eq!(
            read_back, before,
            "case {case:?}: a request naming no schedule persists no change"
        );
    }
}

/// A repeat under the token a previous update of the same goal recorded applies
/// nothing a second time; another token, and the same token for another goal, apply.
#[tokio::test]
async fn an_idempotency_token_applies_one_update_once() {
    let (router, engine) = new_router();
    let space = create_space(&router, "goal-schedule-updates-token").await;
    let seed = &seeds()[0];
    seed_into(&engine, &space, seed);
    let other_goal = created_goal_id(&router, &space).await;
    let token = "goal-schedule-update-token";

    let (status, body) = update_goal(
        &router,
        &space,
        seed.goal_id,
        json!({"evaluationSchedule": {"state": "DISABLED"}, "clientToken": token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case first update: expected 200, got {status}: {body}"
    );
    let first = body["goal"].clone();
    assert_eq!(
        first["version"].as_i64(),
        Some(i64::from(seed.version) + 1),
        "case first update: expected the goal's next revision, got {first}"
    );

    // The same token for the same goal: the request already applied, so nothing is
    // applied again and no further revision is minted.
    let (status, body) = update_goal(
        &router,
        &space,
        seed.goal_id,
        json!({"evaluationSchedule": {"state": "ENABLED"}, "clientToken": token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case repeated token: expected 200, got {status}: {body}"
    );
    assert_eq!(
        body["goal"], first,
        "case repeated token: a repeat reports the goal as the first update left it"
    );

    // The same token for ANOTHER goal is a different request, so it applies.
    let (status, body) = update_goal(
        &router,
        &space,
        &other_goal,
        json!({"evaluationSchedule": {"state": "DISABLED"}, "clientToken": token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case token for another goal: expected 200, got {status}: {body}"
    );
    assert_eq!(
        body["goal"]["evaluationSchedule"]["state"].as_str(),
        Some("DISABLED"),
        "case token for another goal: the update applies, got {}",
        body["goal"]
    );

    // A token this goal has not seen is a different request, so it applies too.
    let (status, body) = update_goal(
        &router,
        &space,
        seed.goal_id,
        json!({"evaluationSchedule": {"state": "ENABLED"}, "clientToken": "a-second-token"}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case another token: expected 200, got {status}: {body}"
    );
    assert_eq!(
        body["goal"]["version"].as_i64(),
        Some(i64::from(seed.version) + 2),
        "case another token: expected the next revision, got {}",
        body["goal"]
    );
    assert_eq!(
        body["goal"]["evaluationSchedule"]["state"].as_str(),
        Some("ENABLED"),
        "case another token: expected the state this request named, got {}",
        body["goal"]
    );

    // A token presented on a request that applied nothing names no request for a
    // repeat to replay, so a later request carrying it is a request of its own.
    let idle_token = "a-third-token";
    let (status, body) = update_goal(
        &router,
        &space,
        seed.goal_id,
        json!({"clientToken": idle_token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case token on a request naming no schedule: expected 200, got {status}: {body}"
    );
    let (status, body) = update_goal(
        &router,
        &space,
        seed.goal_id,
        json!({"evaluationSchedule": {"state": "DISABLED"}, "clientToken": idle_token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case token first presented with no schedule: expected 200, got {status}: {body}"
    );
    assert_eq!(
        body["goal"]["evaluationSchedule"]["state"].as_str(),
        Some("DISABLED"),
        "case token first presented with no schedule: the update applies, got {}",
        body["goal"]
    );
    assert_eq!(
        body["goal"]["version"].as_i64(),
        Some(i64::from(seed.version) + 3),
        "case token first presented with no schedule: expected the next revision, got {}",
        body["goal"]
    );
}

/// A `goalId` without the form of a goal identifier is refused as invalid, and nothing
/// is written.
#[tokio::test]
async fn a_malformed_goal_id_is_refused_as_invalid() {
    // Rows spanning the ways an identifier can miss the form: no prefix, a body that
    // is not a UUID, a group of the wrong length, a non-hexadecimal digit, the dashes
    // dropped, and trailing text past the UUID.
    const MALFORMED: [&str; 7] = [
        "abcdef01-2345-6789-abcd-ef0123456789",
        "goal-not-a-uuid",
        "goal-abcdef01-2345-6789-abcd-ef012345678",
        "goal-abcdef01-2345-6789-abcd-ef01234567890",
        "goal-abcdefgh-2345-6789-abcd-ef0123456789",
        "goal-abcdef0123456789abcdef0123456789",
        "goal-abcdef01-2345-6789-abcd-ef0123456789-extra",
    ];

    let (router, engine) = new_router();
    let space = create_space(&router, "goal-schedule-updates-malformed").await;
    let seed = &seeds()[0];
    seed_into(&engine, &space, seed);
    let before = listed_goal(&router, &space, seed.goal_id).await;

    for case in MALFORMED {
        let (status, body) = update_goal(
            &router,
            &space,
            case,
            json!({"evaluationSchedule": {"state": "DISABLED"}}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            pattern_validation_message(GOAL_ID_PATH, GOAL_ID_PATTERN),
            "case {case:?}: unexpected refusal message, got {body}"
        );
        assert_eq!(
            body["fieldList"],
            json!([{
                "path": GOAL_ID_PATH,
                "message": pattern_constraint_message(GOAL_ID_PATTERN),
            }]),
            "case {case:?}: expected the field the refusal validated, got {body}"
        );
        assert_eq!(
            listed_goal(&router, &space, seed.goal_id).await,
            before,
            "case {case:?}: a refused request must persist nothing"
        );
    }
}

/// A well-formed `goalId` naming no goal in the space is reported absent, and nothing
/// is written.
#[tokio::test]
async fn an_unknown_goal_id_is_reported_absent() {
    // Rows that are each a goal identifier no goal in the space carries: the lowest
    // and highest UUID, one in upper case, and one that names a goal of ANOTHER space.
    const UNKNOWN: [&str; 3] = [
        "goal-00000000-0000-0000-0000-000000000000",
        "goal-ffffffff-ffff-ffff-ffff-fffffffffffe",
        "goal-FEDCBA98-7654-3210-FEDC-BA9876543210",
    ];

    let (router, engine) = new_router();
    let space = create_space(&router, "goal-schedule-updates-unknown").await;
    let other_space = create_space(&router, "goal-schedule-updates-unknown-other").await;
    let seed = &seeds()[0];
    seed_into(&engine, &space, seed);
    let before = listed_goal(&router, &space, seed.goal_id).await;

    let mut cases: Vec<String> = UNKNOWN.iter().map(|id| id.to_string()).collect();
    cases.push(created_goal_id(&router, &other_space).await);

    for case in cases {
        let (status, body) = update_goal(
            &router,
            &space,
            &case,
            json!({"evaluationSchedule": {"state": "DISABLED"}}),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected 404, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            goal_resource_not_found_message(&case),
            "case {case:?}: unexpected refusal message, got {body}"
        );
        assert_eq!(
            listed_goal(&router, &space, seed.goal_id).await,
            before,
            "case {case:?}: a refused request must leave the space's goals unchanged"
        );
    }
}

/// An update addressed to an agent space the caller cannot reach fails closed, naming
/// no goal and no space.
#[tokio::test]
async fn an_update_in_an_unreachable_agent_space_fails_closed() {
    // Rows spanning what an unreachable space can be named by: a well-formed id no
    // space carries, and a space id of another form entirely.
    const UNREACHABLE: [&str; 2] = ["as-0123456789abcdef", "no-such-agent-space"];

    let (router, engine) = new_router();
    let space = create_space(&router, "goal-schedule-updates-unreachable").await;
    let seed = &seeds()[0];
    seed_into(&engine, &space, seed);
    let before = listed_goal(&router, &space, seed.goal_id).await;

    for case in UNREACHABLE {
        let (status, body) = update_goal(
            &router,
            case,
            seed.goal_id,
            json!({"evaluationSchedule": {"state": "DISABLED"}}),
        )
        .await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected 403, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "AccessDeniedException",
            "case {case:?}: expected AccessDeniedException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            ACCESS_DENIED_MESSAGE,
            "case {case:?}: unexpected refusal message, got {body}"
        );
        assert_eq!(
            listed_goal(&router, &space, seed.goal_id).await,
            before,
            "case {case:?}: a refused request must persist nothing"
        );
    }
}
