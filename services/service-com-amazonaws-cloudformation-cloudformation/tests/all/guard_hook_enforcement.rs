// SPDX-License-Identifier: CC0-1.0

//! A GUARD HOOK that judges a stack operation, end to end over the awsQuery wire.
//!
//! RULE: a Hook the account has activated and ENABLED is invoked at `PRE_PROVISION` against
//! each target its `TargetOperations` names — here the stack OPERATION — for every stack its
//! `StackFilters` admit, and the verdict is what running the Hook's own handler produced: for
//! an `AWS::CloudFormation::GuardHook` that is the evaluation of the CloudFormation Guard rule
//! set its `RuleLocation` addresses over the template the operation deploys. Both halves of
//! each invocation are recorded on the stack's own event stream (`HOOK_IN_PROGRESS`, then
//! `HOOK_COMPLETE_SUCCEEDED` / `HOOK_COMPLETE_FAILED` / `HOOK_FAILED`), carrying the Hook's
//! type name, the invocation point and its failure mode; and the verdict decides the
//! operation: a `FAIL`-mode Hook that refuses the target fails it, so a create vetoed at
//! `PRE_PROVISION` provisions NOTHING and the stack ends `ROLLBACK_COMPLETE`, while a `WARN`
//! one "allows provisioning to continue with a warning message" — the event is recorded and
//! the stack completes.
//!
//! Every case drives both services through one router: the CloudFormation calls over the
//! awsQuery wire and the Amazon S3 calls that stage the rule set as a client's own `PutObject`
//! does, so the rules the Hook evaluates are an object a client really staged. The resources
//! the deployment would create are read back through the service that OWNS them (Amazon SNS),
//! so a vetoed create is one a client can see created nothing.
//!
//! The rows differ along what the rule generalises over: the Hook's `FailureMode` (`FAIL` and
//! `WARN`), whether the template satisfies the rule set, whether the Hook is ENABLED, whether
//! its `StackFilters` admit the stack, and whether its rule set can be read at all.

use serde_json::json;

use crate::harness::{
    call_in, create_stack, member, router_with_engine, settled_stack, settled_stack_status,
    xml_blocks, xml_text, xml_texts, REGION,
};
use crate::stack_lifecycle::sns;
use crate::stack_resource_provisioning::s3;
use service_com_amazonaws_cloudformation_cloudformation::state::hook_results::{
    failure_mode, hook_status, invocation_point,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

/// The bucket the rule sets are staged in, as a client stages the Guard rules a Hook reads.
const RULES_BUCKET: &str = "cfnenf-guard-rules";

/// The key the rule set every row reads is staged under, and the one no object is staged at.
const RULES_KEY: &str = "encryption.guard";
const ABSENT_RULES_KEY: &str = "never-staged.guard";

/// The Hook's own type name, which is what its events report as `HookType`.
const ALIAS: &str = "Private::Enforce::TopicEncryption";

/// The logical id of the resource the deployed template declares.
const LOGICAL_ID: &str = "T";

/// The rule set every row evaluates: it selects the topics of the document the operation
/// deploys and requires each of them to declare the key its messages are encrypted with.
///
/// Source for the member: `AWS::SNS::Topic`'s own `KmsMasterKeyId` ("the ID of an AWS managed
/// customer master key (CMK) for Amazon SNS or a custom CMK").
const ENCRYPTION_RULES: &str = r"
let topics = Resources.*[ Type == 'AWS::SNS::Topic' ]

rule sns_topic_must_be_encrypted when %topics !empty {
  %topics {
    Properties.KmsMasterKeyId exists
  }
}
";

/// The template one row deploys: one topic, encrypted or not.
fn template(topic: &str, encrypted: bool) -> String {
    let mut properties = json!({ "TopicName": topic });
    if encrypted {
        properties
            .as_object_mut()
            .expect("the properties are an object")
            .insert("KmsMasterKeyId".to_string(), json!("alias/aws/sns"));
    }
    json!({
        "Resources": { LOGICAL_ID: { "Type": "AWS::SNS::Topic", "Properties": properties } },
    })
    .to_string()
}

/// The template a row's HOOK stack deploys: the Guard Hook itself, configured as the row
/// states.
fn hook_template(
    rules_key: &str,
    mode: &str,
    enabled: bool,
    admitted_stacks: &[&str],
) -> String {
    json!({
        "Resources": {
            "Hook": {
                "Type": "AWS::CloudFormation::GuardHook",
                "Properties": {
                    "Alias": ALIAS,
                    "ExecutionRole": "arn:aws:iam::000000000000:role/hook-execution",
                    "RuleLocation": { "Uri": format!("s3://{RULES_BUCKET}/{rules_key}") },
                    "FailureMode": mode,
                    "HookStatus": if enabled { "ENABLED" } else { "DISABLED" },
                    "TargetOperations": ["STACK"],
                    "StackFilters": {
                        "FilteringCriteria": "ALL",
                        "StackNames": { "Include": admitted_stacks },
                    },
                },
            },
        },
    })
    .to_string()
}

/// Stage the rule set, as a client's own `PutObject` stores it.
async fn stage_the_rules(router: &MultiServiceRouter, case: &str) {
    let created = s3(router, "PUT", &format!("/{RULES_BUCKET}"), b"").await;
    assert!(
        (200..300).contains(&created.status),
        "case {case:?}: the rules bucket must be created first, got {} {}",
        created.status,
        created.body
    );
    let staged = s3(
        router,
        "PUT",
        &format!("/{RULES_BUCKET}/{RULES_KEY}"),
        ENCRYPTION_RULES.as_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&staged.status),
        "case {case:?}: the rule set must be staged first, got {} {}",
        staged.status,
        staged.body
    );
}

/// Deploy the row's Hook and wait for the stack that declares it to complete: a Hook is
/// invoked once the stack that activated it holds it.
async fn activate_the_hook(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    body: &str,
) {
    let (code, created) = create_stack(router, stack, body, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack({stack}) must answer 200, got {code} {created}"
    );
    let settled = settled_stack_status(case, router, REGION, stack).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: the Hook's own stack must complete, got {settled:?}"
    );
}

/// The Hook invocations one stack's events report, oldest first: the `HookType`, the
/// `HookStatus`, the invocation point and the failure mode of every event that carries one.
///
/// Read through `DescribeStackEvents` over the wire, each event's members taken INSIDE its own
/// block so one event's values cannot be read off another's.
async fn hook_events(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String, String, String)> {
    let (code, body) = call_in(
        router,
        REGION,
        "DescribeStackEvents",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackEvents({stack}) must answer 200, got {code} {body}"
    );
    let mut reported: Vec<(String, String, String, String)> = xml_blocks(&body, "member")
        .into_iter()
        .filter_map(|event| {
            let status = xml_text(&event, "HookStatus")?;
            Some((
                xml_text(&event, "HookType").unwrap_or_default(),
                status,
                xml_text(&event, "HookInvocationPoint").unwrap_or_default(),
                xml_text(&event, "HookFailureMode").unwrap_or_default(),
            ))
        })
        .collect();
    // "Returns all stack related events for a specified stack in reverse chronological
    // order": the invocations are asserted in the order they happened.
    reported.reverse();
    // Every hook event of one invocation carries the same id, which is what pairs its two
    // halves; the ids themselves are minted per invocation, so only their COUNT is asserted.
    let ids: Vec<String> = xml_texts(&body, "HookInvocationId");
    assert_eq!(
        ids.len(),
        reported.len(),
        "case {case:?}: every event reporting an invocation carries its id, got {ids:?} for \
         {reported:?}"
    );
    reported
}

/// Whether Amazon SNS holds the topic the deployment would have created.
async fn topic_exists(router: &MultiServiceRouter, topic: &str) -> bool {
    let arn = format!("arn:aws:sns:{REGION}:000000000000:{topic}");
    let (code, _) = sns(router, "GetTopicAttributes", &[("TopicArn", &arn)]).await;
    code == 200
}

/// One row: how the Hook is configured, what the deployed template declares, and what the
/// operation and its events must then report.
struct Row {
    case: &'static str,
    /// The names of this row's stacks, its topic and its rule set.
    token: &'static str,
    mode: &'static str,
    enabled: bool,
    /// Whether the Hook's `StackFilters` admit the stack the row deploys.
    admits_the_stack: bool,
    /// Whether the template satisfies the rule set.
    compliant: bool,
    /// Whether the rule set the Hook addresses is staged at all.
    rules_staged: bool,
    /// The `HookStatus` sequence the stack's events must report, oldest first — empty for a
    /// row whose Hook is not invoked at all.
    records: &'static [&'static str],
    /// The `StackStatus` the create settles on.
    settles_on: &'static str,
    /// Whether the service that owns the declared resource holds it afterwards.
    creates_the_resource: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a FAIL-mode Hook whose rule set refuses the template",
        token: "fail-bad",
        mode: failure_mode::FAIL,
        enabled: true,
        admits_the_stack: true,
        compliant: false,
        rules_staged: true,
        records: &[hook_status::IN_PROGRESS, hook_status::COMPLETE_FAILED],
        settles_on: status::ROLLBACK_COMPLETE,
        creates_the_resource: false,
    },
    Row {
        case: "a WARN-mode Hook whose rule set refuses the same template",
        token: "warn-bad",
        mode: failure_mode::WARN,
        enabled: true,
        admits_the_stack: true,
        compliant: false,
        rules_staged: true,
        records: &[hook_status::IN_PROGRESS, hook_status::COMPLETE_FAILED],
        settles_on: status::CREATE_COMPLETE,
        creates_the_resource: true,
    },
    Row {
        case: "a FAIL-mode Hook whose rule set admits the template",
        token: "fail-good",
        mode: failure_mode::FAIL,
        enabled: true,
        admits_the_stack: true,
        compliant: true,
        rules_staged: true,
        records: &[hook_status::IN_PROGRESS, hook_status::COMPLETE_SUCCEEDED],
        settles_on: status::CREATE_COMPLETE,
        creates_the_resource: true,
    },
    Row {
        case: "a DISABLED Hook, which is never invoked",
        token: "disabled",
        mode: failure_mode::FAIL,
        enabled: false,
        admits_the_stack: true,
        compliant: false,
        rules_staged: true,
        records: &[],
        settles_on: status::CREATE_COMPLETE,
        creates_the_resource: true,
    },
    Row {
        case: "a Hook whose stack filters do not admit this stack",
        token: "unfiltered",
        mode: failure_mode::FAIL,
        enabled: true,
        admits_the_stack: false,
        compliant: false,
        rules_staged: true,
        records: &[],
        settles_on: status::CREATE_COMPLETE,
        creates_the_resource: true,
    },
    Row {
        case: "a WARN-mode Hook whose rule set is not staged at all",
        token: "warn-norules",
        mode: failure_mode::WARN,
        enabled: true,
        admits_the_stack: true,
        compliant: false,
        rules_staged: false,
        records: &[hook_status::IN_PROGRESS, hook_status::FAILED],
        settles_on: status::CREATE_COMPLETE,
        creates_the_resource: true,
    },
];

#[tokio::test]
async fn a_guard_hook_judges_every_stack_operation_its_filters_admit() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = router_with_engine();
        stage_the_rules(&router, case).await;
        let hook_stack = format!("cfnenf-hook-{}", row.token);
        let stack = format!("cfnenf-{}", row.token);
        let topic = format!("cfnenf-topic-{}", row.token);
        let admitted: Vec<&str> = match row.admits_the_stack {
            // The Include list names the stack the row deploys where the row admits it, and
            // some other stack where it does not.
            true => vec![stack.as_str()],
            false => vec!["cfnenf-another-stack"],
        };
        let rules_key = match row.rules_staged {
            true => RULES_KEY,
            false => ABSENT_RULES_KEY,
        };
        activate_the_hook(
            &router,
            case,
            &hook_stack,
            &hook_template(rules_key, row.mode, row.enabled, &admitted),
        )
        .await;

        let (code, created) =
            create_stack(&router, &stack, &template(&topic, row.compliant), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack({stack}) must answer 200, got {code} {created}"
        );
        let settled = settled_stack(case, &router, REGION, &stack).await;
        let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, row.settles_on,
            "case {case:?}: expected the create to settle on {}, got {reported:?} ({:?})",
            row.settles_on,
            xml_text(&settled, "StackStatusReason")
        );

        // WHAT the Hook recorded on the stack's own event stream.
        let events = hook_events(&router, case, &stack).await;
        let statuses: Vec<&str> = events.iter().map(|(_, status, ..)| status.as_str()).collect();
        assert_eq!(
            statuses.as_slice(),
            row.records,
            "case {case:?}: expected the invocation records {:?}, got {events:?}",
            row.records
        );
        for (hook_type, reported_status, point, mode) in &events {
            assert_eq!(
                hook_type.as_str(),
                ALIAS,
                "case {case:?}: every record names the Hook that ran, got {events:?}"
            );
            assert_eq!(
                point.as_str(),
                invocation_point::PRE_PROVISION,
                "case {case:?}: the Hook runs before anything is provisioned, got {events:?}"
            );
            assert_eq!(
                mode.as_str(),
                row.mode,
                "case {case:?}: every record carries the Hook's failure mode, got {events:?}"
            );
            assert!(
                !reported_status.is_empty(),
                "case {case:?}: every record carries a status, got {events:?}"
            );
        }
        // ...and a refusal says WHY: the rule the evaluation reported, for the rows whose rule
        // set really refused the template.
        if row.records.last() == Some(&hook_status::COMPLETE_FAILED) {
            let (code, body) = call_in(
                &router,
                REGION,
                "DescribeStackEvents",
                &[member("StackName", &stack)],
            )
            .await;
            assert_eq!(code, 200, "case {case:?}: DescribeStackEvents answered {body}");
            let reasons = xml_texts(&body, "HookStatusReason");
            // The event reports the handler's message inside CloudFormation's own envelope
            // for a failed Hook; the invocation result below keeps the message as reported.
            assert!(
                reasons.iter().any(|reason| reason
                    == "Hook failed with message: Template failed validation, the following \
                        rule(s) failed: sns_topic_must_be_encrypted."),
                "case {case:?}: expected the refused rule reported, got {reasons:?}"
            );
        }

        // ...and whether anything was provisioned at all: a create a Hook vetoed at
        // PRE_PROVISION never reached the service that owns the resource.
        assert_eq!(
            topic_exists(&router, &topic).await,
            row.creates_the_resource,
            "case {case:?}: expected Amazon SNS to hold {topic} = {}",
            row.creates_the_resource
        );

        // ...and the INVOCATION RESULT each invocation produced, read back the way an
        // auditing client reads them: one record per invocation, reported for the Hook that
        // ran, and the detailed read of one answers for the same record.
        let results = hook_results(&router, case, &hook_arn()).await;
        assert_eq!(
            results.len(),
            events.len() / 2,
            "case {case:?}: expected one invocation result per invocation, got {results:?} for \
             {events:?}"
        );
        for (result_id, status) in &results {
            assert_eq!(
                Some(status.as_str()),
                row.records.last().copied(),
                "case {case:?}: expected the record to carry the verdict, got {results:?}"
            );
            let (code, detailed) = call_in(
                &router,
                REGION,
                "GetHookResult",
                &[member("HookResultId", result_id)],
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: GetHookResult({result_id}) must answer 200, got {code} {detailed}"
            );
            assert_eq!(
                xml_text(&detailed, "TypeName").as_deref(),
                Some(ALIAS),
                "case {case:?}: the detailed read names the Hook that ran, got {detailed}"
            );
            assert_eq!(
                xml_text(&detailed, "Status").as_deref(),
                Some(status.as_str()),
                "case {case:?}: the detailed read carries the same verdict, got {detailed}"
            );
            // The RESULT reports the handler's message as it was reported, outside the
            // envelope the stack event wraps a failed Hook's message in.
            if status == hook_status::COMPLETE_FAILED {
                assert_eq!(
                    xml_text(&detailed, "HookStatusReason").as_deref(),
                    Some(
                        "Template failed validation, the following rule(s) failed: \
                         sns_topic_must_be_encrypted."
                    ),
                    "case {case:?}: expected the evaluation's own message, got {detailed}"
                );
            }
        }
    }
}

/// The ARN this account and Region's registry holds the activated Hook under, which is what
/// `ListHookResults` filters an invocation result by.
///
/// Spelled from the published form rather than read from the crate, so the suite asserts the
/// identifier a client sees: each `::` of the type name is written as one `-`.
fn hook_arn() -> String {
    format!(
        "arn:aws:cloudformation:{REGION}:000000000000:type/hook/{}",
        ALIAS.replace("::", "-")
    )
}

/// The invocation results the account holds for one Hook, as `(HookResultId, Status)`: what
/// `ListHookResults` reports for the Hook the request names.
async fn hook_results(
    router: &MultiServiceRouter,
    case: &str,
    type_arn: &str,
) -> Vec<(String, String)> {
    let (code, body) = call_in(
        router,
        REGION,
        "ListHookResults",
        &[member("TypeArn", type_arn)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListHookResults({type_arn}) must answer 200, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .into_iter()
        .filter_map(|summary| {
            Some((
                xml_text(&summary, "HookResultId")?,
                xml_text(&summary, "Status")?,
            ))
        })
        .collect()
}

/// The same rule holds for an UPDATE: a stack-target Hook judges every stack operation its
/// filters admit, so an update that makes a compliant stack non-compliant is refused by a
/// `FAIL`-mode Hook — with the invocation recorded on the stack's events — and the stack is
/// left reporting the rollback of that update.
#[tokio::test]
async fn a_guard_hook_judges_an_update_of_the_stack_too() {
    let case = "an update the rule set refuses";
    let (router, _engine) = router_with_engine();
    stage_the_rules(&router, case).await;
    let stack = "cfnenf-update";
    let topic = "cfnenf-topic-update";
    activate_the_hook(
        &router,
        case,
        "cfnenf-hook-update",
        &hook_template(RULES_KEY, failure_mode::FAIL, true, &[stack]),
    )
    .await;

    // The stack is created COMPLIANT, so the create's own invocation passes it.
    let (code, created) = create_stack(&router, stack, &template(topic, true), &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack({stack}) must answer 200, got {code} {created}"
    );
    let settled = settled_stack_status(case, &router, REGION, stack).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: the compliant create must complete, got {settled:?}"
    );
    let created_records: Vec<String> = hook_events(&router, case, stack)
        .await
        .into_iter()
        .map(|(_, status, ..)| status)
        .collect();
    assert_eq!(
        created_records,
        vec![
            hook_status::IN_PROGRESS.to_string(),
            hook_status::COMPLETE_SUCCEEDED.to_string(),
        ],
        "case {case:?}: expected the create's own invocation to pass the template"
    );

    // ...and the update that drops the key the rule requires is refused by the same Hook.
    let (code, updated) = call_in(
        &router,
        REGION,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &template(topic, false)),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: UpdateStack({stack}) must answer 200, got {code} {updated}"
    );
    let settled = settled_stack_status(case, &router, REGION, stack).await;
    assert!(
        settled.starts_with("UPDATE_ROLLBACK") || settled == status::UPDATE_FAILED,
        "case {case:?}: expected the refused update to leave the stack rolled back, got \
         {settled:?}"
    );
    let records: Vec<String> = hook_events(&router, case, stack)
        .await
        .into_iter()
        .map(|(_, status, ..)| status)
        .collect();
    assert_eq!(
        records,
        vec![
            hook_status::IN_PROGRESS.to_string(),
            hook_status::COMPLETE_SUCCEEDED.to_string(),
            hook_status::IN_PROGRESS.to_string(),
            hook_status::COMPLETE_FAILED.to_string(),
        ],
        "case {case:?}: expected the update's own invocation recorded after the create's"
    );
}
