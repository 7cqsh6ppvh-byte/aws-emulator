// SPDX-License-Identifier: CC0-1.0

//! How a CloudFormation stack UPDATE that has to REPLACE an `AWS::Pipes::Pipe` narrates the
//! replacement, and what becomes of the pipe it replaced.
//!
//! RULE: an update that restates a property the owning service's own update API cannot take
//! REPLACES the resource, and CloudFormation narrates that on the LOGICAL resource as the
//! update's own events — `UPDATE_IN_PROGRESS` carrying "Requested update requires the creation
//! of a new physical resource; hence creating one.", then `UPDATE_IN_PROGRESS` "Resource
//! creation Initiated" and `UPDATE_COMPLETE` on the NEW physical id — never as a first create;
//! and what becomes of the OLD physical resource is that declaration's `UpdateReplacePolicy`,
//! which `Retain` keeps (one `DELETE_SKIPPED` naming the old id, nothing asked of the owning
//! service, the resource left live) while every other value deletes it.
//!
//! Why it matters: a client watching `DescribeStackEvents` for `UPDATE_COMPLETE` on a logical id
//! cannot tell a replacement from a brand-new resource when the events say `CREATE_COMPLETE`,
//! and loses the documented reason that says a replacement happened at all. And a resource
//! declared `UpdateReplacePolicy: Retain` — whose whole point is to outlive the stack's
//! reference to it — being deleted destroys whatever it was holding or still draining.
//!
//! The rows differ along what the rule generalises over: the `UpdateReplacePolicy` the pipe's
//! declaration carries (`Retain`, none at all, `Delete`), WHICH create-only property the
//! revision restates (the pipe's `Name`, its `Source`, or both), and whether an IN-PLACE
//! revision was applied to the pipe first — so the narration is asserted over every value of
//! the attribute, over each property that forces the replacement, and over a resource the stack
//! has already updated once.
//!
//! Four crates have to agree for this to hold — CloudFormation plans the replacement and the
//! cleanup, EventBridge Pipes holds both pipes, Amazon SQS holds the queues, IAM holds the
//! execution role — so the suite lives here rather than in any one of them.
//! `core/router/tests/all/cfn_mutable_only_pipe_update_spares_its_queues.rs` is the IN-PLACE
//! side of the same relation.
//!
//! Every wait here looks again until the condition it needs holds, on a generous deadline;
//! nothing is asserted about elapsed time.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::cfn_pipes_pipe_stabilisation_failure_class::{
    build_router, cloudformation, describe_pipe, pipes_trust_policy, settled_stack,
    CREATE_COMPLETE, PIPE_TYPE, RUNNING,
};
use super::query_wire::{elements, members_of, opt_element, physical_ids_of};

/// The logical id every row declares its pipe under.
const PIPE_LOGICAL_ID: &str = "Pipe";

/// The status a row reads off a stack its update completed; the create's own is the sibling
/// suite's [`CREATE_COMPLETE`].
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The resource statuses a replacement's narration is asserted over.
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";

/// The fixed `ResourceStatusReason` CloudFormation writes on the event that OPENS the creation
/// of a resource an update replaces, and the one it writes once the create has gone to the
/// service that owns the resource.
const REPLACEMENT_OPENS: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";
const CREATION_INITIATED: &str = "Resource creation Initiated";

/// How long a pipe is given to read as the row expects after the update. Well above the span
/// EventBridge Pipes takes to bring a pipe to rest.
const PATIENCE: Duration = Duration::from_secs(60);

/// How often a pipe is looked at again while waiting.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// `TargetParameters.InputTemplate` before and after the update: a mutable member restated
/// beside the create-only ones, so each row also proves the new pipe carries the revision's
/// whole declaration.
const TEMPLATE_BEFORE: &str = "<$.body>";
const TEMPLATE_AFTER: &str = r#"{"moved": <$.body>}"#;

/// The same member for the IN-PLACE revision a row applies BEFORE the replacing one: a change
/// `UpdatePipe` takes, so the pipe keeps its physical resource id.
const TEMPLATE_IN_PLACE: &str = r#"{"passed": <$.body>}"#;

/// Which create-only property of the pipe a row's revision restates. Both are properties
/// `UpdatePipe` takes no member for, so a declaration stating either differently asks for a pipe
/// the one that exists cannot become.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Restated {
    /// The pipe's `Name`, which is also its physical resource id.
    Name,
    /// The pipe's `Source` alone, pointed at the stack's second source queue. The pipe is
    /// declared with NO `Name`, so the name is CloudFormation's own to generate and its
    /// replacement is created under a fresh one — which is what lets the old pipe be kept.
    Source,
    /// Both of them.
    NameAndSource,
}

/// One row: the `UpdateReplacePolicy` the pipe's declaration carries, what the revision
/// restates, and what the stack must report for the old physical resource.
struct Row {
    case: &'static str,
    /// The prefix every name this row declares carries, so two rows never share a resource.
    prefix: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all, which is the
    /// documented default: the old physical resource is deleted.
    policy: Option<&'static str>,
    restated: Restated,
    /// Whether an IN-PLACE revision of the pipe is applied before the replacing one, so the
    /// replacement is narrated for a resource the stack has already updated once.
    in_place_first: bool,
    /// The `DELETE_*` events the logical resource must report for the replacement, in order.
    teardown: &'static [&'static str],
    /// Whether EventBridge Pipes must still hold the pipe the update replaced.
    retained: bool,
}

impl Row {
    fn stack(&self) -> String {
        format!("{}-stack", self.prefix)
    }

    fn source_a(&self) -> String {
        format!("{}-source-a", self.prefix)
    }

    fn source_b(&self) -> String {
        format!("{}-source-b", self.prefix)
    }

    fn target(&self) -> String {
        format!("{}-target", self.prefix)
    }

    /// The `Name` the pipe's declaration states before the update, where the row states one at
    /// all: `None` leaves the name to CloudFormation.
    fn pipe_before(&self) -> Option<String> {
        match self.restated {
            Restated::Source => None,
            Restated::Name | Restated::NameAndSource => Some(format!("{}-pipe-a", self.prefix)),
        }
    }

    /// The `Name` it states after it: the row that restates the `Source` alone states none,
    /// and the one that restates the `Name` states another.
    fn pipe_after(&self) -> Option<String> {
        match self.restated {
            Restated::Source => None,
            Restated::Name | Restated::NameAndSource => Some(format!("{}-pipe-b", self.prefix)),
        }
    }

    /// Which source queue the pipe reads after the update.
    fn source_after(&self) -> &'static str {
        match self.restated {
            Restated::Name => "SourceA",
            Restated::Source | Restated::NameAndSource => "SourceB",
        }
    }

    /// The pipe's declaration, with the resource attribute the row states.
    fn pipe_declaration(&self, name: Option<&str>, source: &str, input_template: &str) -> Value {
        let mut declaration = json!({
            "Type": PIPE_TYPE,
            "Properties": {
                "Source": { "Fn::GetAtt": [source, "Arn"] },
                "Target": { "Fn::GetAtt": ["Target", "Arn"] },
                "RoleArn": { "Fn::GetAtt": ["PipeRole", "Arn"] },
                "SourceParameters": { "SqsQueueParameters": { "BatchSize": 1 } },
                "TargetParameters": { "InputTemplate": input_template },
                "DesiredState": RUNNING,
            },
        });
        if let Some(name) = name {
            declaration["Properties"]
                .as_object_mut()
                .expect("the properties are an object")
                .insert("Name".to_string(), json!(name));
        }
        if let Some(policy) = self.policy {
            declaration
                .as_object_mut()
                .expect("the declaration is an object")
                .insert("UpdateReplacePolicy".to_string(), json!(policy));
        }
        declaration
    }

    /// The template this row deploys: two source queues, a target queue, the role the pipe acts
    /// as, and the pipe reading `source` under `name`.
    fn template(&self, name: Option<&str>, source: &str, input_template: &str) -> String {
        json!({
            "Resources": {
                "SourceA": {
                    "Type": "AWS::SQS::Queue",
                    "Properties": { "QueueName": self.source_a() },
                },
                "SourceB": {
                    "Type": "AWS::SQS::Queue",
                    "Properties": { "QueueName": self.source_b() },
                },
                "Target": {
                    "Type": "AWS::SQS::Queue",
                    "Properties": { "QueueName": self.target() },
                },
                "PipeRole": {
                    "Type": "AWS::IAM::Role",
                    "Properties": {
                        "AssumeRolePolicyDocument": pipes_trust_policy(),
                        "Policies": [{
                            "PolicyName": "move-records",
                            "PolicyDocument": {
                                "Version": "2012-10-17",
                                "Statement": [{
                                    "Effect": "Allow",
                                    "Action": [
                                        "sqs:ReceiveMessage",
                                        "sqs:DeleteMessage",
                                        "sqs:GetQueueAttributes",
                                        "sqs:SendMessage",
                                    ],
                                    "Resource": "*",
                                }],
                            },
                        }],
                    },
                },
                PIPE_LOGICAL_ID: self.pipe_declaration(name, source, input_template),
            },
        })
        .to_string()
    }

    fn template_before(&self) -> String {
        self.template(self.pipe_before().as_deref(), "SourceA", TEMPLATE_BEFORE)
    }

    /// The revision the row applies IN PLACE first, restating one member `UpdatePipe` takes and
    /// nothing else.
    fn template_in_place(&self) -> String {
        self.template(self.pipe_before().as_deref(), "SourceA", TEMPLATE_IN_PLACE)
    }

    fn template_after(&self) -> String {
        self.template(
            self.pipe_after().as_deref(),
            self.source_after(),
            TEMPLATE_AFTER,
        )
    }
}

/// The `DELETE_*` events a replacement reports for the old physical resource: one skipped
/// record under `Retain`, and the delete pair under every other value.
const RETAINED: &[&str] = &[DELETE_SKIPPED];
const DELETED: &[&str] = &[DELETE_IN_PROGRESS, DELETE_COMPLETE];

/// The rows: every value `UpdateReplacePolicy` takes on a pipe whose replacement is forced by
/// each of the two create-only properties of the type.
const ROWS: &[Row] = &[
    Row {
        case: "a pipe renamed and re-sourced under UpdateReplacePolicy Retain",
        prefix: "pipe-repl-retain",
        policy: Some("Retain"),
        restated: Restated::NameAndSource,
        in_place_first: false,
        teardown: RETAINED,
        retained: true,
    },
    Row {
        case: "a pipe updated in place and then renamed and re-sourced under \
               UpdateReplacePolicy Retain",
        prefix: "pipe-repl-twice",
        policy: Some("Retain"),
        restated: Restated::NameAndSource,
        in_place_first: true,
        teardown: RETAINED,
        retained: true,
    },
    Row {
        case: "an unnamed pipe re-sourced alone under UpdateReplacePolicy Retain",
        prefix: "pipe-repl-source",
        policy: Some("Retain"),
        restated: Restated::Source,
        in_place_first: false,
        teardown: RETAINED,
        retained: true,
    },
    Row {
        case: "a pipe renamed with no UpdateReplacePolicy declared",
        prefix: "pipe-repl-default",
        policy: None,
        restated: Restated::Name,
        in_place_first: false,
        teardown: DELETED,
        retained: false,
    },
    Row {
        case: "a pipe renamed and re-sourced under UpdateReplacePolicy Delete",
        prefix: "pipe-repl-delete",
        policy: Some("Delete"),
        restated: Restated::NameAndSource,
        in_place_first: true,
        teardown: DELETED,
        retained: false,
    },
];

/// One event as this suite reads it: the resource it reports, the status it reports, the reason
/// it carries and the physical id it names.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reported {
    event_id: String,
    logical_id: String,
    status: String,
    reason: String,
    physical_id: String,
}

/// Every event `DescribeStackEvents` reports for one stack, oldest first — the operation
/// answers "the most recent events first", so the list is reversed into the order the stack
/// made them. Each member is read INSIDE its own block, so no event takes another's value.
///
/// Bounded by the pages a row's stack can have: a page carries a token only while there are
/// more events.
async fn reported_events(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<Reported> {
    const PAGE_BUDGET: usize = 32;
    let mut events: Vec<Reported> = Vec::new();
    let mut token = String::new();
    for _ in 0..PAGE_BUDGET {
        let mut members: Vec<(&str, &str)> = vec![("StackName", stack)];
        if !token.is_empty() {
            members.push(("NextToken", token.as_str()));
        }
        let (status, page) = cloudformation(router, "DescribeStackEvents", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStackEvents answered {status} {page}"
        );
        let member = |event: &str, name: &str| {
            elements(event, name).first().cloned().unwrap_or_default()
        };
        events.extend(members_of(&page).into_iter().map(|event| Reported {
            event_id: member(event, "EventId"),
            logical_id: member(event, "LogicalResourceId"),
            status: member(event, "ResourceStatus"),
            reason: member(event, "ResourceStatusReason"),
            physical_id: member(event, "PhysicalResourceId"),
        }));
        match opt_element(&page, "NextToken") {
            Some(next) if !next.is_empty() => token = next,
            _ => {
                events.reverse();
                return events;
            }
        }
    }
    panic!("case {case:?}: the stack's events did not end within {PAGE_BUDGET} pages")
}

/// The physical resource id the stack reports for the pipe right now, which is the pipe's name
/// — "Ref returns the pipe name" — whether the declaration stated it or CloudFormation
/// generated it.
async fn pipe_id_of(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (status, resources) =
        cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeStackResources answered {status} {resources}"
    );
    physical_ids_of(&resources)
        .get(PIPE_LOGICAL_ID)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: no {PIPE_LOGICAL_ID} resource in {resources}"))
}

/// The pipe EventBridge Pipes reports under `name` once it rests in `RUNNING`: a replacement is
/// created asynchronously, so the row looks again until that service reports the pipe settled,
/// and the state it came to rest in is asserted whether the wait ended on the condition or on
/// its deadline.
async fn running_pipe(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let (status, described) = describe_pipe(router, name).await;
        let settled = status == 200 && described["CurrentState"].as_str() == Some(RUNNING);
        if settled || Instant::now() >= deadline {
            assert_eq!(
                status, 200,
                "case {case:?}: DescribePipe {name} answered {status} {described}"
            );
            assert_eq!(
                described["CurrentState"].as_str(),
                Some(RUNNING),
                "case {case:?}: expected EventBridge Pipes to report {name} {RUNNING}, got \
                 {described}"
            );
            return described;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE, every row: the stack is created with the pipe its declaration names; the revision that
/// restates a create-only property of the pipe reaches `UPDATE_COMPLETE`; the logical resource's
/// new events are the UPDATE's own — the opening one carrying CloudFormation's fixed replacement
/// reason, then "Resource creation Initiated" and `UPDATE_COMPLETE` on the NEW physical id, with
/// no `CREATE_*` event among them — and its `DELETE_*` events are exactly what the declaration's
/// `UpdateReplacePolicy` asks for, naming the OLD physical id; the new pipe really exists in
/// EventBridge Pipes carrying the revision's declaration, and the pipe it replaced is still held
/// there under `Retain` and gone under every other value.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replaced_pipe_is_narrated_as_an_update_and_kept_by_its_update_replace_policy() {
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let stack = row.stack();

        let (status, created) = cloudformation(
            &router,
            "CreateStack",
            &[
                ("StackName", &stack),
                ("TemplateBody", &row.template_before()),
                ("Capabilities.member.1", "CAPABILITY_IAM"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack answered {status} {created}"
        );
        let described = settled_stack(&router, case, &stack).await;
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, CREATE_COMPLETE,
            "case {case:?}: expected the stack {CREATE_COMPLETE}, got {reported:?} in {described}"
        );
        let before = pipe_id_of(&router, case, &stack).await;
        let created_pipe = running_pipe(&router, case, &before).await;
        assert_eq!(
            created_pipe["Name"].as_str(),
            Some(before.as_str()),
            "case {case:?}: expected the created pipe to be {before:?}, got {created_pipe}"
        );
        if let Some(declared) = row.pipe_before() {
            assert_eq!(
                before, declared,
                "case {case:?}: a declaration that states the pipe's name is the name the pipe \
                 has, expected {declared:?}, got {before:?}"
            );
        }

        // The IN-PLACE revision, where the row applies one: a change `UpdatePipe` takes, which
        // the pipe that exists takes while keeping its physical resource id.
        if row.in_place_first {
            let (status, answered) = cloudformation(
                &router,
                "UpdateStack",
                &[
                    ("StackName", &stack),
                    ("TemplateBody", &row.template_in_place()),
                    ("Capabilities.member.1", "CAPABILITY_IAM"),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the in-place UpdateStack answered {status} {answered}"
            );
            let described = settled_stack(&router, case, &stack).await;
            let reported = opt_element(&described, "StackStatus").unwrap_or_default();
            assert_eq!(
                reported, UPDATE_COMPLETE,
                "case {case:?}: expected the in-place update to reach {UPDATE_COMPLETE}, got \
                 {reported:?} in {described}"
            );
            let in_place = running_pipe(&router, case, &before).await;
            assert_eq!(
                in_place["TargetParameters"]["InputTemplate"].as_str(),
                Some(TEMPLATE_IN_PLACE),
                "case {case:?}: expected the in-place update to reach the pipe {before:?}, got \
                 {in_place}"
            );
        }

        // The events the earlier operations made, so what the replacing update adds is read
        // apart from them.
        let seen: BTreeSet<String> = reported_events(&router, case, &stack)
            .await
            .into_iter()
            .map(|event| event.event_id)
            .collect();

        let (status, updated) = cloudformation(
            &router,
            "UpdateStack",
            &[
                ("StackName", &stack),
                ("TemplateBody", &row.template_after()),
                ("Capabilities.member.1", "CAPABILITY_IAM"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateStack answered {status} {updated}"
        );
        let described = settled_stack(&router, case, &stack).await;
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, UPDATE_COMPLETE,
            "case {case:?}: expected the stack {UPDATE_COMPLETE}, got {reported:?} in {described}"
        );

        // What the logical resource's new events say, in the order the stack made them, and the
        // identity the stack publishes for it now.
        let after = pipe_id_of(&router, case, &stack).await;
        assert_ne!(
            after, before,
            "case {case:?}: a replacement publishes a NEW physical resource id, expected one \
             other than {before:?}"
        );
        let fresh: Vec<Reported> = reported_events(&router, case, &stack)
            .await
            .into_iter()
            .filter(|event| !seen.contains(&event.event_id) && event.logical_id == PIPE_LOGICAL_ID)
            .collect();
        let narration: Vec<(String, String, String)> = fresh
            .iter()
            .map(|event| {
                (
                    event.status.clone(),
                    event.reason.clone(),
                    event.physical_id.clone(),
                )
            })
            .collect();

        assert!(
            fresh.iter().all(|event| !event.status.starts_with("CREATE_")),
            "case {case:?}: a replacement is narrated on the logical resource as the update's \
             own events, expected no CREATE_* among them, got {narration:?}"
        );
        assert_eq!(
            fresh
                .iter()
                .filter(|event| event.status == UPDATE_IN_PROGRESS
                    && event.reason == REPLACEMENT_OPENS)
                .count(),
            1,
            "case {case:?}: expected one {UPDATE_IN_PROGRESS} carrying {REPLACEMENT_OPENS:?}, \
             got {narration:?}"
        );
        assert!(
            fresh.iter().any(|event| event.status == UPDATE_IN_PROGRESS
                && event.reason == CREATION_INITIATED
                && event.physical_id == after),
            "case {case:?}: expected {UPDATE_IN_PROGRESS} {CREATION_INITIATED:?} on the new \
             physical id {after:?}, got {narration:?}"
        );
        assert!(
            fresh
                .iter()
                .any(|event| event.status == UPDATE_COMPLETE && event.physical_id == after),
            "case {case:?}: expected {UPDATE_COMPLETE} on the new physical id {after:?}, got \
             {narration:?}"
        );
        // The replacement is narrated BEFORE its old half is dealt with: the cleanup of what an
        // update replaced follows the change going through — and each of those events names the
        // OLD physical resource, which is the resource the policy is about.
        let teardown: Vec<(String, String)> = fresh
            .iter()
            .filter(|event| event.status.starts_with("DELETE_"))
            .map(|event| (event.status.clone(), event.physical_id.clone()))
            .collect();
        let wanted_teardown: Vec<(String, String)> = row
            .teardown
            .iter()
            .map(|status| ((*status).to_string(), before.clone()))
            .collect();
        assert_eq!(
            teardown, wanted_teardown,
            "case {case:?}: expected the replacement's DELETE_* events {wanted_teardown:?}, got \
             {narration:?}"
        );

        let updated_pipe = running_pipe(&router, case, &after).await;
        assert_eq!(
            updated_pipe["TargetParameters"]["InputTemplate"].as_str(),
            Some(TEMPLATE_AFTER),
            "case {case:?}: expected the pipe in force to carry the revision's InputTemplate, \
             got {updated_pipe}"
        );
        // ...including the create-only property the revision restated: the pipe in force reads
        // the source the revision names, which is the change a replacement is what applies.
        let wanted = match row.restated {
            Restated::Name => row.source_a(),
            Restated::Source | Restated::NameAndSource => row.source_b(),
        };
        assert!(
            updated_pipe["Source"]
                .as_str()
                .is_some_and(|arn| arn.ends_with(&format!(":{wanted}"))),
            "case {case:?}: expected the pipe in force to read {wanted:?}, got {updated_pipe}"
        );

        // ...and what became of the pipe the update replaced, which is its
        // `UpdateReplacePolicy`: `Retain` "keeps the resource without deleting" it, so that
        // service still holds it, reports it RUNNING and reports the declaration that was in
        // force for it.
        let (status, old) = describe_pipe(&router, &before).await;
        if row.retained {
            assert_eq!(
                status, 200,
                "case {case:?}: UpdateReplacePolicy Retain keeps the replaced pipe {before:?}, \
                 DescribePipe answered {status} {old}"
            );
            let kept = running_pipe(&router, case, &before).await;
            let held = if row.in_place_first {
                TEMPLATE_IN_PLACE
            } else {
                TEMPLATE_BEFORE
            };
            assert_eq!(
                kept["TargetParameters"]["InputTemplate"].as_str(),
                Some(held),
                "case {case:?}: expected the retained pipe to keep the declaration in force for \
                 it before the replacement, got {kept}"
            );
            let source_a = row.source_a();
            assert!(
                kept["Source"]
                    .as_str()
                    .is_some_and(|arn| arn.ends_with(&format!(":{source_a}"))),
                "case {case:?}: expected the retained pipe to go on reading {source_a:?}, got \
                 {kept}"
            );
        } else {
            assert_eq!(
                status, 404,
                "case {case:?}: expected the replaced pipe {before:?} to be gone, DescribePipe \
                 answered {status} {old}"
            );
        }
    }
}
