// SPDX-License-Identifier: CC0-1.0

//! WHAT a refusal of this service has to have turned on for it to hand a caller an
//! authorization id: the RESOURCES a grant about the action asked for is scoped to, and a
//! resource the account HOLDS.
//!
//! The rule under test: a call this service refuses on the identity-based policies in force is
//! answered IAM's one sentence — the principal, the action, the resource and the clause saying
//! which rule withheld the grant — and that sentence closes with the pointer at the decision's
//! authorization detail only where the decision turned on which RESOURCES a grant about that
//! very action names: a document in force spells the action, no statement of those documents is
//! about this request, and the ARN the decision was taken on is a resource of the account. A
//! refusal a statement ABOUT the request withheld — one whose `Resource` covers the ARN
//! addressed and whose `Condition` the request's own values do not satisfy — and a refusal
//! decided against the ARN the call itself would MINT state their decision and stop there:
//! there is no record of a decision about other resources to read, and no resource the account
//! holds for one to be about.
//!
//! The rows span what the rule generalises over: which action the call asks for (a start, a
//! read of an activity, a tagging, two creates), which operation asks it, which resource the
//! decision names (a state machine, an activity, the ARN a create would mint), which CONDITION
//! family narrowed the grant (the qualifier a start was reached through, the tags of the
//! addressed resource, the tags a request writes) and whether the grant was missed by its
//! `Resource` or by that `Condition`. The pointer's own wording, and the one reader of each
//! class, live in `refusal_points_at_its_authorization_detail.rs`.

use serde_json::{json, Value};

use crate::identity_policy_authorization::{
    allowing, assert_refusal, assert_refusal_pointing_at_its_detail, message, no_grant,
    not_authorized, Emulator, Principal, ACCESS_DENIED, ACCESS_DENIED_STATUS, ACCOUNT_KEY,
};
use crate::state_machine_lifecycle::{
    error_code, string, ACCOUNT, HELLO_DEFINITION, REGION, ROLE_ARN,
};

/// The condition key a start publishes for the qualifier it was reached through.
const QUALIFIER_KEY: &str = "states:StateMachineQualifier";

/// The tag key the rows' tag conditions are written over, and the value the fixture activity
/// carries for it — which is NOT the value those conditions admit.
const TAG_KEY: &str = "env";
const CARRIED_TAG: &str = "production";
const ADMITTED_TAG: &str = "staging";

/// The names the rows' creates ask for: the ARN such a call is decided against is the one its
/// own name would mint, which the account does not hold.
const MINTED_MACHINE: &str = "scope-line-minted-machine";
const MINTED_ACTIVITY: &str = "scope-line-minted-activity";

/// The ARNs the rows address, and the ARNs their documents are written on.
struct Fixtures {
    /// The state machine the account holds and the rows' starts name.
    machine: String,
    /// Another state machine ARN: what a mis-scoped grant of a start or a create names instead.
    other_machine: String,
    /// The activity the account holds, carrying [`CARRIED_TAG`] for [`TAG_KEY`].
    activity: String,
    /// Another activity ARN: what a mis-scoped grant of a read or a create names instead.
    other_activity: String,
    /// The ARN a create of [`MINTED_MACHINE`] would mint, which is what its refusal names.
    minted_machine: String,
    /// The ARN a create of [`MINTED_ACTIVITY`] would mint.
    minted_activity: String,
}

/// A document allowing `actions` on `resources` only while `condition` holds.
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

/// A condition over one key, satisfied only by [`ADMITTED_TAG`].
fn admitting_only_the_other_value(key: &str) -> Value {
    json!({ "StringEquals": { key: ADMITTED_TAG } })
}

/// One refused call: the document in force, what the call asks for, the sentence its refusal is
/// stated with, and whether that sentence closes with the pointer at its decision's detail.
struct Row {
    case: &'static str,
    document: fn(&Fixtures) -> Value,
    operation: &'static str,
    request: fn(&Fixtures) -> Value,
    /// The action the refusal names, which is the one the documents are asked about.
    action: &'static str,
    /// The resource the refusal names: the ARN the decision was taken on.
    resource: fn(&Fixtures) -> String,
    points_at_its_detail: bool,
}

/// The rows, each one document in force asked about one call.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The class the recorded refusal that KEEPS its pointer is of: a grant about the
            // very action asked for, naming another resource of this service.
            case: "a start whose grant names another state machine",
            document: |fixtures| {
                allowing(&["states:StartExecution"], &[fixtures.other_machine.as_str()])
            },
            operation: "StartExecution",
            request: |fixtures| json!({ "stateMachineArn": fixtures.machine, "name": "run" }),
            action: "states:StartExecution",
            resource: |fixtures| fixtures.machine.clone(),
            points_at_its_detail: true,
        },
        Row {
            // The same class on another operation and another kind of resource: a read of an
            // activity the account holds, by a caller granted the read on another activity.
            case: "a read of an activity whose grant names another activity",
            document: |fixtures| {
                allowing(
                    &["states:DescribeActivity"],
                    &[fixtures.other_activity.as_str()],
                )
            },
            operation: "DescribeActivity",
            request: |fixtures| json!({ "activityArn": fixtures.activity }),
            action: "states:DescribeActivity",
            resource: |fixtures| fixtures.activity.clone(),
            points_at_its_detail: true,
        },
        Row {
            // A statement ABOUT the request, withheld by a `Condition` over the qualifier the
            // start was reached through: the grant covers the state machine addressed, so what
            // refused the call is a value the request carried.
            case: "a start whose grant is narrowed to a qualifier the request carries none of",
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
            points_at_its_detail: false,
        },
        Row {
            // The same, narrowed by the TAGS OF THE ADDRESSED RESOURCE instead: another
            // condition family, over a value of the account's own state.
            case: "a read whose grant is narrowed to another value of the resource's tag",
            document: |_| {
                allowing_under(
                    &["states:DescribeActivity"],
                    &["*"],
                    admitting_only_the_other_value(&format!("aws:ResourceTag/{TAG_KEY}")),
                )
            },
            operation: "DescribeActivity",
            request: |fixtures| json!({ "activityArn": fixtures.activity }),
            action: "states:DescribeActivity",
            resource: |fixtures| fixtures.activity.clone(),
            points_at_its_detail: false,
        },
        Row {
            // And narrowed by the TAGS THE REQUEST WRITES: a third condition family, over a
            // value of the request itself.
            case: "a tagging whose grant is narrowed to another value of the written tag",
            document: |_| {
                allowing_under(
                    &["states:TagResource"],
                    &["*"],
                    admitting_only_the_other_value(&format!("aws:RequestTag/{TAG_KEY}")),
                )
            },
            operation: "TagResource",
            request: |fixtures| {
                json!({
                    "resourceArn": fixtures.activity,
                    "tags": [{ "key": TAG_KEY, "value": CARRIED_TAG }],
                })
            },
            action: "states:TagResource",
            resource: |fixtures| fixtures.activity.clone(),
            points_at_its_detail: false,
        },
        Row {
            // A create, decided against the ARN its own name would mint: the grant spells that
            // create and names another state machine, and the account holds no resource the
            // decision was about.
            case: "a create of a state machine whose grant names another state machine",
            document: |fixtures| {
                allowing(
                    &["states:CreateStateMachine"],
                    &[fixtures.other_machine.as_str()],
                )
            },
            operation: "CreateStateMachine",
            request: |_| {
                json!({
                    "name": MINTED_MACHINE,
                    "definition": HELLO_DEFINITION,
                    "roleArn": ROLE_ARN,
                })
            },
            action: "states:CreateStateMachine",
            resource: |fixtures| fixtures.minted_machine.clone(),
            points_at_its_detail: false,
        },
        Row {
            // The other create of this service, for the same reason.
            case: "a create of an activity whose grant names another activity",
            document: |fixtures| {
                allowing(
                    &["states:CreateActivity"],
                    &[fixtures.other_activity.as_str()],
                )
            },
            operation: "CreateActivity",
            request: |_| json!({ "name": MINTED_ACTIVITY }),
            action: "states:CreateActivity",
            resource: |fixtures| fixtures.minted_activity.clone(),
            points_at_its_detail: false,
        },
    ]
}

/// The state machine the rows address, created as the account's own credential — which no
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

/// The activity the rows address, carrying the tag their tag conditions are written over.
async fn tagged_activity(emulator: &Emulator, name: &str) -> String {
    let (status, created) = emulator
        .call_as(
            ACCOUNT_KEY,
            "CreateActivity",
            &json!({
                "name": name,
                "tags": [{ "key": TAG_KEY, "value": CARRIED_TAG }],
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {name:?}: expected the fixture activity to be created, got {status} with {created:?}"
    );
    string(&created, "activityArn")
}

/// The fixtures the rows are built from.
async fn fixtures(emulator: &Emulator) -> Fixtures {
    Fixtures {
        machine: machine(emulator, "scope-line-machine").await,
        other_machine: format!("arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:scope-line-other"),
        activity: tagged_activity(emulator, "scope-line-activity").await,
        other_activity: format!("arn:aws:states:{REGION}:{ACCOUNT}:activity:scope-line-other"),
        minted_machine: format!(
            "arn:aws:states:{REGION}:{ACCOUNT}:stateMachine:{MINTED_MACHINE}"
        ),
        minted_activity: format!("arn:aws:states:{REGION}:{ACCOUNT}:activity:{MINTED_ACTIVITY}"),
    }
}

/// RULE: a refusal closes with the pointer at its decision's authorization detail only where
/// the decision turned on which RESOURCES a grant spelling the action names — so a grant that
/// is ABOUT the request and was withheld by a `Condition` over the request's own values, and a
/// decision taken on the ARN the call itself would mint, are answered the sentence and nothing
/// after it, whichever action was asked for, by whichever operation and on whichever resource.
#[tokio::test]
async fn only_a_decision_about_a_held_resource_a_grant_does_not_name_points_at_its_detail() {
    let emulator = Emulator::new();
    let fixtures = fixtures(&emulator).await;
    let role_name = "scope-line-runner";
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
            &no_grant(row.action),
        );
        let stated = message(&answer);
        if row.points_at_its_detail {
            assert_refusal_pointing_at_its_detail(case, &stated, &sentence);
        } else {
            assert_refusal(case, &stated, &sentence);
        }
    }

    // And nothing the refused creates asked for was created: a refusal of a call decided
    // against an ARN it would have minted leaves the account without that resource.
    for (case, operation, request, member) in [
        (
            "the refused state machine",
            "DescribeStateMachine",
            json!({ "stateMachineArn": fixtures.minted_machine }),
            "stateMachineArn",
        ),
        (
            "the refused activity",
            "DescribeActivity",
            json!({ "activityArn": fixtures.minted_activity }),
            "activityArn",
        ),
    ] {
        let (status, answer) = emulator.call_as(ACCOUNT_KEY, operation, &request).await;
        assert_ne!(
            status, 200,
            "case {case:?}: expected the account to hold no {member} of the refused create, got \
             {status} with {answer:?}"
        );
    }
}
