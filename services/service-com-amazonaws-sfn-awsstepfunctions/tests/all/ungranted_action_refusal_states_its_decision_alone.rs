// SPDX-License-Identifier: CC0-1.0

//! Where an `AccessDeniedException` of this service ENDS when the documents in force on the
//! caller say NOTHING about the action it asked for.
//!
//! The rule under test: a call this service refuses because no readable identity-based
//! document states an `Allow` SPELLING the action asked for is answered HTTP 400
//! `AccessDeniedException` whose message is IAM's one sentence — the principal that signed,
//! the action, the resource the request addressed and the clause saying that no
//! identity-based policy allows that action — and ENDS there: there is no statement about
//! that action for a record of the decision to be read about, so no console address and no
//! authorization id are handed to the caller. That holds for EVERY action of this service and
//! for every kind of ARN a decision of it is taken on, so a caller whose one document is
//! written about another service's actions reads the same one-sentence refusal whichever
//! operation it called.
//!
//! The counterpart is asserted beside it, so the line has a side it falls on: the identical
//! call, refused under a document that SPELLS the action and names another resource of this
//! service, closes that same sentence with the pointer at the decision's authorization detail.
//! Which refusals do that is one rule, and its one reader in this crate is
//! `refusal_points_at_its_authorization_detail.rs`; the table of document SHAPES that decide
//! it is `refusal_detail_pointer_denial_class.rs`. What only this suite takes is the sweep
//! ACROSS THE API: that a caller granted nothing of this service is refused the bare sentence
//! by every operation of it, rather than by the few a recording happened to exercise.
//!
//! No error shape of this model carries that refusal — no operation of this service lists an
//! access error (`smithy_query(query="digest")`) — so it is the AWS-common
//! `AccessDeniedException` the authorization layer in front of the service answers, at the
//! status this `awsJson1_0` endpoint refuses a caller under. With neither an identity-based
//! nor a resource-based allow a request is denied (IAM User Guide, *Policy evaluation logic*).
//!
//! The rows differ along what the rule generalises over: WHICH operation is called (a start, a
//! read of a workflow, three reads and a stop of one run, a worker's poll of an activity, a
//! create, a listing addressing no resource of its own, a tag read, and the three settlements
//! addressed by a task token), WHICH member the ARN the decision is taken on came from (the
//! request's own ARN member, the task token it carries, the name a create mints, and none at
//! all), WHICH kind of resource that ARN names (a state machine, one of its executions, an
//! activity, every state machine of the Region), and WHICH other service the one document in
//! force is written about. Each sweep also reads this service's own state afterwards, so a
//! refusal that still started, stopped, settled or created something fails here.

use serde_json::{json, Value};

use crate::identity_policy_authorization::{
    activity_handoff, activity_task_token, allowing, assert_refusal,
    assert_refusal_pointing_at_its_detail, callback_machine, callback_task_token, every_resource,
    message, no_grant, not_authorized, Emulator, Principal, ACCESS_DENIED, ACCESS_DENIED_STATUS,
    ACCOUNT_KEY, STATE_MACHINE_TYPE,
};
use crate::state_machine_lifecycle::{
    error_code, string, ACCOUNT, HELLO_DEFINITION, REGION, ROLE_ARN,
};

/// The status an execution waiting at a callback (`.waitForTaskToken`) task sits in
/// (`smithy_query(query="shape", shape="ExecutionStatus")`): what a refused settlement must
/// leave it in.
const RUNNING: &str = "RUNNING";

/// The activity a refused create would mint — asserted NOT to exist afterwards.
const CREATED_ACTIVITY: &str = "ungranted-created-activity";

/// The role every caller below assumes, and the state-machine role the callback fixture runs
/// as.
const CALLER_ROLE: &str = "ungranted-caller";
const POINTER_CALLER_ROLE: &str = "ungranted-pointer-caller";
const MACHINE_ROLE: &str = "ungranted-machines";

/// The ARN of the activity `name` in the Region every call below is signed for, and of one
/// state machine's named execution: written out here rather than built from the service's own
/// helpers, so the resource a refusal reports has something to be wrong about.
fn activity_arn(name: &str) -> String {
    format!("arn:aws:states:{REGION}:{ACCOUNT}:activity:{name}")
}

/// The ARNs the rows address, each created through this service's own API.
struct Fixtures {
    /// The state machine a machine-addressed row names, and one execution of it.
    machine: String,
    execution: String,
    /// Another state machine of the account: what a grant of the action names instead.
    elsewhere: String,
    /// The activity a worker polls, the token one of its tasks was handed out under, and
    /// another activity of the account for a grant to name.
    activity: String,
    activity_token: String,
    other_activity: String,
    /// The callback machine, the execution waiting at its task, and that task's token — the
    /// resource a token-addressed row is judged against is that MACHINE.
    callback_parent: String,
    callback_execution: String,
    callback_token: String,
}

/// One Step Functions call as the account's own published credential, which no identity
/// policy governs: the fixtures, and the readings a sweep checks its own effect with.
async fn as_account(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = emulator.call_as(ACCOUNT_KEY, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the account's own {operation} to be served, got {status} with \
         {answered:?}"
    );
    answered
}

/// A state machine of the account whose one state holds nothing open, as its ARN.
async fn machine(emulator: &Emulator, name: &str) -> String {
    let created = as_account(
        emulator,
        name,
        "CreateStateMachine",
        &json!({ "name": name, "definition": HELLO_DEFINITION, "roleArn": ROLE_ARN }),
    )
    .await;
    string(&created, "stateMachineArn")
}

/// Everything the rows address, created as the account: the two state machines, one execution,
/// the two activities with a task token outstanding on the first, and the callback machine with
/// its own execution waiting at a task whose token is held outside.
async fn fixtures(emulator: &Emulator) -> Fixtures {
    let case = "setup";
    let machine_role = emulator.state_machine_role(MACHINE_ROLE).await;
    let addressed = machine(emulator, "ungranted-addressed").await;
    let started = as_account(
        emulator,
        case,
        "StartExecution",
        &json!({ "stateMachineArn": addressed, "name": "planted" }),
    )
    .await;
    let elsewhere = machine(emulator, "ungranted-elsewhere").await;
    let (activity, activity_machine) = activity_handoff(emulator, "ungranted-handoff").await;
    let activity_token =
        activity_task_token(emulator, case, &activity, &activity_machine, "worker-run").await;
    let other = as_account(
        emulator,
        case,
        "CreateActivity",
        &json!({ "name": "ungranted-other-activity" }),
    )
    .await;
    let callback_parent = callback_machine(emulator, "ungranted-callback", &machine_role).await;
    let (callback_token, callback_execution) =
        callback_task_token(emulator, case, &callback_parent, "callback-run").await;
    Fixtures {
        machine: addressed,
        execution: string(&started, "executionArn"),
        elsewhere,
        activity,
        activity_token,
        other_activity: string(&other, "activityArn"),
        callback_parent,
        callback_execution,
        callback_token,
    }
}

/// One refused call: the operation, the request it is made with, and the ARN the decision about
/// it is taken on — which is the resource its refusal names.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    resource: String,
}

impl Row {
    /// The IAM action the call performs: an action of this service is its operation's own name
    /// under this service's action namespace.
    fn action(&self) -> String {
        format!("states:{}", self.operation)
    }
}

/// Every call the sweep is taken over, one per way a request of this service names the resource
/// it is about.
fn rows(fixtures: &Fixtures) -> Vec<Row> {
    vec![
        Row {
            case: "a start addressed by the state machine ARN",
            operation: "StartExecution",
            body: json!({ "stateMachineArn": fixtures.machine, "name": "ungranted-run" }),
            resource: fixtures.machine.clone(),
        },
        Row {
            case: "a read of the state machine",
            operation: "DescribeStateMachine",
            body: json!({ "stateMachineArn": fixtures.machine }),
            resource: fixtures.machine.clone(),
        },
        Row {
            case: "a list of a state machine's executions",
            operation: "ListExecutions",
            body: json!({ "stateMachineArn": fixtures.machine }),
            resource: fixtures.machine.clone(),
        },
        Row {
            case: "a read of a resource's tags",
            operation: "ListTagsForResource",
            body: json!({ "resourceArn": fixtures.machine }),
            resource: fixtures.machine.clone(),
        },
        Row {
            case: "a read of one execution",
            operation: "DescribeExecution",
            body: json!({ "executionArn": fixtures.execution }),
            resource: fixtures.execution.clone(),
        },
        Row {
            case: "a read of one execution's history",
            operation: "GetExecutionHistory",
            body: json!({ "executionArn": fixtures.execution }),
            resource: fixtures.execution.clone(),
        },
        Row {
            case: "a stop of one execution",
            operation: "StopExecution",
            body: json!({ "executionArn": fixtures.execution }),
            resource: fixtures.execution.clone(),
        },
        Row {
            case: "a worker's poll of an activity",
            operation: "GetActivityTask",
            body: json!({ "activityArn": fixtures.activity, "workerName": "ungranted-worker" }),
            resource: fixtures.activity.clone(),
        },
        Row {
            case: "a create judged against the ARN its name mints",
            operation: "CreateActivity",
            body: json!({ "name": CREATED_ACTIVITY }),
            resource: activity_arn(CREATED_ACTIVITY),
        },
        Row {
            case: "a listing that names no resource of its own",
            operation: "ListStateMachines",
            body: json!({}),
            // A call naming no resource of this service is judged against every resource of
            // the kind its API is about, written as that type's wildcard ARN.
            resource: every_resource(STATE_MACHINE_TYPE),
        },
        Row {
            case: "a settlement addressed by a callback task token",
            operation: "SendTaskSuccess",
            body: json!({
                "taskToken": fixtures.callback_token,
                "output": r#"{"approved":true}"#,
            }),
            // A callback token names the execution waiting at the task, whose own resource is
            // the state machine it is a run of.
            resource: fixtures.callback_parent.clone(),
        },
        Row {
            case: "a failure addressed by a callback task token",
            operation: "SendTaskFailure",
            body: json!({
                "taskToken": fixtures.callback_token,
                "error": "WorkerSaidNo",
                "cause": "the work outside refused",
            }),
            resource: fixtures.callback_parent.clone(),
        },
        Row {
            case: "a heartbeat addressed by an activity task token",
            operation: "SendTaskHeartbeat",
            body: json!({ "taskToken": fixtures.activity_token }),
            resource: fixtures.activity.clone(),
        },
    ]
}

/// The documents put in force in turn, each allowing something and nothing of THIS service:
/// one write action of another service on one resource of it, every action of another service,
/// and two services' actions at once.
fn documents() -> Vec<(&'static str, Value)> {
    vec![
        (
            "one write action of another service",
            allowing(&["s3:PutObject"], &["arn:aws:s3:::ungranted-bucket/*"]),
        ),
        ("every action of another service", allowing(&["logs:*"], &["*"])),
        (
            "two other services' actions",
            allowing(&["dynamodb:GetItem", "sqs:SendMessage"], &["*"]),
        ),
    ]
}

/// RULE: a call refused because no readable document states an `Allow` spelling the action
/// asked for is answered IAM's sentence — the principal, the action, the ARN the request
/// addressed and the clause that no identity-based policy allows that action — and ENDS there,
/// whichever operation of this service was called and whichever kind of ARN the decision was
/// taken on; and the refused call leaves this service's own state exactly as it was.
#[tokio::test]
async fn a_refusal_without_any_grant_of_the_action_states_its_decision_alone() {
    let emulator = Emulator::new();
    let fixtures = fixtures(&emulator).await;
    let documents = documents();
    let caller: Principal = emulator
        .assumed_role(CALLER_ROLE, &documents[0].1)
        .await;

    for (named, document) in &documents {
        emulator.put_role_policy(CALLER_ROLE, document).await;
        for row in rows(&fixtures) {
            let (status, answer) = emulator
                .call_as(&caller.access_key_id, row.operation, &row.body)
                .await;
            let case = format!("{} under a document naming {named}", row.case);
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (ACCESS_DENIED_STATUS, ACCESS_DENIED),
                "case {case:?}: expected the call to be refused, got {status} with {answer:?}"
            );
            let action = row.action();
            let sentence =
                not_authorized(&caller.arn, &action, &row.resource, &no_grant(&action));
            assert_refusal(&case, &message(&answer), &sentence);
        }
    }

    // And none of those refusals did any of the work they asked for: the machine holds the one
    // execution planted for it, the callback execution is still waiting at its task, and the
    // activity the refused create named does not exist.
    let case = "the state left by the refused sweep";
    let listed = as_account(
        &emulator,
        case,
        "ListExecutions",
        &json!({ "stateMachineArn": fixtures.machine }),
    )
    .await;
    let held = listed
        .get("executions")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    assert_eq!(
        held, 1,
        "case {case:?}: expected the one planted execution to be all the machine holds, got \
         {held} in {listed:?}"
    );
    let described = as_account(
        &emulator,
        case,
        "DescribeExecution",
        &json!({ "executionArn": fixtures.callback_execution }),
    )
    .await;
    assert_eq!(
        string(&described, "status"),
        RUNNING,
        "case {case:?}: expected the refused settlements to leave the execution {RUNNING}, got \
         {described:?}"
    );
    let activities = as_account(&emulator, case, "ListActivities", &json!({})).await;
    let minted = activity_arn(CREATED_ACTIVITY);
    let holds_it = activities
        .get("activities")
        .and_then(Value::as_array)
        .is_some_and(|held| {
            held.iter()
                .any(|activity| activity.get("activityArn").and_then(Value::as_str) == Some(&minted))
        });
    assert!(
        !holds_it,
        "case {case:?}: expected the refused create to have minted no activity, got {activities:?}"
    );
}

/// One refused call whose caller DOES hold a grant spelling the action it asked for, written
/// about another resource of this service.
struct PointerRow {
    case: &'static str,
    operation: &'static str,
    body: Value,
    resource: String,
    /// The ARN the grant of that action names instead of the one the decision is taken on.
    granted_on: String,
}

/// RULE, the other side of the same line: the identical refusal of a caller whose documents in
/// force DO state an `Allow` spelling the action — written about another resource of this
/// service, so no statement of them is about this request — closes that sentence with the
/// pointer at the decision's authorization detail, naming one authorization id twice.
///
/// Three rows, so the line is not about one operation: the two operations whose refusal this
/// suite's sweep reads as the bare sentence, and one addressed by a task token.
#[tokio::test]
async fn a_grant_spelling_the_action_closes_the_same_refusal_with_its_detail_pointer() {
    let emulator = Emulator::new();
    let fixtures = fixtures(&emulator).await;
    let caller: Principal = emulator
        .assumed_role(POINTER_CALLER_ROLE, &allowing(&["s3:PutObject"], &["*"]))
        .await;

    for row in [
        PointerRow {
            case: "a start whose grant names another state machine",
            operation: "StartExecution",
            body: json!({ "stateMachineArn": fixtures.machine, "name": "pointer-run" }),
            resource: fixtures.machine.clone(),
            granted_on: fixtures.elsewhere.clone(),
        },
        PointerRow {
            case: "a settlement whose grant names another state machine",
            operation: "SendTaskSuccess",
            body: json!({
                "taskToken": fixtures.callback_token,
                "output": r#"{"approved":true}"#,
            }),
            resource: fixtures.callback_parent.clone(),
            granted_on: fixtures.elsewhere.clone(),
        },
        PointerRow {
            case: "a worker's poll whose grant names another activity",
            operation: "GetActivityTask",
            body: json!({ "activityArn": fixtures.activity, "workerName": "pointer-worker" }),
            resource: fixtures.activity.clone(),
            granted_on: fixtures.other_activity.clone(),
        },
    ] {
        let action = format!("states:{}", row.operation);
        emulator
            .put_role_policy(
                POINTER_CALLER_ROLE,
                &allowing(&[action.as_str()], &[row.granted_on.as_str()]),
            )
            .await;
        let (status, answer) = emulator
            .call_as(&caller.access_key_id, row.operation, &row.body)
            .await;
        let case = row.case;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the call to be refused, got {status} with {answer:?}"
        );
        let sentence = not_authorized(&caller.arn, &action, &row.resource, &no_grant(&action));
        assert_refusal_pointing_at_its_detail(case, &message(&answer), &sentence);
    }
}
