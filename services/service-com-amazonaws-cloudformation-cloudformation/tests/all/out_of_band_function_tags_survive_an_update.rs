// SPDX-License-Identifier: CC0-1.0

//! The tags a stack-provisioned `AWS::Lambda::Function` carries after the stack UPDATES it in
//! place, when something tagged that function outside the template.
//!
//! RULE: CloudFormation reconciles a resource's tags against the set IT applied — it puts the
//! stack-level `Tags` in force, the declaration's own `Tags` and the three
//! `aws:cloudformation:*` records on the resource, and removes only keys a previous deployment
//! of that stack gave it — so a key set on the resource through the owning service's own
//! tagging call (`lambda:TagResource` on the function's ARN) is none of CloudFormation's and
//! survives every in-place update, while a key the template or the stack NO LONGER states is
//! taken away.
//!
//! The rows differ along what the rule generalises over: what the update changes (the
//! function's `Code` alone, its `Timeout` alone, the `Tags` its declaration states, the
//! stack-level `Tags` with no declaration touched at all), how many keys were set out of band
//! (one, two) and how the update is submitted (`UpdateStack`, or a change set created and
//! executed). Every expected value is computed from what the row states plus the `StackId`
//! `DescribeStacks` reports; the function's identity (its physical id) and its deployment
//! package digest are read back through AWS Lambda's own wire.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::{create_change_set, describe_change_set, execute_change_set};
use crate::hotswapped_function_code::lambda;
use crate::lambda_function_stack_tags::{function_tags, percent_encoded, tag_members};
use crate::stack_lifecycle::{
    acknowledging_iam, call, create_stack, describe_stack, member, router,
    wait_for_the_transition, xml_text,
};
use service_com_amazonaws_cloudformation_cloudformation::state::{change_set_status, status};

/// The tag keys CloudFormation records on every resource it provisions. Source: the
/// `aws:cloudformation:*` tags CloudFormation's documentation names, as the provisioning
/// module's own `STACK_NAME_TAG` / `STACK_ID_TAG` / `LOGICAL_ID_TAG` spell them.
const STACK_NAME_TAG: &str = "aws:cloudformation:stack-name";
const STACK_ID_TAG: &str = "aws:cloudformation:stack-id";
const LOGICAL_ID_TAG: &str = "aws:cloudformation:logical-id";

/// The logical ids every row's template declares its two resources under.
const FUNCTION_LOGICAL_ID: &str = "Fn";
const ROLE_LOGICAL_ID: &str = "ExecRole";

/// The runtime and handler every row declares.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";

/// How many times a read is repeated while the stack operation it waits on is still in
/// progress. Generous: what the rows assert is the SETTLED stack, and the deadline is only
/// here so a stack that never settles fails instead of hanging.
const POLL_ATTEMPTS: usize = 40;

/// How the row's update reaches the stack.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Via {
    /// `UpdateStack` with the revised template.
    UpdateStack,
    /// `CreateChangeSet` for the revised template, then `ExecuteChangeSet` — the shape the
    /// issue this suite was written for recorded.
    ChangeSet,
}

/// One row of the table.
struct Row {
    case: &'static str,
    stack: &'static str,
    via: Via,
    /// The source the create declares, and the one the update declares.
    source_before: &'static str,
    source_after: &'static str,
    /// The `Timeout` the create declares, and the one the update declares.
    timeout_before: i64,
    timeout_after: i64,
    /// The function declaration's own `Tags`, before and after.
    declared_before: &'static [(&'static str, &'static str)],
    declared_after: &'static [(&'static str, &'static str)],
    /// The stack-level `Tags` the create supplies, and the ones the update supplies.
    stack_tags_before: &'static [(&'static str, &'static str)],
    stack_tags_after: &'static [(&'static str, &'static str)],
    /// What `lambda:TagResource` put on the function between the create and the update.
    out_of_band: &'static [(&'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        case: "a Code-only change executed as a change set, one key set out of band",
        stack: "oob-code-change-set",
        via: Via::ChangeSet,
        source_before: "def handler(event, context):\n    return 'v1'\n",
        source_after: "def handler(event, context):\n    return 'v2'\n",
        timeout_before: 10,
        timeout_after: 10,
        declared_before: &[],
        declared_after: &[],
        stack_tags_before: &[],
        stack_tags_after: &[],
        out_of_band: &[("identity-marker", "set-through-lambda")],
    },
    Row {
        case: "a Timeout-only change through UpdateStack, two keys set out of band",
        stack: "oob-timeout-update",
        via: Via::UpdateStack,
        source_before: "def handler(event, context):\n    return 'v1'\n",
        source_after: "def handler(event, context):\n    return 'v1'\n",
        timeout_before: 10,
        timeout_after: 42,
        declared_before: &[],
        declared_after: &[],
        stack_tags_before: &[("team", "platform")],
        stack_tags_after: &[("team", "platform")],
        out_of_band: &[("cost-centre", "4711"), ("on-call", "payments")],
    },
    Row {
        case: "an update that DROPS a tag the declaration stated, beside an out-of-band key",
        stack: "oob-declared-tag-dropped",
        via: Via::ChangeSet,
        source_before: "def handler(event, context):\n    return 'v1'\n",
        source_after: "def handler(event, context):\n    return 'v2'\n",
        timeout_before: 10,
        timeout_after: 10,
        declared_before: &[("tier", "gold"), ("app", "orders")],
        declared_after: &[("app", "orders")],
        stack_tags_before: &[],
        stack_tags_after: &[],
        out_of_band: &[("owner-alias", "the-oncall-rota")],
    },
    Row {
        case: "an update that states the stack's Tags differently and nothing else",
        stack: "oob-stack-tags-restated",
        via: Via::UpdateStack,
        source_before: "def handler(event, context):\n    return 'v1'\n",
        source_after: "def handler(event, context):\n    return 'v1'\n",
        timeout_before: 10,
        timeout_after: 10,
        declared_before: &[],
        declared_after: &[],
        stack_tags_before: &[("team", "platform"), ("env", "test")],
        stack_tags_after: &[("team", "payments")],
        out_of_band: &[("audit-scope", "pci")],
    },
];

/// The function name a row's template declares, and so the physical id the stack publishes.
fn function_name(row: &Row) -> String {
    format!("{}-fn", row.stack)
}

/// One row's template, at the stated source, timeout and declared tag set.
fn template(
    row: &Row,
    source: &str,
    timeout: i64,
    declared_tags: &[(&str, &str)],
) -> String {
    let mut properties = json!({
        "FunctionName": function_name(row),
        "Runtime": RUNTIME,
        "Handler": HANDLER,
        "Role": { "Fn::GetAtt": [ROLE_LOGICAL_ID, "Arn"] },
        "Timeout": timeout,
        "Code": { "ZipFile": source }
    });
    if !declared_tags.is_empty() {
        properties["Tags"] = Value::Array(
            declared_tags
                .iter()
                .map(|(key, value)| json!({ "Key": key, "Value": value }))
                .collect(),
        );
    }
    json!({
        "Resources": {
            ROLE_LOGICAL_ID: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": { "Service": "lambda.amazonaws.com" },
                            "Action": "sts:AssumeRole"
                        }]
                    }
                }
            },
            FUNCTION_LOGICAL_ID: {
                "Type": "AWS::Lambda::Function",
                "Properties": properties
            }
        }
    })
    .to_string()
}

/// The URI AWS Lambda's tagging calls address one function by.
fn tags_uri(arn: &str) -> String {
    format!("/2017-03-31/tags/{}", percent_encoded(arn))
}

/// `lambda:ListTags` on `arn`, as the map a client reads — through the one spelling of that
/// read this target has ([`crate::lambda_function_stack_tags::function_tags`]).
async fn held_tags(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (http_status, held) = function_tags(router, arn).await;
    assert_eq!(
        http_status, 200,
        "case {case:?}: lambda:ListTags({arn:?}) must answer 200, got {http_status}"
    );
    held
}

/// `lambda:TagResource`: put `tags` on the function `arn` names, outside the template.
async fn tag_out_of_band(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    tags: &[(&str, &str)],
) {
    let body = json!({
        "Tags": tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
            .collect::<serde_json::Map<String, Value>>()
    });
    let answered = lambda(
        router,
        "POST",
        &tags_uri(arn),
        body.to_string().as_bytes(),
        &[],
    )
    .await;
    assert!(
        (200..300).contains(&answered.status),
        "case {case:?}: lambda:TagResource({arn:?}) must be accepted, got {} {}",
        answered.status,
        answered.body
    );
}

/// What `GetFunctionConfiguration` reports for the function `name` right now.
async fn reported_configuration(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let answered = lambda(
        router,
        "GET",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &[],
        &[],
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: GetFunctionConfiguration({name:?}) must answer 200, got {} {}",
        answered.status, answered.body
    );
    answered.body
}

/// One reported text member of a configuration.
fn reported_text(configuration: &Value, member: &str) -> String {
    configuration
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Read the stack until it reports a status that is no longer in progress, and answer that
/// read's body.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let mut described = String::new();
    for _ in 0..POLL_ATTEMPTS {
        wait_for_the_transition().await;
        let (http_status, body) = describe_stack(router, stack).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: DescribeStacks must answer 200, got {http_status} {body}"
        );
        described = body;
        if !xml_text(&described, "StackStatus")
            .unwrap_or_default()
            .ends_with("_IN_PROGRESS")
        {
            break;
        }
    }
    described
}

/// Read a change set until its own creation has reached a status that is no longer pending,
/// and answer that read's body.
async fn settled_change_set(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    change_set: &str,
) -> String {
    let mut described = String::new();
    for _ in 0..POLL_ATTEMPTS {
        wait_for_the_transition().await;
        let (http_status, body) = describe_change_set(router, change_set, Some(stack)).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: DescribeChangeSet must answer 200, got {http_status} {body}"
        );
        described = body;
        if xml_text(&described, "Status").as_deref() != Some(change_set_status::CREATE_PENDING)
            && xml_text(&described, "Status").as_deref()
                != Some(change_set_status::CREATE_IN_PROGRESS)
        {
            break;
        }
    }
    described
}

/// The whole tag set the function must carry after the update: the stack-level tags the update
/// states, the declaration's own tags (which win a key collision, being the more specific
/// statement), the three records CloudFormation keeps, and every key set out of band that
/// none of those states.
fn expected_tags(row: &Row, stack_id: &str) -> BTreeMap<String, String> {
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in row.out_of_band {
        expected.insert((*key).to_string(), (*value).to_string());
    }
    for (key, value) in row.stack_tags_after {
        expected.insert((*key).to_string(), (*value).to_string());
    }
    for (key, value) in row.declared_after {
        expected.insert((*key).to_string(), (*value).to_string());
    }
    expected.insert(STACK_NAME_TAG.to_string(), row.stack.to_string());
    expected.insert(STACK_ID_TAG.to_string(), stack_id.to_string());
    expected.insert(
        LOGICAL_ID_TAG.to_string(),
        FUNCTION_LOGICAL_ID.to_string(),
    );
    expected
}

#[tokio::test]
async fn an_in_place_update_keeps_the_tags_cloudformation_never_applied() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let name = function_name(row);

        // The stack as it is created: the row's source, timeout and declared tags, under the
        // stack-level tags the create supplies.
        let created_template = template(
            row,
            row.source_before,
            row.timeout_before,
            row.declared_before,
        );
        let mut members = acknowledging_iam(&[]);
        members.extend(tag_members(row.stack_tags_before));
        let (http_status, created) =
            create_stack(&router, row.stack, &created_template, &members).await;
        assert_eq!(
            http_status, 200,
            "case {case:?}: CreateStack must be accepted, got {http_status} {created}"
        );
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {case:?}: the stack must deploy, got {described}"
        );
        let stack_id = xml_text(&described, "StackId")
            .unwrap_or_else(|| panic!("case {case:?}: the stack must report a StackId"));

        // The function AWS Lambda holds, by the ARN its own read reports for it — which is
        // what its tagging calls address.
        let configuration = reported_configuration(&router, case, &name).await;
        let arn = reported_text(&configuration, "FunctionArn");
        assert!(
            !arn.is_empty(),
            "case {case:?}: the created function must report a FunctionArn, got {configuration}"
        );
        let digest_before = reported_text(&configuration, "CodeSha256");

        // ...and the tags something OTHER than the template puts on it.
        tag_out_of_band(&router, case, &arn, row.out_of_band).await;
        let held = held_tags(&router, case, &arn).await;
        for (key, value) in row.out_of_band {
            assert_eq!(
                held.get(*key).map(String::as_str),
                Some(*value),
                "case {case:?}: the out-of-band tag {key:?} must be in force before the \
                 update, got {held:?}"
            );
        }

        // The update: the revised template under the stack tags the row states for it.
        let revised_template =
            template(row, row.source_after, row.timeout_after, row.declared_after);
        match row.via {
            Via::UpdateStack => {
                let mut members = acknowledging_iam(&[
                    member("StackName", row.stack),
                    member("TemplateBody", &revised_template),
                ]);
                members.extend(tag_members(row.stack_tags_after));
                let (http_status, body) = call(&router, "UpdateStack", &members).await;
                assert_eq!(
                    http_status, 200,
                    "case {case:?}: UpdateStack must be accepted, got {http_status} {body}"
                );
            }
            Via::ChangeSet => {
                let mut extra = acknowledging_iam(&[member("TemplateBody", &revised_template)]);
                extra.extend(tag_members(row.stack_tags_after));
                let change_set = format!("{}-cs", row.stack);
                let (http_status, body) =
                    create_change_set(&router, row.stack, &change_set, &extra).await;
                assert_eq!(
                    http_status, 200,
                    "case {case:?}: CreateChangeSet must be accepted, got {http_status} {body}"
                );
                // A change set is executable once its own creation has completed, which the
                // clock owes a moment after the call that started it.
                let planned = settled_change_set(&router, case, row.stack, &change_set).await;
                assert_eq!(
                    xml_text(&planned, "Status").as_deref(),
                    Some(change_set_status::CREATE_COMPLETE),
                    "case {case:?}: the plan must be ready to execute, got {planned}"
                );
                let (http_status, body) =
                    execute_change_set(&router, &change_set, Some(row.stack)).await;
                assert_eq!(
                    http_status, 200,
                    "case {case:?}: ExecuteChangeSet must be accepted, got {http_status} {body}"
                );
            }
        }
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::UPDATE_COMPLETE),
            "case {case:?}: the update must complete, got {described}"
        );

        // The function is the SAME one: its identity, and the ARN its tags are addressed by,
        // did not move.
        let configuration = reported_configuration(&router, case, &name).await;
        assert_eq!(
            reported_text(&configuration, "FunctionArn"),
            arn,
            "case {case:?}: an in-place update keeps the function's ARN, got {configuration}"
        );
        assert_eq!(
            configuration.get("Timeout").and_then(Value::as_i64),
            Some(row.timeout_after),
            "case {case:?}: expected the declared Timeout {}, got {configuration}",
            row.timeout_after
        );
        // ...and the declared code is the one in force: a package the update changed reports a
        // different digest, one it left alone the same.
        let digest_after = reported_text(&configuration, "CodeSha256");
        if row.source_after == row.source_before {
            assert_eq!(
                digest_after, digest_before,
                "case {case:?}: an update that restates the same source must leave the \
                 package digest where it was"
            );
        } else {
            assert_ne!(
                digest_after, digest_before,
                "case {case:?}: an update that states a different source must deploy a \
                 different package"
            );
        }

        // THE RULE: everything CloudFormation states is in force, and the keys it never
        // applied are still there.
        let expected = expected_tags(row, &stack_id);
        let held = held_tags(&router, case, &arn).await;
        assert_eq!(
            held, expected,
            "case {case:?}: after the update the function ({arn:?}) must carry {expected:?}, \
             got {held:?}"
        );
    }
}
