// SPDX-License-Identifier: CC0-1.0

//! EXECUTING a change set that was expanded over a hierarchy — end to end over the awsQuery
//! wire, with the child's resources read back in the service that owns them.
//!
//! RULE: a change set created with `IncludeNestedStacks` ("creates a change set for the all
//! nested stacks specified in the template") plans the whole hierarchy, and executing the ROOT
//! change set CARRIES OUT that plan at every level — the child stack is updated through its own
//! stack operation, a child resource the plan previewed as a plain `Modify` is changed IN PLACE
//! in the service that owns it (so the resource keeps the physical id it had), and the parent
//! settles in the completed status of the operation it opened. Nothing about a previewed
//! in-place change rolls the hierarchy back, so no stack of it reports a `*_ROLLBACK_*` status.
//!
//! The rows differ along what the rule generalises over: HOW the revision reaches the root
//! change set (the stack's own template reused with a new parameter value, and a body the
//! request submits), the DEPTH the applied change reaches (a child of the root, and a
//! grandchild one level below it), and WHICH previewed property the execution applies (two
//! different properties that are settable on a live topic).
//!
//! Each level's child template is a real Amazon S3 object a client's own `PutObject` staged,
//! read through the same `TemplateURL` the declaration states — the path `cdk deploy` and
//! `aws cloudformation package` take.
//!
//! Nothing is waited out: every status this emulator makes due at an instant is polled for
//! until it holds.

use serde_json::json;

use crate::change_set_lifecycle::{
    create_change_set, describe_change_set, execute_change_set, settle_the_store,
};
use crate::harness::{
    call, create_stack, member, router_with_engine, stack_event_reasons, xml_blocks, xml_text,
    REGION,
};
use crate::nested_stacks::{staged_url, STACK_RESOURCE_TYPE};
use crate::stack_lifecycle::sns;
use crate::template_by_reference::{create_staging_bucket, stage};
use service_com_amazonaws_cloudformation_cloudformation::state::{
    change_action, change_set_status, status,
};
use smithy_server_runtime::MultiServiceRouter;

/// The logical id of the topic at the bottom of every hierarchy here.
const LEAF_LOGICAL_ID: &str = "LeafTopic";

/// The logical id the ROOT stack declares its nested stack under.
const CHILD_LOGICAL_ID: &str = "Child";

/// The parameter the root template takes the child's template URL as.
const CHILD_URL_PARAMETER: &str = "ChildTemplateUrl";

/// The parameter every level passes the leaf topic's name down through, so the topic the
/// hierarchy deploys keeps one name across both revisions and the change is a property change
/// rather than a replacement.
const TOPIC_NAME_PARAMETER: &str = "TopicName";

/// Which property a row has the hierarchy change. Both are settable on a live topic
/// (`SetTopicAttributesInput$AttributeName` documents `DisplayName` and `TracingConfig` among
/// the names it writes), so the previewed change is an in-place `Modify` and no replacement.
#[derive(Clone, Copy)]
enum Watched {
    DisplayName,
    TracingConfig,
}

impl Watched {
    /// The topic attribute the owning service reports the property as.
    fn attribute(self) -> &'static str {
        match self {
            Watched::DisplayName => "DisplayName",
            Watched::TracingConfig => "TracingConfig",
        }
    }

    /// The value the deployed revision declares, and the one the planned revision declares.
    ///
    /// The tracing values are the pair SNS defines ("By default TracingConfig is set to
    /// PassThrough … If set to Active").
    fn values(self) -> (&'static str, &'static str) {
        match self {
            Watched::DisplayName => ("the revision in force", "the revision the plan carried"),
            Watched::TracingConfig => ("PassThrough", "Active"),
        }
    }
}

/// The leaf template: one topic, named by the parameter the stack above passes down, carrying
/// the watched property at the value this revision declares.
fn leaf_template(watched: Watched, value: &str) -> String {
    json!({
        "Parameters": {TOPIC_NAME_PARAMETER: {"Type": "String"}},
        "Resources": {
            LEAF_LOGICAL_ID: {
                "Type": "AWS::SNS::Topic",
                "Properties": {
                    "TopicName": {"Ref": TOPIC_NAME_PARAMETER},
                    watched.attribute(): value,
                },
            }
        },
    })
    .to_string()
}

/// A template whose one resource is a nested stack at `template_url`, passing the topic name
/// it was given straight down — the shape of every level between the root and the leaf.
fn wrapping_template(logical_id: &str, template_url: &str) -> String {
    json!({
        "Parameters": {TOPIC_NAME_PARAMETER: {"Type": "String"}},
        "Resources": {
            logical_id: {
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {
                    "TemplateURL": template_url,
                    "Parameters": {TOPIC_NAME_PARAMETER: {"Ref": TOPIC_NAME_PARAMETER}},
                },
            }
        },
    })
    .to_string()
}

/// The root template: one nested stack whose `TemplateURL` is a PARAMETER's value, which is
/// how a hierarchy whose child revisions are chosen by parameter is written.
fn root_template() -> String {
    json!({
        "Parameters": {
            CHILD_URL_PARAMETER: {"Type": "String"},
            TOPIC_NAME_PARAMETER: {"Type": "String"},
        },
        "Resources": {
            CHILD_LOGICAL_ID: {
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {
                    "TemplateURL": {"Ref": CHILD_URL_PARAMETER},
                    "Parameters": {TOPIC_NAME_PARAMETER: {"Ref": TOPIC_NAME_PARAMETER}},
                },
            }
        },
    })
    .to_string()
}

/// The `Parameters` members an SDK sends for the values a row states.
fn parameters(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .enumerate()
        .flat_map(|(index, (key, value))| {
            let position = index + 1;
            [
                member(&format!("Parameters.member.{position}.ParameterKey"), key),
                member(
                    &format!("Parameters.member.{position}.ParameterValue"),
                    value,
                ),
            ]
        })
        .collect()
}

/// The `ResourceChange` block one change set reports for `logical_id`.
fn resource_change(xml: &str, logical_id: &str) -> String {
    xml_blocks(xml, "ResourceChange")
        .into_iter()
        .find(|change| xml_text(change, "LogicalResourceId").as_deref() == Some(logical_id))
        .unwrap_or_default()
}

/// The `PhysicalResourceId` a stack reports for one of its resources.
async fn physical_id(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
    logical_id: &str,
) -> String {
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
        "case {case:?}: DescribeStackResource({stack}, {logical_id}) must answer 200, got \
         {code} {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// The attribute Amazon SNS holds for the topic at `arn` — the owning service's own read,
/// which is what says whether the previewed change was really applied.
async fn topic_attribute(
    case: &str,
    router: &MultiServiceRouter,
    arn: &str,
    attribute: &str,
) -> String {
    let (code, body) = sns(router, "GetTopicAttributes", &[("TopicArn", arn)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetTopicAttributes({arn}) must answer 200, got {code} {body}"
    );
    xml_blocks(&body, "entry")
        .iter()
        .find(|entry| xml_text(entry, "key").as_deref() == Some(attribute))
        .and_then(|entry| xml_text(entry, "value"))
        .unwrap_or_default()
}

/// Settle every transition this store owes and answer the status each stack of one hierarchy
/// reports, once none of them is still in flight.
///
/// A hierarchy settles one level per transition, so the CONDITION is polled for.
async fn settled_hierarchy(
    case: &str,
    router: &MultiServiceRouter,
    engine: &::std::sync::Arc<engine::InMemoryEngine>,
    prefix: &str,
) -> Vec<(String, String)> {
    for _ in 0..512 {
        settle_the_store(router, engine).await;
        let (code, body) = call(router, "ListStacks", &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: ListStacks must answer 200, got {code} {body}"
        );
        let hierarchy: Vec<(String, String)> = xml_blocks(&body, "member")
            .iter()
            .map(|summary| {
                (
                    xml_text(summary, "StackName").unwrap_or_default(),
                    xml_text(summary, "StackStatus").unwrap_or_default(),
                )
            })
            .filter(|(name, _)| name.starts_with(prefix))
            .collect();
        if !hierarchy.is_empty()
            && hierarchy
                .iter()
                .all(|(_, reported)| !reported.ends_with("_IN_PROGRESS"))
        {
            return hierarchy;
        }
    }
    panic!("case {case:?}: the hierarchy under {prefix} never settled");
}

/// The `ResourceChange` the hierarchy's plan carries for the LEAF topic, reached by walking
/// the nested change sets down from the root: each level's change on a nested stack names the
/// change set of the level below it (`ResourceChange$ChangeSetId`, "the change set ID of the
/// nested change set").
async fn previewed_leaf_change(
    case: &str,
    router: &MultiServiceRouter,
    root_plan: &str,
) -> String {
    let mut plan = root_plan.to_string();
    for _ in 0..8 {
        let leaf = resource_change(&plan, LEAF_LOGICAL_ID);
        if !leaf.is_empty() {
            return leaf;
        }
        let nested = xml_blocks(&plan, "ResourceChange")
            .iter()
            .filter(|change| {
                xml_text(change, "ResourceType").as_deref() == Some(STACK_RESOURCE_TYPE)
            })
            .find_map(|change| xml_text(change, "ChangeSetId"))
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a nested change set to walk into, got {plan}")
            });
        let (code, body) = describe_change_set(router, &nested, None).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeChangeSet({nested}) must answer 200, got {code} {body}"
        );
        assert_eq!(
            xml_text(&body, "Status").as_deref(),
            Some(change_set_status::CREATE_COMPLETE),
            "case {case:?}: every nested change set of the hierarchy must complete, got {body}"
        );
        plan = body;
    }
    panic!("case {case:?}: the hierarchy's plan never reached the leaf topic");
}

/// The ARN of the topic the LEAF stack of the hierarchy declares, read off the resource
/// records of the stacks the hierarchy is made of.
async fn leaf_topic_arn(
    case: &str,
    router: &MultiServiceRouter,
    hierarchy: &[(String, String)],
) -> String {
    for (name, _) in hierarchy {
        let (code, body) = call(
            router,
            "DescribeStackResources",
            &[member("StackName", name)],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStackResources({name}) must answer 200, got {code} {body}"
        );
        let found = xml_blocks(&body, "member")
            .iter()
            .find(|entry| {
                xml_text(entry, "LogicalResourceId").as_deref() == Some(LEAF_LOGICAL_ID)
            })
            .and_then(|entry| xml_text(entry, "PhysicalResourceId"));
        if let Some(arn) = found {
            return arn;
        }
    }
    panic!("case {case:?}: no stack of {hierarchy:?} holds the leaf topic");
}

/// One row: how deep the hierarchy is, which property changes, and how the revision reaches
/// the root change set.
struct Row {
    case: &'static str,
    /// The root stack's name, which every stack of its hierarchy is named under and which the
    /// row's staged keys are prefixed with.
    stack: &'static str,
    /// How many `AWS::CloudFormation::Stack` levels sit between the root stack and the topic:
    /// 1 is a child of the root, 2 a grandchild.
    depth: usize,
    watched: Watched,
    /// Whether the root change set SUBMITS a body of its own naming the revised child URL as
    /// text, rather than reusing the stack's template and passing that URL as a parameter
    /// value (`UsePreviousTemplate`).
    submits_body: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a child's in-place property, the root's template reused and the revised \
                   child URL passed as a parameter",
            stack: "nested-exec-reused",
            depth: 1,
            watched: Watched::DisplayName,
            submits_body: false,
        },
        Row {
            case: "another in-place property, the root's own body submitted naming the \
                   revised child URL",
            stack: "nested-exec-submitted",
            depth: 1,
            watched: Watched::TracingConfig,
            submits_body: true,
        },
        Row {
            case: "a grandchild's in-place property, two levels below the root",
            stack: "nested-exec-grandchild",
            depth: 2,
            watched: Watched::DisplayName,
            submits_body: false,
        },
    ]
}

/// The S3 key one revision of one level is staged under; level 0 is the leaf.
fn key(row: &Row, level: usize, revised: bool) -> String {
    let revision = if revised { "revised" } else { "deployed" };
    format!("{}/{level}-{revision}.json", row.stack)
}

/// Stage both revisions of every level of one row's hierarchy, and answer the two
/// `TemplateURL`s the ROOT addresses the level below it by: the deployed one and the revised
/// one.
async fn stage_the_hierarchy(router: &MultiServiceRouter, row: &Row) -> (String, String) {
    let (deployed, revised) = row.watched.values();
    stage(
        router,
        &key(row, 0, false),
        &leaf_template(row.watched, deployed),
    )
    .await;
    stage(
        router,
        &key(row, 0, true),
        &leaf_template(row.watched, revised),
    )
    .await;
    // Every level above the leaf WRAPS the one below it. Only the leaf's two revisions differ
    // in a property, so a level above it differs exactly by the URL it addresses the level
    // below with — which is what makes each level's own change a plain `Modify` of a nested
    // stack.
    for level in 1..row.depth {
        for revised in [false, true] {
            stage(
                router,
                &key(row, level, revised),
                &wrapping_template(
                    &format!("Level{level}"),
                    &staged_url(&key(row, level - 1, revised)),
                ),
            )
            .await;
        }
    }
    (
        staged_url(&key(row, row.depth - 1, false)),
        staged_url(&key(row, row.depth - 1, true)),
    )
}

/// RULE (above): executing the root change set of a hierarchy applies the nested change it
/// previewed, in place, and completes.
#[tokio::test]
async fn executing_a_hierarchys_change_set_applies_the_previewed_child_change() {
    let (router, engine) = router_with_engine();
    create_staging_bucket(&router).await;

    for row in rows() {
        let case = row.case;
        let topic = format!("{}-topic", row.stack);
        let (deployed_url, revised_url) = stage_the_hierarchy(&router, &row).await;
        let attribute = row.watched.attribute();
        let (deployed_value, revised_value) = row.watched.values();

        // The hierarchy is deployed first, with the leaf's deployed revision in force.
        let (code, body) = create_stack(
            &router,
            row.stack,
            &root_template(),
            &parameters(&[
                (CHILD_URL_PARAMETER, &deployed_url),
                (TOPIC_NAME_PARAMETER, &topic),
            ]),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the root stack must be created, got {code} {body}"
        );
        let settled = settled_hierarchy(case, &router, &engine, row.stack).await;
        assert!(
            settled
                .iter()
                .all(|(_, reported)| reported == status::CREATE_COMPLETE),
            "case {case:?}: every stack of the hierarchy must deploy, got {settled:?} with the \
             events {:?}",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        assert_eq!(
            settled.len(),
            row.depth + 1,
            "case {case:?}: expected one stack per level of the hierarchy, got {settled:?}"
        );

        // What the hierarchy holds BEFORE the change set: the topic's identity, the nested
        // stack's identity, and the value of the watched property where it lives.
        let child_before = physical_id(case, &router, row.stack, CHILD_LOGICAL_ID).await;
        let topic_before = leaf_topic_arn(case, &router, &settled).await;
        let held = topic_attribute(case, &router, &topic_before, attribute).await;
        assert_eq!(
            held, deployed_value,
            "case {case:?}: expected Amazon SNS to hold the deployed {attribute}, got {held:?}"
        );

        // The root change set, expanded over the hierarchy.
        let change_set = format!("{}-set", row.stack);
        let revision = if row.submits_body {
            [
                vec![member(
                    "TemplateBody",
                    &wrapping_template(CHILD_LOGICAL_ID, &revised_url),
                )],
                parameters(&[(TOPIC_NAME_PARAMETER, &topic)]),
            ]
            .concat()
        } else {
            [
                vec![member("UsePreviousTemplate", "true")],
                parameters(&[
                    (CHILD_URL_PARAMETER, &revised_url),
                    (TOPIC_NAME_PARAMETER, &topic),
                ]),
            ]
            .concat()
        };
        let members = [
            vec![
                member("ChangeSetType", "UPDATE"),
                member("IncludeNestedStacks", "true"),
            ],
            revision,
        ]
        .concat();
        let (code, body) = create_change_set(&router, row.stack, &change_set, &members).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateChangeSet must be accepted, got {code} {body}"
        );
        settle_the_store(&router, &engine).await;
        let (code, planned) = describe_change_set(&router, &change_set, Some(row.stack)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeChangeSet must answer 200, got {code} {planned}"
        );
        assert_eq!(
            xml_text(&planned, "Status").as_deref(),
            Some(change_set_status::CREATE_COMPLETE),
            "case {case:?}: the root change set must complete, got {planned}"
        );
        // What the plan PREVIEWS at the bottom of the hierarchy: the leaf topic, modified in
        // place, with no replacement.
        let previewed = previewed_leaf_change(case, &router, &planned).await;
        assert_eq!(
            xml_text(&previewed, "Action").as_deref(),
            Some(change_action::MODIFY),
            "case {case:?}: expected the leaf topic previewed as a Modify, got {previewed}"
        );
        assert_eq!(
            xml_text(&previewed, "Replacement").as_deref(),
            Some("False"),
            "case {case:?}: expected an in-place change previewed, got {previewed}"
        );

        // Executing the ROOT change set carries that plan out, at every level.
        let (code, body) = execute_change_set(&router, &change_set, Some(row.stack)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: ExecuteChangeSet must be accepted, got {code} {body}"
        );
        let settled = settled_hierarchy(case, &router, &engine, row.stack).await;
        let root = settled
            .iter()
            .find(|(name, _)| name == row.stack)
            .map(|(_, reported)| reported.clone())
            .unwrap_or_default();
        assert_eq!(
            root,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the root stack to complete its update, got {root:?} with \
             the hierarchy {settled:?} and the events {:?}",
            stack_event_reasons(&router, REGION, row.stack).await
        );
        assert!(
            settled
                .iter()
                .all(|(_, reported)| !reported.contains("ROLLBACK")),
            "case {case:?}: a previewed in-place change rolls nothing back, got {settled:?}"
        );

        // ...and the change really LANDED: the owning service holds the revised property, on
        // the same topic, and the nested stack is the same stack it was.
        let applied = topic_attribute(case, &router, &topic_before, attribute).await;
        assert_eq!(
            applied, revised_value,
            "case {case:?}: expected Amazon SNS to hold the revised {attribute}, got \
             {applied:?}"
        );
        let child_after = physical_id(case, &router, row.stack, CHILD_LOGICAL_ID).await;
        assert_eq!(
            child_after, child_before,
            "case {case:?}: an in-place child change replaces no stack, got {child_after:?} \
             against {child_before:?}"
        );
        let topic_after = leaf_topic_arn(case, &router, &settled).await;
        assert_eq!(
            topic_after, topic_before,
            "case {case:?}: an in-place property change replaces no topic, got \
             {topic_after:?} against {topic_before:?}"
        );
    }
}
