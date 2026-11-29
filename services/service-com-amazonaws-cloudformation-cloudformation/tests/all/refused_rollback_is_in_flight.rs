// SPDX-License-Identifier: CC0-1.0

//! WHEN a rollback an owning service refused is REPORTED, and how a resumption that skips the
//! resource it refused gets the stack out of it — end to end over the awsQuery wire.
//!
//! RULE: a rollback is an operation of its own, in flight from the call that opened it until
//! the clock makes its conclusion due, whichever way that conclusion went. So a `RollbackStack`
//! — and a `ContinueUpdateRollback` resuming one — whose revert the service that owns a
//! resource REFUSES answers while the stack is still `UPDATE_ROLLBACK_IN_PROGRESS`, and the
//! refused resource's own `UPDATE_FAILED` event and the stack's terminal
//! `UPDATE_ROLLBACK_FAILED` are reported over that span: a client that starts watching the
//! stack after the call sees the failure rather than a rollback that was over before it was
//! answered. Resumed with that resource skipped — `ResourcesToSkip` naming it, or
//! `ForceRollback` standing for every resource in `UPDATE_FAILED` — the resource takes
//! `UPDATE_COMPLETE` carrying `Resource skipped during UpdateRollback`, the rest of the
//! rollback is carried out (what the failed update ADDED is deleted in the service that owns
//! it) and the stack reaches `UPDATE_ROLLBACK_COMPLETE`.
//!
//! Why it matters: a stack whose resource was changed outside CloudFormation can only be
//! recovered through that skip, and every client drives it by WATCHING the stack — `cdk
//! rollback` reads the events the rollback records after its call and reports the rollback as
//! successful when it sees none, so a failure reported inside the call is a failure no caller
//! observes and the documented escape hatch is never reached.
//!
//! The rows differ along what the rule generalises over: the two spellings of what to skip
//! (`ResourcesToSkip` naming the resource, and `ForceRollback` for every resource that
//! entered `UPDATE_FAILED` because a rollback failed). Three crates have to agree for the
//! rule to hold — CloudFormation drives the rollback, IAM refuses to put back a role that is
//! gone, and Systems Manager answers for the parameter the failed update added — so what the
//! case asserts is read back through those services' own wires.
//!
//! Every wait here is on the CONDITION the case needs (a stack status that is no longer an
//! operation in flight), and nothing asserts on elapsed time.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    acknowledging_iam, call, create_stack, iam, member, router, xml_text,
};
use crate::update_rollback_recovery::{parameter_value, settled_status_of, status_of};

/// The sentence CloudFormation records on the `UPDATE_COMPLETE` event of a resource a
/// resumed rollback SKIPPED — spelled out here rather than read from the emulator's own
/// constant, so the suite pins AWS's wording. Entirely fixed text: which resource it is
/// about is the event's own `LogicalResourceId`.
const RESOURCE_SKIPPED: &str = "Resource skipped during UpdateRollback";

/// The logical ids the templates below declare.
const ROLE: &str = "TheRole";
const ADDED: &str = "Added";
const BROKEN: &str = "Broken";

/// The trust policy the role carries: IAM's own `CreateRole` requires the document, and the
/// principal is immaterial to the rule under test.
fn trust_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "ec2.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
}

/// The template the stack is created with: one role, whose `Description` the update then
/// changes — an in-place change IAM serves, and refuses once the role is gone.
fn created(role_name: &str) -> String {
    json!({
        "Resources": {
            ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": role_name,
                    "AssumeRolePolicyDocument": trust_policy(),
                    "Description": "before",
                },
            },
        },
    })
    .to_string()
}

/// The revision the update submits: the role's `Description` re-valued, a parameter ADDED,
/// and behind it a resource Amazon SNS refuses — a FIFO topic whose name does not carry the
/// suffix that service requires — so the update changes the role and adds the parameter and
/// is then failed by the service that owns the last resource.
fn updated(role_name: &str, parameter_name: &str, topic_name: &str) -> String {
    json!({
        "Resources": {
            ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": role_name,
                    "AssumeRolePolicyDocument": trust_policy(),
                    "Description": "after",
                },
            },
            ADDED: {
                "Type": "AWS::SSM::Parameter",
                "Properties": {"Name": parameter_name, "Type": "String", "Value": "added"},
            },
            BROKEN: {
                "Type": "AWS::SNS::Topic",
                "DependsOn": [ADDED, ROLE],
                "Properties": {"TopicName": topic_name, "FifoTopic": true},
            },
        },
    })
    .to_string()
}

/// The `ResourceStatus` the stack reports for one of its resources, with the reason beside
/// it: `DescribeStackResources` answers both, which is what says what became of a resource a
/// rollback refused or skipped.
async fn resource_record(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> (String, Option<String>) {
    let (code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical_id),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStackResource({logical_id}) to answer 200, got {code} \
         {body}"
    );
    (
        xml_text(&body, "ResourceStatus").unwrap_or_default(),
        xml_text(&body, "ResourceStatusReason"),
    )
}

/// The newest `ResourceStatus` the stack's event stream carries for one logical id, which is
/// what the walk last did to it.
async fn newest_event_status(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: expected DescribeStackEvents to answer 200, got {code} {body}"
    );
    crate::harness::xml_blocks(&body, "member")
        .iter()
        .find(|event| xml_text(event, "LogicalResourceId").as_deref() == Some(logical_id))
        .and_then(|event| xml_text(event, "ResourceStatus"))
        .unwrap_or_default()
}

/// One row: how the resumption spells what to skip.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The members the resuming `ContinueUpdateRollback` carries beyond `StackName`.
    skipping: &'static [(&'static str, &'static str)],
}

/// The two spellings the documentation gives the same skip: naming the resource, and
/// `ForceRollback` standing for "every resource currently in the UPDATE_FAILED state […]
/// instead of listing each resource individually in ResourcesToSkip".
const ROWS: &[Row] = &[
    Row {
        case: "ResourcesToSkip names the resource",
        stack: "refused-rollback-named",
        skipping: &[("ResourcesToSkip.member.1", ROLE)],
    },
    Row {
        case: "ForceRollback stands for every resource whose rollback failed",
        stack: "refused-rollback-forced",
        skipping: &[("ForceRollback", "true")],
    },
];

#[tokio::test]
async fn a_refused_rollback_is_in_flight_until_its_conclusion_is_due_and_is_resumed_by_skipping() {
    for row in ROWS {
        let case = row.case;
        let stack = row.stack;
        // A router — and so a stack, a role and a parameter — of its own per row.
        let router = router();
        let role_name = format!("{stack}-role");
        let parameter_name = format!("/{stack}/added");
        let topic_name = format!("{stack}-fifo");

        let (code, body) =
            create_stack(&router, stack, &created(&role_name), &acknowledging_iam(&[])).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected CreateStack to be accepted, got {code} {body}"
        );
        let settled = settled_status_of(&router, stack).await;
        assert_eq!(
            settled,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the stack to be created, got {settled:?}"
        );

        // The update changes the role and adds the parameter, and the service that owns its
        // last resource refuses it. `DisableRollback` keeps that failed state, which is the
        // state an explicit `RollbackStack` is made from.
        let mut members = vec![
            member("StackName", stack),
            member(
                "TemplateBody",
                &updated(&role_name, &parameter_name, &topic_name),
            ),
            member("DisableRollback", "true"),
        ];
        members.extend(acknowledging_iam(&[]));
        let (code, body) = call(&router, "UpdateStack", &members).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected UpdateStack to be accepted, got {code} {body}"
        );
        let settled = settled_status_of(&router, stack).await;
        assert_eq!(
            settled,
            status::UPDATE_FAILED,
            "case {case:?}: expected the kept failure to rest in UPDATE_FAILED, got {settled:?}"
        );
        assert_eq!(
            parameter_value(&router, &parameter_name).await.as_deref(),
            Some("added"),
            "case {case:?}: expected the failed update to have added the parameter"
        );

        // The role is deleted OUTSIDE CloudFormation, so IAM will refuse to put it back.
        let (code, body) = iam(&router, "DeleteRole", &[("RoleName", &role_name)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the role to be deleted outside CloudFormation, got {code} \
             {body}"
        );

        // The rollback is ASKED for, and the call answers while it is in flight: the stack
        // reports the rollback's own in-progress status, not a conclusion.
        let (code, body) = call(&router, "RollbackStack", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected RollbackStack to be accepted, got {code} {body}"
        );
        let in_flight = status_of(&router, stack).await;
        assert_eq!(
            in_flight,
            status::UPDATE_ROLLBACK_IN_PROGRESS,
            "case {case:?}: expected the stack to report the rollback in flight when the call \
             answered, got {in_flight:?}"
        );

        // ...and the conclusion the clock then makes due is the failed one, with IAM's own
        // refusal on the resource it could not put back.
        let settled = settled_status_of(&router, stack).await;
        assert_eq!(
            settled,
            status::UPDATE_ROLLBACK_FAILED,
            "case {case:?}: expected the refused rollback to settle UPDATE_ROLLBACK_FAILED, \
             got {settled:?}"
        );
        let (refused, reason) = resource_record(&router, case, stack, ROLE).await;
        assert_eq!(
            refused,
            resource_status::UPDATE_FAILED,
            "case {case:?}: expected the resource the rollback could not put back to report \
             UPDATE_FAILED, got {refused:?}"
        );
        assert!(
            reason.as_deref().is_some_and(|reason| !reason.is_empty()),
            "case {case:?}: expected that resource to carry the owning service's own refusal, \
             got {reason:?}"
        );
        assert_eq!(
            newest_event_status(&router, case, stack, ROLE).await,
            resource_status::UPDATE_FAILED,
            "case {case:?}: expected the refused revert to be reported on the resource's own \
             event, got the stream's newest record for it"
        );

        // Resumed with that resource skipped, the resumption is in flight when its own call
        // answers too...
        let mut resuming = vec![member("StackName", stack)];
        resuming.extend(row.skipping.iter().map(|(key, value)| member(key, value)));
        let (code, body) = call(&router, "ContinueUpdateRollback", &resuming).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected ContinueUpdateRollback to be accepted, got {code} {body}"
        );
        let in_flight = status_of(&router, stack).await;
        assert_eq!(
            in_flight,
            status::UPDATE_ROLLBACK_IN_PROGRESS,
            "case {case:?}: expected the resumption to be in flight when its call answered, \
             got {in_flight:?}"
        );

        // ...and it completes past the resource it skipped, carrying the rest of the
        // rollback out: the parameter the failed update added is deleted in the service that
        // owns it.
        let settled = settled_status_of(&router, stack).await;
        assert_eq!(
            settled,
            status::UPDATE_ROLLBACK_COMPLETE,
            "case {case:?}: expected the skipping resumption to complete the rollback, got \
             {settled:?}"
        );
        let (skipped, reason) = resource_record(&router, case, stack, ROLE).await;
        assert_eq!(
            (skipped.as_str(), reason.as_deref()),
            (
                resource_status::UPDATE_COMPLETE,
                Some(RESOURCE_SKIPPED)
            ),
            "case {case:?}: expected the skipped resource to report UPDATE_COMPLETE carrying \
             the skip sentence, got {skipped:?} with {reason:?}"
        );
        assert_eq!(
            newest_event_status(&router, case, stack, ADDED).await,
            resource_status::DELETE_COMPLETE,
            "case {case:?}: expected the resource the failed update added to be reported \
             deleted"
        );
        assert_eq!(
            parameter_value(&router, &parameter_name).await,
            None,
            "case {case:?}: expected Parameter Store to no longer hold the parameter the \
             failed update added"
        );
        // Nothing re-created the role the skip left alone: a skipped resource is left
        // exactly as the failed update made it.
        let (code, _) = iam(&router, "GetRole", &[("RoleName", &role_name)]).await;
        assert_ne!(
            code, 200,
            "case {case:?}: expected the skipped role to be left absent in IAM"
        );
    }
}
