// SPDX-License-Identifier: CC0-1.0

//! The LINKAGE a nested change-set hierarchy reports on every stack it reaches, end to end
//! over the awsQuery wire.
//!
//! RULE: a change set created by expanding a hierarchy (`IncludeNestedStacks`) belongs to that
//! hierarchy wherever it is read. `ChangeSetSummary` carries `ParentChangeSetId` and
//! `RootChangeSetId` exactly as `DescribeChangeSet` does, so `ListChangeSets` on a nested
//! stack reports the change set it holds naming the change set it was expanded from and the
//! one at the top of the hierarchy, while a change set a request named directly is at the top
//! of its own and names neither. The two reads of one record cannot disagree: the summary is a
//! projection of the record the full read reports.
//!
//! Discarding the hierarchy is the same relation read backwards: `DeleteChangeSet` on the root
//! "will delete all change sets that belong to the stacks hierarchy", after which no nested
//! stack lists one and a read by its id is answered as a change set this service does not
//! hold.
//!
//! The rows differ along what the rule generalises over: how DEEP in the hierarchy the nested
//! stack sits — the first level below the root, whose parent IS the root, and the second,
//! whose parent is another nested change set while its root is still the root's.

use serde_json::json;

use crate::change_set_lifecycle::{create_change_set, describe_change_set, settle_the_store};
use crate::harness::{
    call, create_stack, member, physical_resource_id, refusal, router_with_engine, xml_blocks,
    xml_text,
};
use crate::nested_stacks::{staged_url, STACK_RESOURCE_TYPE};
use crate::template_by_reference::{create_staging_bucket, stage};
use service_com_amazonaws_cloudformation_cloudformation::state::{
    change_action, change_set_status, status,
};
use smithy_server_runtime::MultiServiceRouter;

/// The objects each template of the tree is staged under: one child, and two revisions of the
/// grandchild, so the change set plans a change at the deepest level.
const CHILD_KEY: &str = "cs-tree/child.json";
const GRAND_V1_KEY: &str = "cs-tree/grand-v1.json";
const GRAND_V2_KEY: &str = "cs-tree/grand-v2.json";

/// The stack the tree is rooted at, and the name the change set is created under.
const ROOT_STACK: &str = "cs-tree-root";
const ROOT_CHANGE_SET: &str = "cs-tree-root-set";

/// The logical ids the tree is declared with: the root's nested stack, the child's own nested
/// stack, and the two resources the grandchild's revisions declare.
const CHILD: &str = "Child";
const GRAND: &str = "Grand";
const FIRST_HANDLE: &str = "G1";
const ADDED_HANDLE: &str = "G2";

/// The parameter the grandchild's template is addressed through, which is what lets the change
/// set repoint the deepest level without any template text changing.
const GRAND_URL: &str = "GrandUrl";

/// The type the grandchild declares its resources as: it publishes no property at all, so a
/// revision that adds one adds a resource and nothing else.
const HANDLE_TYPE: &str = "AWS::CloudFormation::WaitConditionHandle";

/// The root: one nested stack, which it passes the grandchild's location down to.
fn root_template() -> String {
    json!({
        "Parameters": {GRAND_URL: {"Type": "String"}},
        "Resources": {
            CHILD: {
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {
                    "TemplateURL": staged_url(CHILD_KEY),
                    "Parameters": {GRAND_URL: {"Ref": GRAND_URL}}
                }
            }
        }
    })
    .to_string()
}

/// The middle level: one nested stack of its own, addressed by the value passed down.
fn child_template() -> String {
    json!({
        "Parameters": {GRAND_URL: {"Type": "String"}},
        "Resources": {
            GRAND: {
                "Type": STACK_RESOURCE_TYPE,
                "Properties": {"TemplateURL": {"Ref": GRAND_URL}}
            }
        }
    })
    .to_string()
}

/// The deepest level, in the revision in force and in the one the change set plans: the second
/// revision declares one resource more, which is the change the hierarchy's deepest plan
/// reports.
fn grand_template(handles: &[&str]) -> String {
    let resources: serde_json::Map<String, serde_json::Value> = handles
        .iter()
        .map(|handle| ((*handle).to_string(), json!({"Type": HANDLE_TYPE})))
        .collect();
    json!({"Resources": resources}).to_string()
}

/// The `Parameters` members an SDK sends for one value.
fn grand_url_parameter(key: &str) -> Vec<(String, String)> {
    vec![
        member("Parameters.member.1.ParameterKey", GRAND_URL),
        member("Parameters.member.1.ParameterValue", &staged_url(key)),
    ]
}

/// Settle every transition the store owes and read `stack` again, until it reports a status no
/// operation is in flight in: a hierarchy settles one level per transition, so what is waited
/// for is the CONDITION rather than a span of the clock.
async fn settled_stack(
    case: &str,
    router: &MultiServiceRouter,
    engine: &::std::sync::Arc<engine::InMemoryEngine>,
    stack: &str,
) -> String {
    for _ in 0..64 {
        settle_the_store(router, engine).await;
        let (code, body) = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeStacks({stack}) must answer 200, got {code} {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return reported;
        }
    }
    panic!("case {case:?}: the stack {stack} never settled");
}

/// The `ResourceChange` block one change set reports for `logical_id`.
fn resource_change(xml: &str, logical_id: &str) -> String {
    xml_blocks(xml, "ResourceChange")
        .into_iter()
        .find(|change| xml_text(change, "LogicalResourceId").as_deref() == Some(logical_id))
        .unwrap_or_default()
}

/// Every `ChangeSetSummary` `ListChangeSets` reports for one stack, as the four members this
/// rule is about: the change set's id, the stack it plans for, and the hierarchy it belongs to.
async fn listed_change_sets(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
) -> Vec<(String, String, Option<String>, Option<String>)> {
    let (code, body) = call(router, "ListChangeSets", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: ListChangeSets({stack}) must answer 200, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .map(|entry| {
            (
                xml_text(entry, "ChangeSetId").unwrap_or_default(),
                xml_text(entry, "StackId").unwrap_or_default(),
                xml_text(entry, "ParentChangeSetId"),
                xml_text(entry, "RootChangeSetId"),
            )
        })
        .collect()
}

/// One row: a nested stack of the hierarchy, the change set it holds, and the linkage both
/// reads of that change set must report.
struct Row {
    case: &'static str,
    stack_id: String,
    change_set_id: String,
    parent_change_set_id: String,
    root_change_set_id: String,
}

#[tokio::test]
async fn every_stack_of_a_hierarchy_lists_its_change_sets_linkage() {
    let (router, engine) = router_with_engine();
    create_staging_bucket(&router).await;
    stage(&router, CHILD_KEY, &child_template()).await;
    stage(&router, GRAND_V1_KEY, &grand_template(&[FIRST_HANDLE])).await;
    stage(
        &router,
        GRAND_V2_KEY,
        &grand_template(&[FIRST_HANDLE, ADDED_HANDLE]),
    )
    .await;

    const CASE: &str = "a parent, child and grandchild deployed from the staged templates";
    let (code, body) = create_stack(
        &router,
        ROOT_STACK,
        &root_template(),
        &grand_url_parameter(GRAND_V1_KEY),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: CreateStack must answer 200, got {code} {body}"
    );
    let created = settled_stack(CASE, &router, &engine, ROOT_STACK).await;
    assert_eq!(
        created,
        status::CREATE_COMPLETE,
        "case {CASE:?}: expected the whole tree deployed, got {created:?}"
    );
    let child_stack = physical_resource_id(&router, CASE, ROOT_STACK, CHILD).await;
    let grand_stack = physical_resource_id(&router, CASE, &child_stack, GRAND).await;

    // The change set the hierarchy is expanded from: the revision in force, deployed with the
    // deepest level repointed at its second revision.
    let members = [
        vec![
            member("ChangeSetType", "UPDATE"),
            member("IncludeNestedStacks", "true"),
            member("UsePreviousTemplate", "true"),
        ],
        grand_url_parameter(GRAND_V2_KEY),
    ]
    .concat();
    let (code, body) =
        create_change_set(&router, ROOT_STACK, ROOT_CHANGE_SET, &members).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: CreateChangeSet must answer 200, got {code} {body}"
    );
    let root_change_set_id = xml_text(&body, "Id").unwrap_or_default();
    settle_the_store(&router, &engine).await;

    let (code, root) = describe_change_set(&router, ROOT_CHANGE_SET, Some(ROOT_STACK)).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: DescribeChangeSet(root) must answer 200, got {code} {root}"
    );
    assert_eq!(
        xml_text(&root, "Status").as_deref(),
        Some(change_set_status::CREATE_COMPLETE),
        "case {CASE:?}: expected the root change set created, got {root}"
    );
    let child_change_set_id = xml_text(&resource_change(&root, CHILD), "ChangeSetId")
        .unwrap_or_default();
    assert!(
        !child_change_set_id.is_empty(),
        "case {CASE:?}: expected the root's nested-stack change to name a change set, got {root}"
    );
    let (code, child) = describe_change_set(&router, &child_change_set_id, None).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: DescribeChangeSet(child) must answer 200, got {code} {child}"
    );
    let grand_change_set_id = xml_text(&resource_change(&child, GRAND), "ChangeSetId")
        .unwrap_or_default();
    assert!(
        !grand_change_set_id.is_empty(),
        "case {CASE:?}: expected the child's nested-stack change to name a change set, got \
         {child}"
    );

    // The deepest plan is the grandchild's own: the resource its second revision adds.
    let (code, grand) = describe_change_set(&router, &grand_change_set_id, None).await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: DescribeChangeSet(grand) must answer 200, got {code} {grand}"
    );
    assert_eq!(
        xml_text(&resource_change(&grand, ADDED_HANDLE), "Action").as_deref(),
        Some(change_action::ADD),
        "case {CASE:?}: expected the grandchild's own added resource planned, got {grand}"
    );

    let rows = vec![
        Row {
            case: "the first level below the root, whose parent is the root",
            stack_id: child_stack.clone(),
            change_set_id: child_change_set_id.clone(),
            parent_change_set_id: root_change_set_id.clone(),
            root_change_set_id: root_change_set_id.clone(),
        },
        Row {
            case: "the second level, whose parent is the level above it",
            stack_id: grand_stack.clone(),
            change_set_id: grand_change_set_id.clone(),
            parent_change_set_id: child_change_set_id.clone(),
            root_change_set_id: root_change_set_id.clone(),
        },
    ];

    for row in &rows {
        let case = row.case;
        // Both reads of one record report the same hierarchy.
        let (code, described) = describe_change_set(&router, &row.change_set_id, None).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeChangeSet must answer 200, got {code} {described}"
        );
        assert_eq!(
            (
                xml_text(&described, "StackId"),
                xml_text(&described, "ParentChangeSetId"),
                xml_text(&described, "RootChangeSetId"),
            ),
            (
                Some(row.stack_id.clone()),
                Some(row.parent_change_set_id.clone()),
                Some(row.root_change_set_id.clone()),
            ),
            "case {case:?}: expected the described change set on {} naming the hierarchy, got \
             {described}",
            row.stack_id
        );
        let listed = listed_change_sets(case, &router, &row.stack_id).await;
        assert_eq!(
            listed,
            vec![(
                row.change_set_id.clone(),
                row.stack_id.clone(),
                Some(row.parent_change_set_id.clone()),
                Some(row.root_change_set_id.clone()),
            )],
            "case {case:?}: expected ListChangeSets({}) to repeat the linkage, got {listed:?}",
            row.stack_id
        );
    }

    // ...and the change set the REQUEST named is at the top of its own hierarchy, so the stack
    // it plans for lists it naming neither a parent nor a root.
    let listed_root = listed_change_sets(CASE, &router, ROOT_STACK).await;
    assert_eq!(
        listed_root
            .iter()
            .map(|(id, _, parent, root)| (id.clone(), parent.clone(), root.clone()))
            .collect::<Vec<_>>(),
        vec![(root_change_set_id.clone(), None, None)],
        "case {CASE:?}: expected the root's own summary to name no hierarchy, got {listed_root:?}"
    );

    // Discarding the root discards the hierarchy: no nested stack lists a change set any more,
    // and a read by a nested id is answered as a change set this service does not hold.
    let (code, body) = call(
        &router,
        "DeleteChangeSet",
        &[member("ChangeSetName", &root_change_set_id)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {CASE:?}: DeleteChangeSet(root) must answer 200, got {code} {body}"
    );
    for row in &rows {
        let case = row.case;
        let listed = listed_change_sets(case, &router, &row.stack_id).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected {} to list no change set after the root was deleted, got \
             {listed:?}",
            row.stack_id
        );
        let (code, body) = describe_change_set(&router, &row.change_set_id, None).await;
        assert_eq!(
            (code, refusal(&body)),
            (
                404,
                (
                    "ChangeSetNotFound".to_string(),
                    format!("ChangeSet [{}] does not exist", row.change_set_id),
                ),
            ),
            "case {case:?}: expected the discarded nested change set to be answered as absent, \
             got {code} {body}"
        );
    }
}
