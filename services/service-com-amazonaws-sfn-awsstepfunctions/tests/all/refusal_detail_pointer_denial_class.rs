// SPDX-License-Identifier: CC0-1.0

//! WHICH refusals of this service hand a caller an authorization id, and which state their
//! decision and stop.
//!
//! The rule under test: a call this service refuses on the policies in force is answered the
//! sentence naming the principal, the action, the resource and the rule that withheld the
//! grant, and that sentence CLOSES with the pointer at the decision's authorization detail
//! exactly where the decision turned on WHICH RESOURCES a grant about the action asked for is
//! scoped to — a document in force states an `Allow` SPELLING that action, no statement of it
//! is about this request, and the ARN the decision was taken on is a WORKFLOW the account
//! HOLDS — so that the sentence's reason (no identity-based policy allows the action) is not
//! the whole story. Four refusals state their decision and stop: one no document in force
//! says anything about the action for (including a caller IAM holds no document for at all, and
//! one whose grant only reaches the action through a wildcard), one a statement ABOUT the
//! request withheld — explicitly denying it, or granting it only under a `Condition` the
//! request's own values do not satisfy — one decided against the ARN the call would MINT
//! rather than a resource the account holds, and one decided against ONE RUN of a workflow
//! rather than against a workflow itself.
//!
//! The wording of the pointer itself, and the one reader of each class, live in
//! `refusal_points_at_its_authorization_detail.rs`; what this file is about is the LINE
//! between the two classes, taken over what it generalises over: which action the call asks
//! for, which operation makes it (an asynchronous start, a read of one execution, a create
//! judged against the ARN its name mints, and the `iam:PassRole` a control-plane request
//! takes), which resource the decision is made against, whether the grant misses the request
//! by its `Resource` or by a `Condition`, whether it SPELLS the action or only reaches it
//! through a wildcard, and whether the caller holds a document at all.

use serde_json::{json, Value};

use crate::identity_policy_authorization::{
    allowing, message, no_grant, not_authorized, Emulator, Principal, ACCESS_DENIED,
    ACCESS_DENIED_STATUS, ACCOUNT_KEY,
};
use crate::refusal_points_at_its_authorization_detail::{
    assert_points_at_its_detail, assert_states_the_decision_alone,
};
use crate::state_machine_lifecycle::{
    error_code, string, ACCOUNT, HELLO_DEFINITION, REGION, ROLE_ARN,
};

/// The clause a refusal a statement about the request explicitly denied is stated with.
const EXPLICIT_DENY: &str = "with an explicit deny in an identity-based policy";

/// The IAM action a request that hands this service a role performs, which a control-plane
/// create takes beside the action of its own operation.
const PASS_ROLE: &str = "iam:PassRole";

/// The condition key a start publishes for the qualifier it was reached through, which is what
/// lets a grant of the start be narrowed to one alias or version.
const QUALIFIER_KEY: &str = "states:StateMachineQualifier";

/// The ARNs the rows address and the ARNs their documents are written on: what a row asks for
/// is a call about the first of each pair, which the document in force is not about.
struct Fixtures {
    /// The state machine the requests name.
    machine: String,
    /// An execution of it, as an execution-addressed request names one.
    execution: String,
    /// Another state machine of the account: what a mis-scoped grant names instead.
    elsewhere: String,
    /// The executions of that other machine, as a grant written on execution ARNs names them.
    executions_elsewhere: String,
    /// The activity ARN a create would mint, and another the account holds.
    activity: String,
    /// The role a control-plane create hands this service, and another one a grant names.
    passed_role: String,
    other_role: String,
}

/// The activity a create row asks for, which is also the ARN its refusal names.
const CREATED_ACTIVITY: &str = "detail-class-activity";

impl Fixtures {
    fn new(machine: String, execution: String, elsewhere: String) -> Self {
        let executions_elsewhere =
            format!("{}:*", elsewhere.replace(":stateMachine:", ":execution:"));
        Self {
            machine,
            execution,
            elsewhere,
            executions_elsewhere,
            activity: format!("arn:aws:states:{REGION}:{ACCOUNT}:activity:{CREATED_ACTIVITY}"),
            passed_role: ROLE_ARN.to_string(),
            other_role: format!("arn:aws:iam::{ACCOUNT}:role/DetailClassOtherRole"),
        }
    }
}

/// One refused call: the document in force on the caller, what the call asks for, the sentence
/// the refusal is stated with, and whether it closes with the pointer at its decision's detail.
struct Row {
    case: &'static str,
    document: fn(&Fixtures) -> Value,
    operation: &'static str,
    request: fn(&Fixtures) -> Value,
    /// The action the refusal names, which is the one the document is asked about.
    action: &'static str,
    resource: fn(&Fixtures) -> String,
    reason: fn(&str) -> String,
    points_at_its_detail: bool,
}

/// A document allowing `actions` on `resources` under `condition`.
fn allowing_under(actions: &[&str], resources: &[&str], condition: Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": actions,
            "Resource": resources,
            "Condition": condition,
        }]
    })
}

/// A document allowing every action of this service and denying `action` explicitly.
fn denying(action: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": "states:*", "Resource": "*" },
            { "Effect": "Deny", "Action": action, "Resource": "*" },
        ]
    })
}

/// The rows, each a document in force asked about one call.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The class the recorded refusal that KEEPS its pointer is of: a grant about the
            // very action asked for, scoped to another resource of this service.
            case: "a grant of the start scoped to another state machine",
            document: |fixtures| {
                allowing(&["states:StartExecution"], &[fixtures.elsewhere.as_str()])
            },
            operation: "StartExecution",
            request: |fixtures| json!({ "stateMachineArn": fixtures.machine, "name": "run" }),
            action: "states:StartExecution",
            resource: |fixtures| fixtures.machine.clone(),
            reason: no_grant,
            points_at_its_detail: true,
        },
        Row {
            // The same grant missed by its `Condition` rather than by its `Resource`: the
            // statement IS about this request, so what withheld it is a value the request
            // carried, and the refusal states that decision and stops there.
            case: "a grant of the start narrowed to a qualifier the request carries none of",
            document: |fixtures| {
                allowing_under(
                    &["states:StartExecution"],
                    &[fixtures.machine.as_str()],
                    json!({ "StringEquals": { QUALIFIER_KEY: "PROD" } }),
                )
            },
            operation: "StartExecution",
            request: |fixtures| json!({ "stateMachineArn": fixtures.machine, "name": "run" }),
            action: "states:StartExecution",
            resource: |fixtures| fixtures.machine.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            // A grant that REACHES the action through a prefix wildcard says nothing about
            // this action in particular, so there is no statement about it to point at.
            case: "a grant reaching the start only through a prefix wildcard",
            document: |fixtures| allowing(&["states:Start*"], &[fixtures.elsewhere.as_str()]),
            operation: "StartExecution",
            request: |fixtures| json!({ "stateMachineArn": fixtures.machine, "name": "run" }),
            action: "states:StartExecution",
            resource: |fixtures| fixtures.machine.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            case: "a document naming another action of this service",
            document: |_| allowing(&["states:DescribeExecution"], &["*"]),
            operation: "StartExecution",
            request: |fixtures| json!({ "stateMachineArn": fixtures.machine, "name": "run" }),
            action: "states:StartExecution",
            resource: |fixtures| fixtures.machine.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            case: "a document naming only another service's actions",
            document: |_| allowing(&["logs:PutLogEvents"], &["*"]),
            operation: "StartExecution",
            request: |fixtures| json!({ "stateMachineArn": fixtures.machine, "name": "run" }),
            action: "states:StartExecution",
            resource: |fixtures| fixtures.machine.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            // IAM's OTHER clause: the sentence already names the kind of statement that
            // refused the call, so nothing further is pointed at.
            case: "a grant of every action overturned by an explicit deny of the start",
            document: |_| denying("states:StartExecution"),
            operation: "StartExecution",
            request: |fixtures| json!({ "stateMachineArn": fixtures.machine, "name": "run" }),
            action: "states:StartExecution",
            resource: |fixtures| fixtures.machine.clone(),
            reason: |_| EXPLICIT_DENY.to_string(),
            points_at_its_detail: false,
        },
        Row {
            // Another operation, addressed by EXECUTION ARN: a decision taken on ONE RUN of a
            // workflow states itself and stops, however the documents in force are written —
            // this grant SPELLS the read and names another machine's executions, which on a
            // workflow resource is the class that points at its detail.
            case: "a grant of the read scoped to another machine's executions",
            document: |fixtures| {
                allowing(
                    &["states:DescribeExecution"],
                    &[fixtures.executions_elsewhere.as_str()],
                )
            },
            operation: "DescribeExecution",
            request: |fixtures| json!({ "executionArn": fixtures.execution }),
            action: "states:DescribeExecution",
            resource: |fixtures| fixtures.execution.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            case: "a read by a caller whose grant names the start instead",
            document: |fixtures| {
                allowing(&["states:StartExecution"], &[fixtures.machine.as_str()])
            },
            operation: "DescribeExecution",
            request: |fixtures| json!({ "executionArn": fixtures.execution }),
            action: "states:DescribeExecution",
            resource: |fixtures| fixtures.execution.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            // A create, judged against the ARN its name would mint: a grant about that very
            // create, scoped to another activity of the account — and the decision is taken on
            // a resource the account does not hold, so the refusal states it alone.
            case: "a grant of the create scoped to another activity",
            document: |_| {
                allowing(
                    &["states:CreateActivity"],
                    &[&format!(
                        "arn:aws:states:{REGION}:{ACCOUNT}:activity:somewhere-else"
                    ) as &str],
                )
            },
            operation: "CreateActivity",
            request: |_| json!({ "name": CREATED_ACTIVITY }),
            action: "states:CreateActivity",
            resource: |fixtures| fixtures.activity.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            case: "a create by a caller whose documents name no create of this service",
            document: |_| allowing(&["states:DescribeActivity"], &["*"]),
            operation: "CreateActivity",
            request: |_| json!({ "name": CREATED_ACTIVITY }),
            action: "states:CreateActivity",
            resource: |fixtures| fixtures.activity.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
        Row {
            // The OTHER question the gate asks: may the caller hand this service a role. The
            // operation's own action is allowed, so what refuses the call is the pass — and
            // the document SPELLS that action, naming another role.
            case: "a pass of a role the caller's iam:PassRole grant does not name",
            document: |fixtures| {
                json!({
                    "Version": "2012-10-17",
                    "Statement": [
                        {
                            "Effect": "Allow",
                            "Action": "states:CreateStateMachine",
                            "Resource": "*",
                        },
                        { "Effect": "Allow", "Action": PASS_ROLE, "Resource": fixtures.other_role },
                    ]
                })
            },
            operation: "CreateStateMachine",
            request: |fixtures| {
                json!({
                    "name": "detail-class-passed",
                    "definition": HELLO_DEFINITION,
                    "roleArn": fixtures.passed_role,
                })
            },
            action: PASS_ROLE,
            resource: |fixtures| fixtures.passed_role.clone(),
            reason: no_grant,
            points_at_its_detail: true,
        },
        Row {
            case: "a pass by a caller holding no iam:PassRole at all",
            document: |_| allowing(&["states:CreateStateMachine"], &["*"]),
            operation: "CreateStateMachine",
            request: |fixtures| {
                json!({
                    "name": "detail-class-unpassed",
                    "definition": HELLO_DEFINITION,
                    "roleArn": fixtures.passed_role,
                })
            },
            action: PASS_ROLE,
            resource: |fixtures| fixtures.passed_role.clone(),
            reason: no_grant,
            points_at_its_detail: false,
        },
    ]
}

/// A state machine of the account, created as the account's own credential — which no
/// identity policy governs.
async fn machine(emulator: &Emulator, name: &str) -> String {
    let (status, created) = emulator
        .call_as(
            ACCOUNT_KEY,
            "CreateStateMachine",
            &json!({ "name": name, "definition": HELLO_DEFINITION, "roleArn": ROLE_ARN }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected the fixture machine to be created, got {status} with {created:?}"
    );
    string(&created, "stateMachineArn")
}

/// One execution of `machine`, started as the account's own credential: what an
/// execution-addressed row names.
async fn execution(emulator: &Emulator, machine: &str, name: &str) -> String {
    let (status, started) = emulator
        .call_as(
            ACCOUNT_KEY,
            "StartExecution",
            &json!({ "stateMachineArn": machine, "name": name }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected the fixture execution to be started, got {status} with \
         {started:?}"
    );
    string(&started, "executionArn")
}

/// Make the fixtures: the machine the rows address, one execution of it, and the other machine
/// their mis-scoped grants name.
async fn fixtures(emulator: &Emulator) -> Fixtures {
    let addressed = machine(emulator, "detail-class-addressed").await;
    let run = execution(emulator, &addressed, "planted").await;
    let elsewhere = machine(emulator, "detail-class-elsewhere").await;
    Fixtures::new(addressed, run, elsewhere)
}

/// RULE: what the documents in force say about the ACTION the call asked for, and what the
/// decision turned on, decide whether the refusal closes with the pointer at that decision's
/// authorization detail — a statement SPELLING that action which is about no resource this
/// request addresses closes it, and nothing else does — whichever operation was called, on
/// whichever resource, and whether the refusal is IAM's implicit or explicit clause.
#[tokio::test]
async fn what_the_documents_say_about_the_action_decides_the_refusals_class() {
    let emulator = Emulator::new();
    let fixtures = fixtures(&emulator).await;
    let role_name = "detail-class-runner";
    let caller: Principal = emulator
        .assumed_role(role_name, &allowing(&["s3:GetObject"], &["*"]))
        .await;

    for row in rows() {
        emulator
            .put_role_policy(role_name, &(row.document)(&fixtures))
            .await;
        let (status, answer) = emulator
            .call_as(
                &caller.access_key_id,
                row.operation,
                &(row.request)(&fixtures),
            )
            .await;
        let case = row.case;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the call to be refused, got {status} with {answer:?}"
        );
        let sentence = not_authorized(
            &caller.arn,
            row.action,
            &(row.resource)(&fixtures),
            &(row.reason)(row.action),
        );
        let stated = message(&answer);
        if row.points_at_its_detail {
            assert_points_at_its_detail(case, &stated, &sentence, REGION);
        } else {
            assert_states_the_decision_alone(case, &stated, &sentence);
        }
    }
}

/// RULE, for the class the recorded refusal of a function's own execution-role session is of:
/// a caller IAM holds NO identity document for at all is refused the sentence and nothing
/// after it — there is no statement about the action for an authorization detail to be read
/// about — and the refused call leaves the account exactly as it was.
///
/// Both operations are asked, so the rule is not about the start alone, and the grant is first
/// put in force and then deleted: the identical call is served while the document stands.
#[tokio::test]
async fn a_caller_holding_no_document_at_all_is_refused_the_decision_alone() {
    let emulator = Emulator::new();
    let fixtures = fixtures(&emulator).await;
    let role_name = "detail-class-undocumented";
    let granted = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": ["states:StartExecution", "states:DescribeExecution"],
            "Resource": "*",
        }]
    });
    let caller = emulator.assumed_role(role_name, &granted).await;

    // The positive control: with the document in force the identical calls are served.
    for (case, operation, request) in [
        (
            "the granted start",
            "StartExecution",
            json!({ "stateMachineArn": fixtures.machine, "name": "granted-run" }),
        ),
        (
            "the granted read",
            "DescribeExecution",
            json!({ "executionArn": fixtures.execution }),
        ),
    ] {
        let (status, answer) = emulator
            .call_as(&caller.access_key_id, operation, &request)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the call to be served while the grant stands, got {status} \
             with {answer:?}"
        );
    }

    // And with the document deleted, the role IAM holds carries none at all.
    emulator.delete_role_policy(role_name).await;
    let held_before = held_executions(&emulator, &fixtures.machine).await;
    for (case, operation, action, request, resource) in [
        (
            "a start by a caller holding no document",
            "StartExecution",
            "states:StartExecution",
            json!({ "stateMachineArn": fixtures.machine, "name": "refused-run" }),
            fixtures.machine.clone(),
        ),
        (
            "a read by a caller holding no document",
            "DescribeExecution",
            "states:DescribeExecution",
            json!({ "executionArn": fixtures.execution }),
            fixtures.execution.clone(),
        ),
    ] {
        let (status, answer) = emulator
            .call_as(&caller.access_key_id, operation, &request)
            .await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (ACCESS_DENIED_STATUS, ACCESS_DENIED),
            "case {case:?}: expected the call to be refused, got {status} with {answer:?}"
        );
        let sentence = not_authorized(&caller.arn, action, &resource, &no_grant(action));
        assert_states_the_decision_alone(case, &message(&answer), &sentence);
    }

    let held_after = held_executions(&emulator, &fixtures.machine).await;
    assert_eq!(
        held_after, held_before,
        "case \"a refused start\": expected the refused start to leave {held_before:?} \
         execution(s), got {held_after:?}"
    );
}

/// How many executions `machine` holds, read as the account's own credential.
async fn held_executions(emulator: &Emulator, machine: &str) -> usize {
    let (status, listed) = emulator
        .call_as(
            ACCOUNT_KEY,
            "ListExecutions",
            &json!({ "stateMachineArn": machine }),
        )
        .await;
    assert_eq!(
        status, 200,
        "expected the account's own listing to be served, got {status} with {listed:?}"
    );
    listed
        .get("executions")
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}
