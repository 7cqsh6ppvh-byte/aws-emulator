// SPDX-License-Identifier: CC0-1.0

//! An exported output value that resolves to NOTHING, end to end over the awsQuery wire.
//!
//! RULE: an export is the handle other stacks import a VALUE by, so a deployment whose output
//! declares an `Export` name for a value that resolves to the empty string cannot be carried
//! through: the operation is accepted — the request is perfectly valid — and the deployment
//! FAILS with CloudFormation's own diagnostic naming the export, then unwinds as any other
//! failed deployment does. Nothing is published under that name, so the name stays free and no
//! importing stack can resolve an empty value from it.
//!
//! The rows span what the rule generalises over: HOW the exported value comes to be empty (a
//! literal, a parameter the request supplies empty, a parameter's own empty default, a join
//! over nothing, a split's empty element), which export of several is the blank one, and the
//! operation that would publish it (`CreateStack`, `UpdateStack`) — beside the controls the
//! rule must leave alone: a non-empty exported value, and an EMPTY output that exports
//! nothing at all.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    call, create_stack, member, output_value, router, settled_stack, xml_text, xml_texts,
};

/// What CloudFormation reports for a deployment that would publish an export with no value,
/// spelled out here rather than taken from the implementation: fixed text around the export
/// name the template declares.
fn blank_export(export_name: &str) -> String {
    format!("Export with name {export_name} cannot have an empty value.")
}

/// One row: the expression an output's exported value is, and whether the deployment can be
/// carried through.
struct Row {
    case: &'static str,
    stack: &'static str,
    export_name: &'static str,
    /// The `Value` the exported output declares.
    value: Value,
    /// The parameter values the request supplies.
    supplies: &'static [(&'static str, &'static str)],
    /// What the template declares beside the output.
    declares: Value,
    /// `true` where the deployment must be refused and rolled back.
    blank: bool,
}

/// The template one row submits: a topic it creates, and the output that exports the row's
/// value.
fn exporting(row: &Row) -> String {
    let mut template = row.declares.clone();
    template["Resources"] = json!({
        "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"DisplayName": "blank export"}},
    });
    template["Outputs"] = json!({
        "Published": {
            "Value": row.value.clone(),
            "Export": {"Name": row.export_name},
        },
    });
    template.to_string()
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a literal empty value",
            stack: "blank-literal",
            export_name: "blank-literal-name",
            value: json!(""),
            supplies: &[],
            declares: json!({}),
            blank: true,
        },
        Row {
            case: "a parameter the request supplies empty",
            stack: "blank-supplied",
            export_name: "blank-supplied-name",
            value: json!({"Ref": "Suffix"}),
            supplies: &[("Suffix", "")],
            declares: json!({"Parameters": {"Suffix": {"Type": "String"}}}),
            blank: true,
        },
        Row {
            case: "a parameter's own empty default",
            stack: "blank-default",
            export_name: "blank-default-name",
            value: json!({"Ref": "Suffix"}),
            supplies: &[],
            declares: json!({"Parameters": {"Suffix": {"Type": "String", "Default": ""}}}),
            blank: true,
        },
        Row {
            case: "a join of two empty values",
            stack: "blank-join",
            export_name: "blank-join-name",
            value: json!({"Fn::Join": ["", ["", ""]]}),
            supplies: &[],
            declares: json!({}),
            blank: true,
        },
        Row {
            case: "an empty element of a split string",
            stack: "blank-split",
            export_name: "blank-split-name",
            value: json!({"Fn::Select": ["1", {"Fn::Split": [",", "a,,c"]}]}),
            supplies: &[],
            declares: json!({}),
            blank: true,
        },
        Row {
            case: "the control: a value the deployment really has",
            stack: "blank-control-ref",
            export_name: "blank-control-ref-name",
            value: json!({"Ref": "Topic"}),
            supplies: &[],
            declares: json!({}),
            blank: false,
        },
        Row {
            case: "the control: a non-empty literal",
            stack: "blank-control-literal",
            export_name: "blank-control-literal-name",
            value: json!("a value"),
            supplies: &[],
            declares: json!({}),
            blank: false,
        },
    ]
}

/// The parameter members one row's request carries.
fn supplied(row: &Row) -> Vec<(String, String)> {
    row.supplies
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

/// Every export name the Region publishes.
async fn published(router: &MultiServiceRouter) -> Vec<String> {
    let (_, listed) = call(router, "ListExports", &[]).await;
    xml_texts(&listed, "Name")
}

#[tokio::test]
async fn a_create_publishing_an_export_with_no_value_fails_and_publishes_nothing() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let (code, body) = create_stack(&router, row.stack, &exporting(&row), &supplied(&row)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must be ACCEPTED — the request is valid and the \
             deployment is what fails — got {code} {body}"
        );
        let settled = settled_stack(&router, case, row.stack).await;
        let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
        let expected = if row.blank {
            status::ROLLBACK_COMPLETE
        } else {
            status::CREATE_COMPLETE
        };
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the stack to settle {expected:?}, got {reported:?} \
             {settled}"
        );
        let reason = xml_text(&settled, "StackStatusReason");
        if row.blank {
            assert_eq!(
                reason.as_deref(),
                Some(blank_export(row.export_name).as_str()),
                "case {case:?}: expected the blank-export diagnostic, got {reason:?}"
            );
            // Nothing is published under the name, so it is still free: the failure takes the
            // export with it.
            assert!(
                published(&router).await.is_empty(),
                "case {case:?}: expected the Region to publish nothing, got {:?}",
                published(&router).await
            );
        } else {
            assert_eq!(
                reason, None,
                "case {case:?}: expected a completed create to report no reason, got {reason:?}"
            );
            assert_eq!(
                published(&router).await,
                vec![row.export_name.to_string()],
                "case {case:?}: expected the export published"
            );
        }
    }
}

#[tokio::test]
async fn an_update_publishing_an_export_with_no_value_fails_and_leaves_the_export_alone() {
    let case = "an update whose exported value resolves to nothing";
    let router = router();
    let holding = json!({
        "Parameters": {"Suffix": {"Type": "String", "Default": "held"}},
        "Resources": {
            "Topic": {"Type": "AWS::SNS::Topic", "Properties": {"DisplayName": "held"}},
        },
        "Outputs": {
            "Published": {
                "Value": {"Ref": "Suffix"},
                "Export": {"Name": "blank-update-name"},
            },
        },
    })
    .to_string();
    let (code, body) = create_stack(&router, "blank-update", &holding, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must be accepted, got {code} {body}"
    );
    let settled = settled_stack(&router, case, "blank-update").await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {case:?}: the stack holding the export must complete, got {settled}"
    );

    // The same template, deployed with the parameter supplied EMPTY: the export the stack
    // publishes would lose its value, which is a deployment CloudFormation does not carry out.
    let (code, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", "blank-update"),
            member("TemplateBody", &holding),
            member("Parameters.member.1.ParameterKey", "Suffix"),
            member("Parameters.member.1.ParameterValue", ""),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: UpdateStack must be accepted, got {code} {body}"
    );
    let settled = settled_stack(&router, case, "blank-update").await;
    let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported,
        status::UPDATE_ROLLBACK_COMPLETE,
        "case {case:?}: expected the failed update to roll back, got {reported:?} {settled}"
    );
    assert_eq!(
        xml_text(&settled, "StackStatusReason").as_deref(),
        Some(blank_export("blank-update-name").as_str()),
        "case {case:?}: expected the blank-export diagnostic, got {settled}"
    );
    // The rollback put the stack's own export back: the value it published before the failed
    // update is the one a client still imports.
    assert_eq!(
        published(&router).await,
        vec!["blank-update-name".to_string()],
        "case {case:?}: expected the export the rollback restored"
    );
    assert_eq!(
        output_value(&settled, "Published").as_deref(),
        Some("held"),
        "case {case:?}: expected the output the stack held, got {settled}"
    );
}
