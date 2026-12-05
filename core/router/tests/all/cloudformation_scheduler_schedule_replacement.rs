// SPDX-License-Identifier: CC0-1.0

//! How a CloudFormation stack UPDATE that has to REPLACE an `AWS::Scheduler::Schedule`
//! narrates the replacement, and what becomes of the schedule it replaced.
//!
//! RULE: an update that states a create-only property of a resource differently REPLACES that
//! resource, and CloudFormation narrates the replacement on the LOGICAL resource as the
//! UPDATE's own events — `UPDATE_IN_PROGRESS` carrying "Requested update requires the creation
//! of a new physical resource; hence creating one.", then `UPDATE_IN_PROGRESS` "Resource
//! creation Initiated" and `UPDATE_COMPLETE` on the NEW physical id — never as a first create;
//! and what becomes of the OLD physical resource is the `UpdateReplacePolicy` of the
//! declaration being deployed, which `Retain` keeps (one `DELETE_SKIPPED` naming the old id,
//! nothing asked of the owning service, the resource left exactly as it was) while every other
//! value deletes it.
//!
//! Why it matters: a client watching `DescribeStackEvents` to learn what an update did cannot
//! tell a replacement from a brand-new resource when the events say `CREATE_COMPLETE`, and
//! loses the sentence that says a replacement happened at all; and a resource declared
//! `UpdateReplacePolicy: Retain` — whose whole point is to outlive the replacement — being
//! deleted destroys whatever was parked on it (here a pending schedule and the delivery it
//! owes).
//!
//! The rows differ along what the rule generalises over: the `UpdateReplacePolicy` the
//! declaration carries (`Retain`, `Delete`, `Snapshot`, and none at all), whether the schedule
//! sits in a group the stack declares or in the account's `default` group, whether the
//! revision ALSO restates a mutable property beside the create-only one, whether an IN-PLACE
//! revision was applied to the schedule first — so the narration is asserted over a schedule
//! the stack has already updated once — and which Region the stack is deployed in.
//!
//! Three crates have to agree for this to hold — CloudFormation plans the replacement and its
//! cleanup, EventBridge Scheduler holds both schedules, IAM holds the execution role and
//! Amazon SQS the queue each schedule targets — so the suite lives here rather than in any one
//! of them.
//!
//! Every wait here looks again until the condition it needs holds, on a generous deadline;
//! nothing is asserted about elapsed time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{elements, form_encode, members_of, opt_element, physical_ids_of};

/// The logical id every row declares its schedule under.
const SCHEDULE_LOGICAL_ID: &str = "Schedule";

/// The stack statuses a row waits for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";

/// The resource statuses a replacement's narration is asserted over.
const UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";
const UPDATE_COMPLETE_RESOURCE: &str = "UPDATE_COMPLETE";
const DELETE_IN_PROGRESS: &str = "DELETE_IN_PROGRESS";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const DELETE_SKIPPED: &str = "DELETE_SKIPPED";

/// The fixed `ResourceStatusReason` CloudFormation writes on the event that OPENS the creation
/// of a resource an update replaces, and the one it writes once that create has gone to the
/// service owning the resource.
const REPLACEMENT_OPENS: &str =
    "Requested update requires the creation of a new physical resource; hence creating one.";
const CREATION_INITIATED: &str = "Resource creation Initiated";

/// The group a schedule that names none lands in (`GetSchedule$GroupName`: "if you omit this,
/// the default schedule group is used").
const DEFAULT_GROUP: &str = "default";

/// How long a stack is given to settle, and how often it is looked at again. Generous: what a
/// case asserts is the CONDITION, never the time it took.
const TERMINAL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The emulator with the four services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other suite
/// here.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one EventBridge Scheduler operation over its `restJson1` wire, on the URI that
/// operation's `@http` binding declares, signed for `region`.
async fn scheduler(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("scheduler.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("scheduler", region))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// `GetSchedule` for the schedule of `name` in `group`: the pair EventBridge Scheduler keys one
/// by, which its read binds as `GET /schedules/{Name}?groupName=<group>`.
async fn get_schedule(
    router: &MultiServiceRouter,
    region: &str,
    group: &str,
    name: &str,
) -> (u16, Value) {
    let uri = format!(
        "/schedules/{}?groupName={}",
        form_encode(name),
        form_encode(group)
    );
    scheduler(router, region, "GET", &uri).await
}

/// The stack's `StackStatus` once it is out of its `_IN_PROGRESS` statuses — which includes the
/// cleanup phase of an update (`UPDATE_COMPLETE_CLEANUP_IN_PROGRESS`), so a row reads the stack
/// only once the replacement's cleanup has run.
///
/// Waits for the CONDITION, looking again every [`POLL_INTERVAL`] until it holds or
/// [`TERMINAL_DEADLINE`] passes, and answers the last status it read either way.
async fn settled_stack(router: &MultiServiceRouter, region: &str, stack: &str) -> String {
    let deadline = Instant::now() + TERMINAL_DEADLINE;
    loop {
        let (_, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        let status = opt_element(&described, "StackStatus").unwrap_or_default();
        if !status.ends_with("_IN_PROGRESS") || Instant::now() >= deadline {
            return status;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One `StackEvent`, reduced to the three members a replacement is read through.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    status: String,
    reason: String,
    physical_id: String,
}

/// Every event the stack recorded for `logical_id` whose status belongs to the UPDATE or the
/// DELETE family, OLDEST FIRST: the events of the replacing update, the create's own `CREATE_*`
/// records (which the revision before it made) left out.
///
/// Each member is read INSIDE its own block, so no event takes another's value. Bounded by the
/// pages a row's stack can have: a page carries a token only while there are more events.
async fn replacement_events(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack: &str,
    logical_id: &str,
) -> Vec<Reported> {
    const PAGE_BUDGET: usize = 32;
    let mut events: Vec<Reported> = Vec::new();
    let mut token = String::new();
    for _ in 0..PAGE_BUDGET {
        let mut members: Vec<(&str, &str)> = vec![("StackName", stack)];
        if !token.is_empty() {
            members.push(("NextToken", token.as_str()));
        }
        let (status, page) = cloudformation(router, region, "DescribeStackEvents", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStackEvents answered {status} {page}"
        );
        let member = |event: &str, name: &str| {
            elements(event, name).first().cloned().unwrap_or_default()
        };
        events.extend(
            members_of(&page)
                .into_iter()
                .filter(|event| member(event, "LogicalResourceId") == logical_id)
                .map(|event| Reported {
                    status: member(event, "ResourceStatus"),
                    reason: member(event, "ResourceStatusReason"),
                    physical_id: member(event, "PhysicalResourceId"),
                })
                .filter(|event| {
                    event.status.starts_with("UPDATE_") || event.status.starts_with("DELETE_")
                }),
        );
        match opt_element(&page, "NextToken") {
            Some(next) if !next.is_empty() => token = next,
            _ => {
                // "The output ... the most recently added events first", so the list is
                // reversed into the order the stack made them.
                events.reverse();
                return events;
            }
        }
    }
    panic!("case {case:?}: the stack's events did not end within {PAGE_BUDGET} pages")
}

/// The trust policy every row's execution role carries: EventBridge Scheduler resolves a
/// schedule's `Target.RoleArn` against IAM when the schedule is written, so the role the stack
/// creates has to admit the Scheduler service principal.
fn scheduler_trust_policy() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "scheduler.amazonaws.com" },
            "Action": "sts:AssumeRole"
        }]
    })
}

/// One revision's template: a queue, a role EventBridge Scheduler may assume, optionally a
/// schedule group of the stack's own, and the schedule — under the name `name`, carrying
/// `policy` as its `UpdateReplacePolicy` when the row declares one and `input` as its
/// `Target.Input`.
///
/// `Name` is create-only for this type (EventBridge Scheduler publishes no call that renames a
/// schedule: `UpdateSchedule` addresses one BY its name), so a revision stating another name
/// asks for a schedule the one that exists cannot become.
fn template(row: &Row, name: &str, input: &str) -> String {
    let mut schedule = json!({
        "Type": "AWS::Scheduler::Schedule",
        "Properties": {
            "Name": name,
            "ScheduleExpression": "rate(1 hour)",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "Target": {
                "Arn": { "Fn::GetAtt": ["Queue", "Arn"] },
                "RoleArn": { "Fn::GetAtt": ["Role", "Arn"] },
                "Input": input
            }
        }
    });
    let members = schedule
        .as_object_mut()
        .expect("the declaration is an object");
    if let Some(policy) = row.policy {
        members.insert(
            "UpdateReplacePolicy".to_string(),
            Value::String(policy.to_string()),
        );
    }
    if row.declares_the_group {
        members["Properties"]["GroupName"] = json!({ "Ref": "Group" });
    }
    let mut resources = json!({
        "Queue": { "Type": "AWS::SQS::Queue" },
        "Role": {
            "Type": "AWS::IAM::Role",
            "Properties": { "AssumeRolePolicyDocument": scheduler_trust_policy() }
        },
        SCHEDULE_LOGICAL_ID: schedule,
    });
    if row.declares_the_group {
        resources["Group"] = json!({
            "Type": "AWS::Scheduler::ScheduleGroup",
            "Properties": { "Name": format!("{}-group", row.stack) }
        });
    }
    json!({ "Resources": resources }).to_string()
}

/// One row: the `UpdateReplacePolicy` the schedule's declaration carries, where the schedule
/// sits, what the two revisions name it, and whether the replacement leaves the old schedule
/// in place.
struct Row {
    case: &'static str,
    /// The stack's name, which also names the group a row that declares one asks for.
    stack: &'static str,
    region: &'static str,
    /// `None` is a declaration that states no `UpdateReplacePolicy` at all.
    policy: Option<&'static str>,
    /// Whether the stack declares the schedule group itself; a row that does not leaves the
    /// schedule in the account's `default` group.
    declares_the_group: bool,
    first: &'static str,
    second: &'static str,
    /// Whether the revision also restates a MUTABLE property beside the create-only name: the
    /// replacement must carry the whole new declaration either way.
    restates_the_input: bool,
    /// Whether an IN-PLACE revision is applied to the schedule BEFORE the replacing one: a
    /// change `UpdateSchedule` takes, so the schedule keeps its name, and the replacement that
    /// follows is of a resource the stack has already updated once.
    in_place_first: bool,
    /// Whether the OLD schedule must survive the replacement — true exactly for `Retain`.
    retains_the_old: bool,
}

/// The rows: every value `UpdateReplacePolicy` takes and a declaration stating none, over both
/// placements of a schedule and two Regions.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a schedule replaced under UpdateReplacePolicy Retain",
            stack: "scheduler-replacement-retain",
            region: "us-east-1",
            policy: Some("Retain"),
            declares_the_group: false,
            first: "scheduler-replacement-retain-one",
            second: "scheduler-replacement-retain-two",
            restates_the_input: true,
            in_place_first: true,
            retains_the_old: true,
        },
        Row {
            case: "a grouped schedule replaced under UpdateReplacePolicy Retain",
            stack: "scheduler-replacement-grouped",
            region: "eu-west-2",
            policy: Some("Retain"),
            declares_the_group: true,
            first: "scheduler-replacement-grouped-one",
            second: "scheduler-replacement-grouped-two",
            restates_the_input: false,
            in_place_first: false,
            retains_the_old: true,
        },
        Row {
            case: "a schedule replaced with no UpdateReplacePolicy declared",
            stack: "scheduler-replacement-default",
            region: "us-east-1",
            policy: None,
            declares_the_group: false,
            first: "scheduler-replacement-default-one",
            second: "scheduler-replacement-default-two",
            restates_the_input: true,
            in_place_first: true,
            retains_the_old: false,
        },
        Row {
            case: "a schedule replaced under UpdateReplacePolicy Delete",
            stack: "scheduler-replacement-delete",
            region: "us-east-1",
            policy: Some("Delete"),
            declares_the_group: false,
            first: "scheduler-replacement-delete-one",
            second: "scheduler-replacement-delete-two",
            restates_the_input: false,
            in_place_first: false,
            retains_the_old: false,
        },
        Row {
            // "For resources that support snapshots, CloudFormation creates a snapshot for the
            // resource before deleting it" — EventBridge Scheduler takes no snapshot of a
            // schedule, so there is none to take and the old schedule is deleted.
            case: "a schedule replaced under UpdateReplacePolicy Snapshot, a type its service \
                   takes no snapshot of",
            stack: "scheduler-replacement-snapshot",
            region: "us-east-1",
            policy: Some("Snapshot"),
            declares_the_group: false,
            first: "scheduler-replacement-snapshot-one",
            second: "scheduler-replacement-snapshot-two",
            restates_the_input: false,
            in_place_first: false,
            retains_the_old: false,
        },
    ]
}

/// The `Target.Input` the create declares, the one an IN-PLACE revision asks for, and the one
/// the replacing revision of a row that restates it asks for. `Input` is a member
/// `UpdateSchedule` takes, so a revision stating it differently alone is applied to the
/// schedule that exists.
const INPUT_CREATED: &str = r#"{"leg":"created"}"#;
const INPUT_IN_PLACE: &str = r#"{"leg":"in-place"}"#;
const INPUT_REPLACEMENT: &str = r#"{"leg":"replacement"}"#;

/// RULE: see the module header — a replacement is narrated as the update's own events, and the
/// old physical resource's fate is the `UpdateReplacePolicy` of the declaration being deployed.
#[tokio::test]
async fn a_replaced_schedule_is_narrated_as_an_update_and_honours_its_update_replace_policy() {
    for row in rows() {
        let Row {
            case,
            stack,
            region,
            first,
            second,
            restates_the_input,
            in_place_first,
            retains_the_old,
            ..
        } = row;
        let router = build_router();
        let group = if row.declares_the_group {
            format!("{stack}-group")
        } else {
            DEFAULT_GROUP.to_string()
        };

        // The revision that CREATES the schedule, under the first name.
        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", stack),
                ("TemplateBody", &template(&row, first, INPUT_CREATED)),
                ("Capabilities.member.1", "CAPABILITY_IAM"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack answered {status} {body}"
        );
        let created = settled_stack(&router, region, stack).await;
        assert_eq!(
            created, CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {created:?}"
        );
        let (status, before) = get_schedule(&router, region, &group, first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected EventBridge Scheduler to hold {first:?} after the create, \
             got {status} {before}"
        );

        // ...and, for a row that asks for one, the IN-PLACE revision before the replacing one:
        // it states a member `UpdateSchedule` takes, so the schedule the stack has is the one
        // it is applied to and the stack goes on recording the same name.
        let held_input = if in_place_first {
            let (status, body) = cloudformation(
                &router,
                region,
                "UpdateStack",
                &[
                    ("StackName", stack),
                    ("TemplateBody", &template(&row, first, INPUT_IN_PLACE)),
                    ("Capabilities.member.1", "CAPABILITY_IAM"),
                ],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the in-place UpdateStack answered {status} {body}"
            );
            let settled = settled_stack(&router, region, stack).await;
            assert_eq!(
                settled, UPDATE_COMPLETE,
                "case {case:?}: expected the in-place update to complete, got {settled:?}"
            );
            let (status, applied) = get_schedule(&router, region, &group, first).await;
            assert_eq!(
                (status, applied.pointer("/Target/Input").and_then(Value::as_str)),
                (200, Some(INPUT_IN_PLACE)),
                "case {case:?}: expected the in-place update to reach {first:?}, got {status} \
                 {applied}"
            );
            INPUT_IN_PLACE
        } else {
            INPUT_CREATED
        };
        // What the schedule the replacement supersedes holds at the moment it is superseded,
        // which is what a retained one must still hold afterwards...
        let (status, before) = get_schedule(&router, region, &group, first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected EventBridge Scheduler to hold {first:?} before the \
             replacement, got {status} {before}"
        );
        // ...and how many events of the logical resource belong to the revisions BEFORE the
        // replacing one, so the narration below is read off that update's own events alone.
        let already_reported =
            replacement_events(&router, case, region, stack, SCHEDULE_LOGICAL_ID)
                .await
                .len();

        // ...and the revision that states the create-only `Name` differently, which is a value
        // the schedule that exists cannot take: the update REPLACES it.
        let input_after = if restates_the_input {
            INPUT_REPLACEMENT
        } else {
            held_input
        };
        let (status, body) = cloudformation(
            &router,
            region,
            "UpdateStack",
            &[
                ("StackName", stack),
                ("TemplateBody", &template(&row, second, input_after)),
                ("Capabilities.member.1", "CAPABILITY_IAM"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateStack answered {status} {body}"
        );
        let updated = settled_stack(&router, region, stack).await;
        assert_eq!(
            updated, UPDATE_COMPLETE,
            "case {case:?}: expected the replacing update to complete, got {updated:?}"
        );

        // The replacement is narrated as the UPDATE's own: announced with the replacement
        // sentence, reported initiated, then complete under the NEW name — and no event of the
        // creating half belongs to the CREATE family.
        let events: Vec<Reported> =
            replacement_events(&router, case, region, stack, SCHEDULE_LOGICAL_ID)
                .await
                .split_off(already_reported);
        let announced = vec![
            Reported {
                status: UPDATE_IN_PROGRESS.to_string(),
                reason: REPLACEMENT_OPENS.to_string(),
                physical_id: String::new(),
            },
            Reported {
                status: UPDATE_IN_PROGRESS.to_string(),
                reason: CREATION_INITIATED.to_string(),
                physical_id: second.to_string(),
            },
            Reported {
                status: UPDATE_COMPLETE_RESOURCE.to_string(),
                reason: String::new(),
                physical_id: second.to_string(),
            },
        ];
        assert_eq!(
            events.get(..announced.len()).unwrap_or_default(),
            announced.as_slice(),
            "case {case:?}: expected the replacement to be announced, initiated and completed \
             as {announced:?}, got {events:?}"
        );

        // What the cleanup phase did with the OLD schedule, as the event stream reports it: the
        // statuses the policy owes, in order, and nothing else...
        let cleanup: Vec<Reported> = events[announced.len()..].to_vec();
        let owed: Vec<&str> = if retains_the_old {
            vec![DELETE_SKIPPED]
        } else {
            vec![DELETE_IN_PROGRESS, DELETE_COMPLETE]
        };
        assert_eq!(
            cleanup
                .iter()
                .map(|event| event.status.as_str())
                .collect::<Vec<&str>>(),
            owed,
            "case {case:?}: expected the cleanup of the replaced schedule to report {owed:?} \
             and nothing else, got {cleanup:?}"
        );
        // ...and the event that CONCLUDES it names the OLD schedule, carrying no reason:
        // nothing failed, so there is nothing to explain.
        let concluded = cleanup.last().expect("the cleanup reports a conclusion");
        assert_eq!(
            (concluded.physical_id.as_str(), concluded.reason.as_str()),
            (first, ""),
            "case {case:?}: expected {} to name {first:?} with no reason, got {concluded:?}",
            concluded.status
        );

        // ...and as EventBridge Scheduler itself answers: the replacement is there carrying the
        // revision's whole declaration, and the schedule it replaced is exactly where the
        // policy leaves it.
        let (status, replacement) = get_schedule(&router, region, &group, second).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected EventBridge Scheduler to hold the replacement {second:?}, \
             got {status} {replacement}"
        );
        assert_eq!(
            replacement.pointer("/Target/Input").and_then(Value::as_str),
            Some(input_after),
            "case {case:?}: expected the replacement to carry the declared Input, got \
             {replacement}"
        );
        let (status, old) = get_schedule(&router, region, &group, first).await;
        if retains_the_old {
            assert_eq!(
                status, 200,
                "case {case:?}: expected {first:?} to outlive the replacement, got {status} {old}"
            );
            assert_eq!(
                old, before,
                "case {case:?}: expected {first:?} to be left exactly as the revision in force \
                 left it, got {old}"
            );
        } else {
            assert_eq!(
                status, 404,
                "case {case:?}: expected the cleanup to delete {first:?}, got {status} {old}"
            );
        }

        // The stack records exactly one resource under the logical id, and it is the
        // replacement: the record of the one it replaced is gone either way.
        let (status, resources) =
            cloudformation(&router, region, "DescribeStackResources", &[("StackName", stack)])
                .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStackResources answered {status} {resources}"
        );
        assert_eq!(
            physical_ids_of(&resources)
                .get(SCHEDULE_LOGICAL_ID)
                .map(String::as_str),
            Some(second),
            "case {case:?}: expected the stack to record the replacement under \
             {SCHEDULE_LOGICAL_ID:?}, got {resources}"
        );
    }
}
