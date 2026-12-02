// SPDX-License-Identifier: CC0-1.0

//! What an update that REPLACES an `AWS::Lambda::Function` reports, and what becomes of the
//! function it replaced — asserted through AWS Lambda's own `GetFunction`.
//!
//! RULE under test: **an update that asks a resource for a value one of its create-only
//! properties cannot take REPLACES that resource inside the update, so every event the stack
//! records for the logical id belongs to the UPDATE family — `UPDATE_IN_PROGRESS` announcing
//! that a new physical resource is being created, `UPDATE_IN_PROGRESS` reporting that create
//! initiated, then `UPDATE_COMPLETE` carrying the NEW physical id — and what becomes of the
//! OLD physical resource in the update's cleanup phase is that resource's own
//! `UpdateReplacePolicy`: `Retain` asks nothing of the owning service and records one
//! `DELETE_SKIPPED` against the old physical id, while any other value deletes the old
//! resource and records `DELETE_IN_PROGRESS` then `DELETE_COMPLETE` against it.**
//!
//! That rule is a property of the update engine rather than of one resource type, and this
//! suite pins it on the type whose replacement a client notices hardest: a function that is
//! invoked, whose re-creation under another name and ARN is exactly what the announcing event
//! and its reason warn about, and whose retained old instance is what event sources, aliases
//! and pinned callers keep reaching. Where the engine reported a replacement as a first create
//! a client following `DescribeStackEvents` could not tell the two apart, and a function
//! declared `UpdateReplacePolicy: Retain` — whose whole point is to outlive the replacement —
//! would be destroyed while the event stream reported a successful delete rather than a skip.
//!
//! The rows differ along what the rule generalises over: the `UpdateReplacePolicy` value the
//! declaration carries (absent, and each of the three the attribute takes, `state::deletion_policy`
//! carrying them with the sentence each is published under). `replacement_update_retention.rs`
//! is the same rule over a second and a third resource type in two more owning services; the
//! function's `FunctionName` is only HOW each row here forces the replacement.
//!
//! Every assertion is a client's: the stack is read through `DescribeStackEvents` and
//! `DescribeStackResources`, and each function through AWS Lambda's `GetFunction` — by its
//! name and by its ARN — so a function reported as retained is one AWS Lambda really still
//! holds, still carrying what the revision that created it declared.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::{
    deletion_policy, resource_status, status, RESOURCE_CREATION_INITIATED,
    RESOURCE_REPLACEMENT_IN_PROGRESS,
};

use crate::harness::{call, create_stack, member, router, settled_stack_status, xml_text, REGION};
use crate::replacement_update_retention::{recorded_resources, replacement_events, Event};
use crate::stack_declared_function_identity::{
    get_function, inline_source, trust_policy, MANAGED_POLICY_ARN, STATE_ACTIVE,
};
use crate::stack_lifecycle::{acknowledging_iam, ACCOUNT_ID};

/// The logical ids every revision below declares its two resources under.
const FUNCTION_LOGICAL_ID: &str = "Fn";
const ROLE_LOGICAL_ID: &str = "ExecutionRole";

/// The runtime and handler every revision declares, so the inline source is archived under the
/// one handler file that runtime resolves.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";

/// One revision's template: the execution role, and the function under the physical name
/// `name` carrying `policy` as its `UpdateReplacePolicy` when the row declares one and
/// `description` as the configuration that revision asked for.
fn template(name: &str, policy: Option<&str>, description: &str) -> String {
    let mut resources = Map::new();
    resources.insert(
        ROLE_LOGICAL_ID.to_string(),
        json!({
            "Type": "AWS::IAM::Role",
            "Properties": {
                "AssumeRolePolicyDocument": trust_policy(),
                "ManagedPolicyArns": [MANAGED_POLICY_ARN],
            },
        }),
    );
    let mut declaration = json!({
        "Type": "AWS::Lambda::Function",
        "Properties": {
            "FunctionName": name,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Description": description,
            "Role": {"Fn::GetAtt": [ROLE_LOGICAL_ID, "Arn"]},
            "Code": {"ZipFile": inline_source(RUNTIME)},
        },
    });
    if let (Some(policy), Some(members)) = (policy, declaration.as_object_mut()) {
        members.insert(
            "UpdateReplacePolicy".to_string(),
            Value::String(policy.to_string()),
        );
    }
    resources.insert(FUNCTION_LOGICAL_ID.to_string(), declaration);
    json!({"Resources": Value::Object(resources)}).to_string()
}

/// The function ARN a client builds for `name`, which is the second identifier form
/// `GetFunction` resolves a function by — so a retained function is looked for the way a
/// caller pinned to it would.
fn function_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT_ID}:function:{name}")
}

/// What AWS Lambda reports for the function `name`, read by its name AND by its ARN: the
/// `Description` it holds, or `None` where that service answers that it holds no such
/// function.
///
/// Both identifier forms must agree — a function either is there or is not — so a row that
/// finds them disagreeing fails here rather than silently reading one of them.
async fn held_description(case: &str, router: &MultiServiceRouter, name: &str) -> Option<String> {
    let mut answers: Vec<Option<String>> = Vec::new();
    for identifier in [name.to_string(), function_arn(name)] {
        let (code, body) = get_function(router, &identifier).await;
        match code {
            200 => {
                let configuration = body.get("Configuration").cloned().unwrap_or(Value::Null);
                assert_eq!(
                    configuration
                        .get("FunctionName")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    Some(name.to_string()),
                    "case {case:?}: GetFunction({identifier:?}) must report the function \
                     {name:?}, got {configuration}"
                );
                assert_eq!(
                    configuration.get("State").and_then(Value::as_str),
                    Some(STATE_ACTIVE),
                    "case {case:?}: GetFunction({identifier:?}) must report {name:?} out of its \
                     provisioning window, got {configuration}"
                );
                answers.push(Some(
                    configuration
                        .get("Description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ));
            }
            404 => answers.push(None),
            other => panic!(
                "case {case:?}: GetFunction({identifier:?}) must answer 200 for a function AWS \
                 Lambda holds and 404 for one it does not, got {other}: {body}"
            ),
        }
    }
    assert_eq!(
        answers[0], answers[1],
        "case {case:?}: GetFunction must answer the same for {name:?} by name and by ARN, got \
         {answers:?}"
    );
    answers.into_iter().next().flatten()
}

/// One row: the `UpdateReplacePolicy` the function's declaration carries, and the two
/// `FunctionName`s the two revisions ask for.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all.
    policy: Option<&'static str>,
    first: &'static str,
    second: &'static str,
    /// Whether the OLD function must survive the replacement — true exactly for `Retain`.
    retains_the_old: bool,
}

/// The rows: every value `UpdateReplacePolicy` takes, plus a declaration stating none.
///
/// The policy values are `Delete`, `Retain` and `Snapshot`, as `state::deletion_policy` carries
/// them; a declaration stating none gets `Delete`.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a function replaced under UpdateReplacePolicy Retain",
            stack: "replaced-function-retain",
            policy: Some(deletion_policy::RETAIN),
            first: "replaced-function-retain-one",
            second: "replaced-function-retain-two",
            retains_the_old: true,
        },
        Row {
            case: "a function replaced with no UpdateReplacePolicy declared",
            stack: "replaced-function-default",
            policy: None,
            first: "replaced-function-default-one",
            second: "replaced-function-default-two",
            retains_the_old: false,
        },
        Row {
            case: "a function replaced under UpdateReplacePolicy Delete",
            stack: "replaced-function-delete",
            policy: Some(deletion_policy::DELETE),
            first: "replaced-function-delete-one",
            second: "replaced-function-delete-two",
            retains_the_old: false,
        },
        Row {
            // "For resources that support snapshots, CloudFormation creates a snapshot for the
            // resource before deleting it" — AWS Lambda takes no snapshot of a function, so
            // there is none to take and the old function is deleted.
            case: "a function replaced under UpdateReplacePolicy Snapshot, a type its service \
                   takes no snapshot of",
            stack: "replaced-function-snapshot",
            policy: Some(deletion_policy::SNAPSHOT),
            first: "replaced-function-snapshot-one",
            second: "replaced-function-snapshot-two",
            retains_the_old: false,
        },
    ]
}

/// The `Description` each revision declares, so the function AWS Lambda holds after the update
/// says WHICH revision created it: a retained function must still carry the first one.
const FIRST_DESCRIPTION: &str = "the function the create declared";
const SECOND_DESCRIPTION: &str = "the function the replacing update declared";

/// RULE: see the module header — a replaced function is announced as the update's own, and the
/// fate of the function it replaced is that declaration's `UpdateReplacePolicy`.
#[tokio::test]
async fn a_replaced_function_is_announced_and_its_update_replace_policy_honoured() {
    for row in rows() {
        let Row {
            case,
            stack,
            policy,
            first,
            second,
            retains_the_old,
        } = row;
        let router = router();

        // The revision that CREATES the function, under the first name.
        let (code, body) = create_stack(
            &router,
            stack,
            &template(first, policy, FIRST_DESCRIPTION),
            &acknowledging_iam(&[]),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the create must be accepted, got {code} {body}"
        );
        // A DELETED stack is no longer reported under its NAME, so the read that waits out the
        // deletion below addresses it by the id the create minted.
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
        assert_eq!(
            held_description(case, &router, first).await.as_deref(),
            Some(FIRST_DESCRIPTION),
            "case {case:?}: expected AWS Lambda to hold {first:?} as the create declared it"
        );

        // ...and the revision that asks for another `FunctionName`, which is a value the
        // function that exists cannot take: the update REPLACES it.
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member(
                    "TemplateBody",
                    &template(second, policy, SECOND_DESCRIPTION),
                ),
                member("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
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

        // The replacement is reported as the UPDATE's own: announced with the reason that says
        // a new physical resource is being created, initiated, then complete under the NEW
        // physical id — and no event of the replacement belongs to the CREATE family.
        let events = replacement_events(case, &router, stack, FUNCTION_LOGICAL_ID).await;
        let announced = vec![
            Event {
                status: resource_status::UPDATE_IN_PROGRESS.to_string(),
                reason: Some(RESOURCE_REPLACEMENT_IN_PROGRESS.to_string()),
                physical_id: Some(String::new()),
            },
            Event {
                status: resource_status::UPDATE_IN_PROGRESS.to_string(),
                reason: Some(RESOURCE_CREATION_INITIATED.to_string()),
                physical_id: Some(second.to_string()),
            },
            Event {
                status: resource_status::UPDATE_COMPLETE.to_string(),
                reason: None,
                physical_id: Some(second.to_string()),
            },
        ];
        assert_eq!(
            events.get(..announced.len()).unwrap_or_default(),
            announced.as_slice(),
            "case {case:?}: expected the replacement to be announced, initiated and completed \
             as {announced:?}, got {events:?}"
        );

        // What the cleanup phase did with the OLD function, as the event stream reports it: the
        // statuses the policy owes, in order, and nothing else...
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
            "case {case:?}: expected the cleanup of the replaced function to report {owed:?} \
             and nothing else, got {cleanup:?}"
        );
        // ...and the event that CONCLUDES it names the OLD function, carrying no reason:
        // nothing failed, so there is nothing to explain.
        let concluded = cleanup.last().expect("the cleanup reports a conclusion");
        assert_eq!(
            (concluded.physical_id.as_deref(), concluded.reason.as_deref()),
            (Some(first), None),
            "case {case:?}: expected {} to name {first:?} with no reason, got {concluded:?}",
            concluded.status
        );

        // ...and as AWS Lambda answers: the replacement is there with the configuration the
        // update declared, and the function it replaced survived exactly where the policy
        // retains it, still carrying what the CREATE declared — a retained resource is left
        // alone, not re-configured.
        assert_eq!(
            held_description(case, &router, second).await.as_deref(),
            Some(SECOND_DESCRIPTION),
            "case {case:?}: expected AWS Lambda to hold the replacement {second:?} as the \
             update declared it"
        );
        let old = held_description(case, &router, first).await;
        assert_eq!(
            old.as_deref(),
            retains_the_old.then_some(FIRST_DESCRIPTION),
            "case {case:?}: expected {first:?} to {} the update's cleanup, got {old:?}",
            if retains_the_old {
                "outlive"
            } else {
                "be deleted by"
            }
        );

        // The stack records exactly one resource under the logical id, and it is the
        // replacement: the record of the function it replaced is gone either way.
        let recorded = recorded_resources(case, &router, stack).await;
        let under_the_logical_id: Vec<&(String, String)> = recorded
            .iter()
            .filter(|(logical, _)| logical == FUNCTION_LOGICAL_ID)
            .collect();
        assert_eq!(
            under_the_logical_id.len(),
            1,
            "case {case:?}: expected exactly one record under {FUNCTION_LOGICAL_ID:?}, got \
             {recorded:?}"
        );
        assert_eq!(
            under_the_logical_id[0].1, second,
            "case {case:?}: expected the record to name the replacement, got {:?}",
            under_the_logical_id[0].1
        );

        // And a retained function outlives the stack as well: the stack released it, so the
        // stack's own deletion owes no call about it, while the replacement it still manages
        // is deleted.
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
        assert_eq!(
            held_description(case, &router, second).await,
            None,
            "case {case:?}: expected the stack's own deletion to delete {second:?}"
        );
        let old = held_description(case, &router, first).await;
        assert_eq!(
            old.as_deref(),
            retains_the_old.then_some(FIRST_DESCRIPTION),
            "case {case:?}: expected {first:?} to {} the stack's deletion, got {old:?}",
            if retains_the_old {
                "outlive"
            } else {
                "have been gone before"
            }
        );
    }
}
