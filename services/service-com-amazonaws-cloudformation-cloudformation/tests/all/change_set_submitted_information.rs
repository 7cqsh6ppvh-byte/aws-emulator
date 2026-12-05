// SPDX-License-Identifier: CC0-1.0

//! What a change set CHANGES — the whole submitted information, not only the template's
//! `Resources` section — end to end over the awsQuery wire.
//!
//! RULE: a change set is answered "The submitted information didn't contain changes" only when
//! it would install NOTHING the stack does not already hold. Its resource half is the plan the
//! change set reports, resource by resource; the rest is the document the execution would
//! install BESIDE those resources — the outputs and the exports they publish, the description,
//! the metadata — together with the parameters, tags and topics the request would put in
//! force. A revision differing in any of them is a real change: the change set reaches
//! `CREATE_COMPLETE`, is offered for execution, and PREVIEWS no resource change when none of
//! the stack's resources move. This is the same reading `UpdateStack` gives its own no-op
//! refusal ("No updates are to be performed.").
//!
//! The rows span what the rule generalises over: WHICH section outside `Resources` differs
//! (an output's value, an output added, the whole `Outputs` section removed, an `Export` name
//! added, the description, the metadata), the two documents that are the SAME submission (the
//! identical body, and the same document written with different whitespace and member order),
//! and the control that moves a resource instead. One row is then EXECUTED, so what the
//! outputs-only plan installs is read back off the stack.

use serde_json::json;
use service_com_amazonaws_cloudformation_cloudformation::state::{status, NO_CHANGES_REASON};
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_lifecycle::{execute_change_set, settled_change_set};
use crate::stack_lifecycle::{
    call, create_stack, member, output_value, router_with_engine, settled_stack, xml_blocks,
    xml_text,
};

/// The name every row's change set is created under.
const PLAN: &str = "the-submitted-information";

/// The topic every row's template declares, so no row's plan moves a resource unless it says
/// so.
const TOPIC: &str = "submitted-information-topic";

/// The revision the stack holds before a row submits its own.
fn deployed() -> String {
    json!({
        "Description": "the revision the stack holds",
        "Metadata": {"Revision": "first"},
        "Resources": {
            "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
        },
        "Outputs": {"Published": {"Value": {"Ref": "Topic"}}},
    })
    .to_string()
}

/// One row: the revision submitted, and what the change set it creates must settle as.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The template the change set submits.
    revision: String,
    settles_in: &'static str,
    /// The `StatusReason` the change set must carry, or `None` for one that carries none.
    reason: Option<&'static str>,
    /// How many `ResourceChange` entries the plan must preview.
    changes: usize,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an output's value changed and nothing else",
            stack: "csinfo-output-value",
            revision: json!({
                "Description": "the revision the stack holds",
                "Metadata": {"Revision": "first"},
                "Resources": {
                    "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
                },
                "Outputs": {"Published": {"Value": "a value the stack does not hold"}},
            })
            .to_string(),
            settles_in: "CREATE_COMPLETE",
            reason: None,
            changes: 0,
        },
        Row {
            case: "a second output added",
            stack: "csinfo-output-added",
            revision: json!({
                "Description": "the revision the stack holds",
                "Metadata": {"Revision": "first"},
                "Resources": {
                    "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
                },
                "Outputs": {
                    "Published": {"Value": {"Ref": "Topic"}},
                    "Second": {"Value": "another output"},
                },
            })
            .to_string(),
            settles_in: "CREATE_COMPLETE",
            reason: None,
            changes: 0,
        },
        Row {
            case: "the whole Outputs section removed",
            stack: "csinfo-outputs-removed",
            revision: json!({
                "Description": "the revision the stack holds",
                "Metadata": {"Revision": "first"},
                "Resources": {
                    "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
                },
            })
            .to_string(),
            settles_in: "CREATE_COMPLETE",
            reason: None,
            changes: 0,
        },
        Row {
            case: "an Export name added to the output the stack already publishes",
            stack: "csinfo-export-added",
            revision: json!({
                "Description": "the revision the stack holds",
                "Metadata": {"Revision": "first"},
                "Resources": {
                    "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
                },
                "Outputs": {
                    "Published": {
                        "Value": {"Ref": "Topic"},
                        "Export": {"Name": "csinfo-export-added-name"},
                    },
                },
            })
            .to_string(),
            settles_in: "CREATE_COMPLETE",
            reason: None,
            changes: 0,
        },
        Row {
            case: "the description changed and nothing else",
            stack: "csinfo-description",
            revision: json!({
                "Description": "a description the stack does not hold",
                "Metadata": {"Revision": "first"},
                "Resources": {
                    "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
                },
                "Outputs": {"Published": {"Value": {"Ref": "Topic"}}},
            })
            .to_string(),
            settles_in: "CREATE_COMPLETE",
            reason: None,
            changes: 0,
        },
        Row {
            case: "the template metadata changed and nothing else",
            stack: "csinfo-metadata",
            revision: json!({
                "Description": "the revision the stack holds",
                "Metadata": {"Revision": "second"},
                "Resources": {
                    "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
                },
                "Outputs": {"Published": {"Value": {"Ref": "Topic"}}},
            })
            .to_string(),
            settles_in: "CREATE_COMPLETE",
            reason: None,
            changes: 0,
        },
        Row {
            case: "the very document the stack holds",
            stack: "csinfo-same-body",
            revision: deployed(),
            settles_in: "FAILED",
            reason: Some(NO_CHANGES_REASON),
            changes: 0,
        },
        Row {
            case: "the same document written with different whitespace and member order",
            stack: "csinfo-same-document",
            revision: concat!(
                "{\n  \"Outputs\" : { \"Published\" : { \"Value\" : { \"Ref\" : \"Topic\" } } },\n",
                "  \"Metadata\" : { \"Revision\" : \"first\" },\n",
                "  \"Resources\" : { \"Topic\" : { \"Properties\" : { \"TopicName\" : \"",
                "submitted-information-topic",
                "\" }, \"Type\" : \"AWS::SNS::Topic\" } },\n",
                "  \"Description\" : \"the revision the stack holds\"\n}"
            )
            .to_string(),
            settles_in: "FAILED",
            reason: Some(NO_CHANGES_REASON),
            changes: 0,
        },
        Row {
            case: "a resource property changed: the control that MOVES a resource",
            stack: "csinfo-resource-moved",
            revision: json!({
                "Description": "the revision the stack holds",
                "Metadata": {"Revision": "first"},
                "Resources": {
                    "Topic": {
                        "Type": "AWS::SNS::Topic",
                        "Properties": {"TopicName": TOPIC, "DisplayName": "moved"},
                    },
                },
                "Outputs": {"Published": {"Value": {"Ref": "Topic"}}},
            })
            .to_string(),
            settles_in: "CREATE_COMPLETE",
            reason: None,
            changes: 1,
        },
    ]
}

/// Deploy the revision the rows submit against, asserting the stack got there.
async fn deploy(router: &MultiServiceRouter, case: &str, stack: &str, template: &str) {
    let (code, body) = create_stack(router, stack, template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must be accepted, got {code} {body}"
    );
    let settled = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: the stack must complete before the plan is submitted, got {settled}"
    );
}

/// Create one change set over `revision`, asserting the call itself is accepted.
async fn plan(router: &MultiServiceRouter, case: &str, stack: &str, revision: &str) {
    let (code, body) = call(
        router,
        "CreateChangeSet",
        &[
            member("StackName", stack),
            member("ChangeSetName", PLAN),
            member("ChangeSetType", "UPDATE"),
            member("TemplateBody", revision),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateChangeSet must be accepted, got {code} {body}"
    );
}

#[tokio::test]
async fn a_change_set_is_no_changes_only_when_it_would_install_nothing_new() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = router_with_engine();
        deploy(&router, case, row.stack, &deployed()).await;
        plan(&router, case, row.stack, &row.revision).await;

        let described = settled_change_set(&router, &engine, PLAN, Some(row.stack)).await;
        let settled = xml_text(&described, "Status").unwrap_or_default();
        assert_eq!(
            settled, row.settles_in,
            "case {case:?}: expected the change set to settle {:?}, got {settled:?} {described}",
            row.settles_in
        );
        let reason = xml_text(&described, "StatusReason");
        assert_eq!(
            reason.as_deref(),
            row.reason,
            "case {case:?}: expected the reason {:?}, got {reason:?}",
            row.reason
        );
        let previewed = xml_blocks(&described, "ResourceChange").len();
        assert_eq!(
            previewed, row.changes,
            "case {case:?}: expected {} previewed resource change(s), got {previewed} \
             {described}",
            row.changes
        );
        // ...and a plan that is a change is OFFERED for execution, while one that is not is
        // never executable.
        let execution = xml_text(&described, "ExecutionStatus").unwrap_or_default();
        let expected_execution = if row.settles_in == "FAILED" {
            "UNAVAILABLE"
        } else {
            "AVAILABLE"
        };
        assert_eq!(
            execution, expected_execution,
            "case {case:?}: expected the execution status {expected_execution:?}, got \
             {execution:?}"
        );
    }
}

#[tokio::test]
async fn executing_an_outputs_only_change_set_installs_the_outputs_it_previewed() {
    let case = "an outputs-only plan, executed";
    let (router, engine) = router_with_engine();
    deploy(&router, case, "csinfo-executed", &deployed()).await;
    let revision = json!({
        "Description": "the revision the stack holds",
        "Metadata": {"Revision": "first"},
        "Resources": {
            "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"TopicName": TOPIC}},
        },
        "Outputs": {
            "Published": {"Value": "the value the execution installs"},
            "Added": {"Value": "an output the stack did not report"},
        },
    })
    .to_string();
    plan(&router, case, "csinfo-executed", &revision).await;
    let described = settled_change_set(&router, &engine, PLAN, Some("csinfo-executed")).await;
    assert_eq!(
        xml_text(&described, "Status").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: the outputs-only plan must be executable, got {described}"
    );

    let (code, body) = execute_change_set(&router, PLAN, Some("csinfo-executed")).await;
    assert_eq!(
        code, 200,
        "case {case:?}: ExecuteChangeSet must be accepted, got {code} {body}"
    );
    let settled = settled_stack(&router, case, "csinfo-executed").await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::UPDATE_COMPLETE),
        "case {case:?}: the executed plan must complete the update, got {settled}"
    );
    // The outputs the plan carried are the ones the stack now reports — read back through
    // `DescribeStacks`, which is where a client sees them.
    assert_eq!(
        output_value(&settled, "Published").as_deref(),
        Some("the value the execution installs"),
        "case {case:?}: expected the output the plan installed, got {settled}"
    );
    assert_eq!(
        output_value(&settled, "Added").as_deref(),
        Some("an output the stack did not report"),
        "case {case:?}: expected the output the plan added, got {settled}"
    );
}
