// SPDX-License-Identifier: CC0-1.0

//! What an update that REPLACES an `AWS::StepFunctions::StateMachine` reports, and what
//! becomes of the machine it replaced — asserted through AWS Step Functions' own API.
//!
//! RULE under test: **an update that asks a resource for a value one of its create-only
//! properties cannot take REPLACES that resource inside the update, so every event the stack
//! records for the logical id belongs to the UPDATE family — `UPDATE_IN_PROGRESS` announcing
//! that a new physical resource is being created, `UPDATE_IN_PROGRESS` reporting that create
//! initiated, then `UPDATE_COMPLETE` carrying the NEW physical id — and what becomes of the
//! OLD physical resource in the update's cleanup phase is that resource's own
//! `UpdateReplacePolicy`: `Retain` asks nothing of the owning service and records one
//! `DELETE_SKIPPED` against the old physical id, while any other value takes the old resource
//! down and records `DELETE_IN_PROGRESS` then `DELETE_COMPLETE` against it.**
//!
//! That rule belongs to the update engine rather than to one resource type, and this suite
//! pins it on a type whose replacement a client notices hardest: a state machine, whose
//! re-creation under another name and ARN is exactly what the announcing event and its reason
//! warn about, and whose retained old instance is what a caller holding its ARN goes on
//! starting — with the executions it already ran still on its record. Where the engine
//! reported a replacement as a bare create followed by a delete, a client following
//! `DescribeStackEvents` could tell neither that a replacement happened nor which machine it
//! replaced, and a machine declared `UpdateReplacePolicy: Retain` — whose whole point is to
//! outlive the replacement, executions and all — would be destroyed.
//!
//! The rows differ along what the rule generalises over: the `UpdateReplacePolicy` the
//! declaration carries (absent, and each of the three values the attribute takes, which
//! `state::deletion_policy` carries with the sentence each is published under) and WHICH
//! create-only property the second revision states differently — the machine's
//! `StateMachineName`, and its `StateMachineType`, which is "fixed at creation" and which
//! `UpdateStateMachine` carries no member for. `replacement_update_retention.rs` and
//! `replaced_function_retention.rs` are the same rule over four more types in three more
//! owning services.
//!
//! Every assertion is a client's: the stack is read through `DescribeStackEvents` and
//! `DescribeStackResources`, and each machine through Step Functions' `DescribeStateMachine`,
//! `ListExecutions`, `DescribeExecution` and `StartExecution` — so a machine reported as
//! retained is one that service really still holds, still carrying the workflow the revision
//! that created it declared and the execution it ran before the update.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::{
    deletion_policy, resource_status, status, RESOURCE_CREATION_INITIATED,
    RESOURCE_REPLACEMENT_IN_PROGRESS,
};

use crate::harness::{call, create_stack, member, router, settled_stack_status, xml_text, REGION};
use crate::replacement_update_retention::{recorded_resources, replacement_events, Event};
use crate::step_functions_state_machine_replacement::sfn_json;

/// The logical id every revision below declares its state machine under.
const LOGICAL_ID: &str = "Workflow";

/// The role every revision declares the machine runs its executions as: `RoleArn` is the one
/// property this type publishes "Required: Yes" beside the definition.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/StepFunctionsRole";

/// The workflow the CREATE declares, which a RETAINED machine must still carry after the
/// update that replaced it.
const FIRST_DEFINITION: &str =
    r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","End":true}}}"#;

/// The workflow the replacing revision declares instead, which only the machine that
/// revision created may carry.
const REVISED_DEFINITION: &str =
    r#"{"StartAt":"Done","States":{"Done":{"Type":"Pass","Result":{"revised":true},"End":true}}}"#;

/// The status `DescribeStateMachine` reports a usable state machine in (`StateMachineStatus`:
/// ACTIVE | DELETING).
const ACTIVE: &str = "ACTIVE";

/// The name of the execution started against the machine BEFORE the update, which is the
/// history a retained machine keeps, and the name of the one started against it afterwards,
/// which is what says it is still startable.
const EXECUTION_BEFORE: &str = "ran-before-the-replacement";
const EXECUTION_AFTER: &str = "ran-after-the-replacement";

/// Which create-only property the second revision states differently, forcing the
/// replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    /// `StateMachineName`: the name the machine's ARN is built from, which
    /// `UpdateStateMachine` carries no member for.
    Name,
    /// `StateMachineType`: "determines whether a Standard or Express state machine is
    /// created", so it is fixed when the machine is made.
    Type,
}

/// One revision's template.
///
/// `name` is the `StateMachineName` the revision states, or `None` for a declaration that
/// states none — CloudFormation then generates the name, which is the form a `Trigger::Type`
/// row takes so that the replacement is free to be created under a name of its own.
fn template(
    name: Option<&str>,
    machine_type: &str,
    definition: &str,
    policy: Option<&str>,
) -> String {
    let mut properties = Map::new();
    properties.insert(
        "DefinitionString".to_string(),
        Value::String(definition.to_string()),
    );
    properties.insert("RoleArn".to_string(), Value::String(ROLE_ARN.to_string()));
    properties.insert(
        "StateMachineType".to_string(),
        Value::String(machine_type.to_string()),
    );
    if let Some(name) = name {
        properties.insert(
            "StateMachineName".to_string(),
            Value::String(name.to_string()),
        );
    }
    let mut declaration = json!({
        "Type": "AWS::StepFunctions::StateMachine",
        "Properties": Value::Object(properties),
    });
    if let (Some(policy), Some(members)) = (policy, declaration.as_object_mut()) {
        members.insert(
            "UpdateReplacePolicy".to_string(),
            Value::String(policy.to_string()),
        );
    }
    json!({"Resources": {LOGICAL_ID: declaration}}).to_string()
}

/// The physical id the stack publishes for its state machine, which for this type is the
/// machine's ARN ("Ref returns the ARN of the state machine").
async fn published_arn(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let recorded = recorded_resources(case, router, stack).await;
    let under_the_logical_id: Vec<&(String, String)> = recorded
        .iter()
        .filter(|(logical, _)| logical == LOGICAL_ID)
        .collect();
    assert_eq!(
        under_the_logical_id.len(),
        1,
        "case {case:?}: expected exactly one record under {LOGICAL_ID:?}, got {recorded:?}"
    );
    let arn = under_the_logical_id[0].1.clone();
    assert!(
        !arn.is_empty(),
        "case {case:?}: expected the stack to publish the machine's ARN, got {recorded:?}"
    );
    arn
}

/// What `DescribeStateMachine` answers for `arn`, or `None` where Step Functions holds no
/// such machine.
async fn described(router: &MultiServiceRouter, arn: &str) -> Option<Value> {
    let (code, document) = sfn_json(
        router,
        "DescribeStateMachine",
        &json!({"stateMachineArn": arn}),
    )
    .await;
    (code == 200).then_some(document)
}

/// Assert Step Functions holds `arn` as a usable machine carrying `machine_type` and
/// `definition`.
async fn holds_as_declared(
    case: &str,
    router: &MultiServiceRouter,
    arn: &str,
    machine_type: &str,
    definition: &str,
) {
    let held = described(router, arn).await.unwrap_or_else(|| {
        panic!("case {case:?}: expected Step Functions to hold the machine {arn:?}")
    });
    assert_eq!(
        (
            held.get("status").and_then(Value::as_str),
            held.get("type").and_then(Value::as_str),
            held.get("definition").and_then(Value::as_str),
        ),
        (Some(ACTIVE), Some(machine_type), Some(definition)),
        "case {case:?}: expected {arn:?} to be {ACTIVE} and carry the declared \
         {machine_type}/{definition}, got {held}"
    );
}

/// How long a read waits for the owning service's own removal to go through: generous,
/// because what the loop waits for is the ANSWER CHANGING and never a span of this suite's.
const REMOVAL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

/// How long one read pauses before looking again.
const REMOVAL_POLL_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// Wait until Step Functions no longer holds `arn` as a usable machine: the record is gone,
/// or it reports the `DELETING` status "this is an asynchronous operation; it sets the state
/// machine's status to DELETING and begins the deletion process" leaves it in.
///
/// A deletion that has BEGUN is what the stack's own work amounts to, so either answer says
/// the machine was taken down; which of them a read sees is the owning service's own span.
async fn taken_down(case: &str, router: &MultiServiceRouter, arn: &str) {
    let deadline = std::time::Instant::now() + REMOVAL_DEADLINE;
    loop {
        let held = described(router, arn).await;
        let reported = held
            .as_ref()
            .and_then(|machine| machine.get("status"))
            .and_then(Value::as_str);
        if reported != Some(ACTIVE) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected {arn:?} to be taken down, Step Functions still answers \
             {held:?}"
        );
        tokio::time::sleep(REMOVAL_POLL_PAUSE).await;
    }
}

/// Start an execution named `name` against `arn` and answer its `executionArn`.
async fn start_execution(case: &str, router: &MultiServiceRouter, arn: &str, name: &str) -> String {
    let (code, document) = sfn_json(
        router,
        "StartExecution",
        &json!({"stateMachineArn": arn, "name": name}),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected StartExecution({arn:?}, {name:?}) to answer 200, got {code} \
         {document}"
    );
    document
        .get("executionArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected StartExecution to report an executionArn, got {document}")
        })
        .to_string()
}

/// The names of the executions `ListExecutions` reports for `arn`.
async fn execution_names(case: &str, router: &MultiServiceRouter, arn: &str) -> Vec<String> {
    let (code, document) = sfn_json(router, "ListExecutions", &json!({"stateMachineArn": arn})).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected ListExecutions({arn:?}) to answer 200, got {code} {document}"
    );
    document
        .get("executions")
        .and_then(Value::as_array)
        .map(|executions| {
            executions
                .iter()
                .filter_map(|execution| execution.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// One row: the `UpdateReplacePolicy` the declaration carries, the create-only property the
/// second revision states differently, and — for a row that renames the machine — the two
/// names the revisions ask for.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all.
    policy: Option<&'static str>,
    trigger: Trigger,
    /// Whether the OLD machine must survive the replacement — true exactly for `Retain`.
    retains_the_old: bool,
}

/// The rows: every value `UpdateReplacePolicy` takes and a declaration stating none, over the
/// renaming trigger, plus the type-changing trigger under the two policies whose outcomes
/// differ.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a machine renamed under UpdateReplacePolicy Retain",
            stack: "replaced-machine-retain",
            policy: Some(deletion_policy::RETAIN),
            trigger: Trigger::Name,
            retains_the_old: true,
        },
        Row {
            case: "a machine renamed with no UpdateReplacePolicy declared",
            stack: "replaced-machine-default",
            policy: None,
            trigger: Trigger::Name,
            retains_the_old: false,
        },
        Row {
            case: "a machine renamed under UpdateReplacePolicy Delete",
            stack: "replaced-machine-delete",
            policy: Some(deletion_policy::DELETE),
            trigger: Trigger::Name,
            retains_the_old: false,
        },
        Row {
            // "For resources that support snapshots, CloudFormation creates a snapshot for
            // the resource before deleting it" — Step Functions takes no snapshot of a state
            // machine, so there is none to take and the old machine is deleted.
            case: "a machine renamed under UpdateReplacePolicy Snapshot, a type its service \
                   takes no snapshot of",
            stack: "replaced-machine-snapshot",
            policy: Some(deletion_policy::SNAPSHOT),
            trigger: Trigger::Name,
            retains_the_old: false,
        },
        Row {
            case: "a machine whose workflow type changes under UpdateReplacePolicy Retain",
            stack: "retyped-machine-retain",
            policy: Some(deletion_policy::RETAIN),
            trigger: Trigger::Type,
            retains_the_old: true,
        },
        Row {
            case: "a machine whose workflow type changes under UpdateReplacePolicy Delete",
            stack: "retyped-machine-delete",
            policy: Some(deletion_policy::DELETE),
            trigger: Trigger::Type,
            retains_the_old: false,
        },
    ]
}

/// RULE: see the module header — a replaced state machine is announced as the update's own,
/// and the fate of the machine it replaced is that declaration's `UpdateReplacePolicy`.
#[tokio::test]
async fn a_replaced_state_machine_is_announced_and_its_update_replace_policy_honoured() {
    for row in rows() {
        let Row {
            case,
            stack,
            policy,
            trigger,
            retains_the_old,
        } = row;
        let router = router();

        // What each revision declares: a row that renames the machine states both names, and
        // one that re-types it states none, so each revision's name is CloudFormation's to
        // generate. The workflow changes in the same revision either way, so the machine the
        // update leaves behind says which revision created it.
        let (first_name, second_name) = match trigger {
            Trigger::Name => (
                Some(format!("{stack}-one")),
                Some(format!("{stack}-two")),
            ),
            Trigger::Type => (None, None),
        };
        let (created_type, revised_type) = match trigger {
            Trigger::Name => ("STANDARD", "STANDARD"),
            Trigger::Type => ("STANDARD", "EXPRESS"),
        };

        // The revision that CREATES the machine.
        let (code, body) = create_stack(
            &router,
            stack,
            &template(
                first_name.as_deref(),
                created_type,
                FIRST_DEFINITION,
                policy,
            ),
            &[],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the create must be accepted, got {code} {body}"
        );
        // A DELETED stack is no longer reported under its NAME, so the read that waits out
        // the deletion below addresses it by the id the create minted.
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            !stack_id.is_empty(),
            "case {case:?}: expected CreateStack to report a StackId, got {body}"
        );
        let created = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            created,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {created:?}"
        );
        let before = published_arn(case, &router, stack).await;
        holds_as_declared(case, &router, &before, created_type, FIRST_DEFINITION).await;

        // ...and an execution against it, which is the history a retained machine keeps.
        let execution = start_execution(case, &router, &before, EXECUTION_BEFORE).await;
        assert_eq!(
            execution_names(case, &router, &before).await,
            vec![EXECUTION_BEFORE.to_string()],
            "case {case:?}: expected Step Functions to record the execution started against \
             {before:?}"
        );

        // ...and the revision that states a create-only property differently, which is a
        // value the machine that exists cannot take: the update REPLACES it.
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member(
                    "TemplateBody",
                    &template(
                        second_name.as_deref(),
                        revised_type,
                        REVISED_DEFINITION,
                        policy,
                    ),
                ),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the update must be accepted, got {code} {body}"
        );
        let updated = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            updated,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the replacing update to complete, got {updated:?}"
        );
        let after = published_arn(case, &router, stack).await;
        assert_ne!(
            after, before,
            "case {case:?}: expected the update to publish the replacement's own ARN"
        );

        // The replacement is reported as the UPDATE's own: announced with the reason that
        // says a new physical resource is being created, initiated, then complete under the
        // NEW physical id — and no event of the replacement belongs to the CREATE family.
        let events = replacement_events(case, &router, stack, LOGICAL_ID).await;
        let announced = vec![
            Event {
                status: resource_status::UPDATE_IN_PROGRESS.to_string(),
                reason: Some(RESOURCE_REPLACEMENT_IN_PROGRESS.to_string()),
                physical_id: Some(String::new()),
            },
            Event {
                status: resource_status::UPDATE_IN_PROGRESS.to_string(),
                reason: Some(RESOURCE_CREATION_INITIATED.to_string()),
                physical_id: Some(after.clone()),
            },
            Event {
                status: resource_status::UPDATE_COMPLETE.to_string(),
                reason: None,
                physical_id: Some(after.clone()),
            },
        ];
        assert_eq!(
            events.get(..announced.len()).unwrap_or_default(),
            announced.as_slice(),
            "case {case:?}: expected the replacement to be announced, initiated and completed \
             as {announced:?}, got {events:?}"
        );

        // What the cleanup phase did with the OLD machine, as the event stream reports it:
        // the statuses the policy owes, in order, and nothing else...
        let cleanup: Vec<Event> = events[announced.len()..].to_vec();
        let owed: Vec<&str> = if retains_the_old {
            vec![resource_status::DELETE_SKIPPED]
        } else {
            vec![
                resource_status::DELETE_IN_PROGRESS,
                resource_status::DELETE_COMPLETE,
            ]
        };
        assert_eq!(
            cleanup
                .iter()
                .map(|event| event.status.as_str())
                .collect::<Vec<&str>>(),
            owed,
            "case {case:?}: expected the cleanup of the replaced machine to report {owed:?} \
             and nothing else, got {cleanup:?}"
        );
        // ...and the event that CONCLUDES it names the OLD machine, carrying no reason:
        // nothing failed, so there is nothing to explain.
        let concluded = cleanup.last().expect("the cleanup reports a conclusion");
        assert_eq!(
            (concluded.physical_id.as_deref(), concluded.reason.as_deref()),
            (Some(before.as_str()), None),
            "case {case:?}: expected {} to name {before:?} with no reason, got {concluded:?}",
            concluded.status
        );

        // ...and as Step Functions answers: the replacement really carries the workflow and
        // the type the update declared.
        holds_as_declared(case, &router, &after, revised_type, REVISED_DEFINITION).await;

        if retains_the_old {
            // The machine the policy retains is left EXACTLY as it was — still usable, still
            // carrying what the revision that created it declared, not re-configured...
            holds_as_declared(case, &router, &before, created_type, FIRST_DEFINITION).await;
            // ...with the execution it ran before the update still on its record...
            let (code, described_execution) = sfn_json(
                &router,
                "DescribeExecution",
                &json!({"executionArn": execution}),
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: expected the retained machine's execution {execution:?} to \
                 still be described, got {code} {described_execution}"
            );
            assert_eq!(
                (
                    described_execution
                        .get("stateMachineArn")
                        .and_then(Value::as_str),
                    described_execution.get("name").and_then(Value::as_str),
                ),
                (Some(before.as_str()), Some(EXECUTION_BEFORE)),
                "case {case:?}: expected the execution to still belong to {before:?}, got \
                 {described_execution}"
            );
            // ...and still startable, which is what a caller pinned to its ARN keeps doing.
            start_execution(case, &router, &before, EXECUTION_AFTER).await;
            let mut listed = execution_names(case, &router, &before).await;
            listed.sort();
            assert_eq!(
                listed,
                vec![EXECUTION_AFTER.to_string(), EXECUTION_BEFORE.to_string()],
                "case {case:?}: expected the retained machine to report both executions"
            );
        } else {
            taken_down(case, &router, &before).await;
        }

        // And a retained machine outlives the stack as well: the stack released it, so the
        // stack's own deletion owes no call about it, while the replacement it still manages
        // is taken down.
        let (code, body) = call(&router, "DeleteStack", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the deletion must be accepted, got {code} {body}"
        );
        let deleted = settled_stack_status(case, &router, REGION, &stack_id).await;
        assert_eq!(
            deleted,
            status::DELETE_COMPLETE,
            "case {case:?}: expected the deletion to complete, got {deleted:?}"
        );
        taken_down(case, &router, &after).await;
        if retains_the_old {
            holds_as_declared(case, &router, &before, created_type, FIRST_DEFINITION).await;
            start_execution(case, &router, &before, "ran-after-the-stack-was-deleted").await;
        } else {
            taken_down(case, &router, &before).await;
        }
    }
}
