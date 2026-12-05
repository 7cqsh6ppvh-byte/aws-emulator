// SPDX-License-Identifier: CC0-1.0

//! Which of a template's expressions a deployment really EVALUATES, and the element a
//! selection past the end of its list reads — end to end over the awsQuery wire.
//!
//! Two rules, both about evaluating a submitted template:
//!
//! RULE 1: a deployment evaluates only what the document it deploys really reaches — the
//! branch an `Fn::If`'s condition SELECTS and nothing of the other one, and only the
//! declarations the deployment includes (a resource or an output a false `Condition` excludes
//! is not one). So a cross-stack reference standing in a place the deployment does not reach
//! is never resolved, and cannot fail the stack; one the deployment DOES reach, and cannot
//! resolve, fails it.
//!
//! RULE 2: "Fn::Select returns a single object from a list of objects by index", so an index no
//! element of that list stands at selects nothing: where the template and the request fix both
//! the index and the list, the operation that SUBMITS the template for deployment is refused
//! `ValidationError` naming that index, and no stack is created. `ValidateTemplate`, whose
//! verdict is on what the document itself declares, accepts the same body.
//!
//! The rows span what each rule generalises over: for rule 1, WHERE the unreachable reference
//! stands (either branch of an `Fn::If`, an excluded resource, an excluded output) and which
//! way the condition points, beside the controls the deployment does reach; for rule 2, the
//! FORM of the list (a literal array, a split string, a list-typed parameter the request
//! supplies, a `Mappings` entry, the Region's Availability Zones), and for each form the index
//! at its last element, at its first, one past its end, and far past it.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

use crate::stack_lifecycle::{
    call, create_stack, member, router, settled_stack, xml_text, ACCOUNT_ID,
};

/// An export name no stack of the Region publishes, which is what the unreachable references
/// below import.
const ABSENT_EXPORT: &str = "nothing-exports-this-name";

/// What CloudFormation reports for a deployment that cannot resolve an import, spelled out
/// here rather than taken from the implementation.
fn no_export_named() -> String {
    format!("No export named {ABSENT_EXPORT} found.")
}

/// The refusal CloudFormation words for a selection past the end of its list: fixed text —
/// including the two spaces after the function's name — around the index the template asked
/// for.
fn cannot_select(index: usize) -> String {
    format!("Template error: Fn::Select  cannot select nonexistent value at index {index}")
}

/// One row of the evaluation table: a template, the parameter value in force, and the status
/// the stack settles in.
struct Reached {
    case: &'static str,
    stack: &'static str,
    /// The value the request passes for `Switch`, which is what the condition reads.
    switch: &'static str,
    template: String,
    settles_in: &'static str,
    /// The `StackStatusReason` the stack must report, or `None` for a stack that completed.
    reason: Option<String>,
}

/// A template whose `Fn::If` puts the absent import in ONE of its branches.
fn guarded_by_a_branch(import_in_the_true_branch: bool) -> String {
    let import = json!({"Fn::ImportValue": ABSENT_EXPORT});
    let literal = Value::String("a value the template states itself".to_string());
    let branches = if import_in_the_true_branch {
        vec![Value::String("Imports".to_string()), import, literal]
    } else {
        vec![Value::String("Imports".to_string()), literal, import]
    };
    json!({
        "Parameters": {"Switch": {"Type": "String", "Default": "no"}},
        "Conditions": {"Imports": {"Fn::Equals": [{"Ref": "Switch"}, "yes"]}},
        "Resources": {
            "Topic": {
                "Type": "AWS::SNS::Topic",
                "Properties": {"DisplayName": {"Fn::If": branches}},
            },
        },
    })
    .to_string()
}

/// A template whose absent import stands inside a declaration a `Condition` governs.
fn guarded_by_a_condition(in_an_output: bool) -> String {
    let mut template = json!({
        "Parameters": {"Switch": {"Type": "String", "Default": "no"}},
        "Conditions": {"Imports": {"Fn::Equals": [{"Ref": "Switch"}, "yes"]}},
        "Resources": {
            "Always": {"Type": "AWS::SNS::Topic", "Properties": {"DisplayName": "always here"}},
        },
    });
    if in_an_output {
        template["Outputs"] = json!({
            "Guarded": {
                "Condition": "Imports",
                "Value": {"Fn::ImportValue": ABSENT_EXPORT},
            },
        });
    } else {
        template["Resources"]["Optional"] = json!({
            "Type": "AWS::SNS::Topic",
            "Condition": "Imports",
            "Properties": {"DisplayName": {"Fn::ImportValue": ABSENT_EXPORT}},
        });
    }
    template.to_string()
}

fn reached_rows() -> Vec<Reached> {
    vec![
        Reached {
            case: "the import stands in the true branch and the condition is false",
            stack: "eval-unselected-true",
            switch: "no",
            template: guarded_by_a_branch(true),
            settles_in: status::CREATE_COMPLETE,
            reason: None,
        },
        Reached {
            case: "the import stands in the false branch and the condition is true",
            stack: "eval-unselected-false",
            switch: "yes",
            template: guarded_by_a_branch(false),
            settles_in: status::CREATE_COMPLETE,
            reason: None,
        },
        Reached {
            case: "the control: the condition selects the branch that imports",
            stack: "eval-selected-true",
            switch: "yes",
            template: guarded_by_a_branch(true),
            settles_in: status::ROLLBACK_COMPLETE,
            reason: Some(no_export_named()),
        },
        Reached {
            case: "the control the other way round: the false branch is the selected one",
            stack: "eval-selected-false",
            switch: "no",
            template: guarded_by_a_branch(false),
            settles_in: status::ROLLBACK_COMPLETE,
            reason: Some(no_export_named()),
        },
        Reached {
            case: "the import stands in a resource a false Condition excludes",
            stack: "eval-excluded-resource",
            switch: "no",
            template: guarded_by_a_condition(false),
            settles_in: status::CREATE_COMPLETE,
            reason: None,
        },
        Reached {
            case: "the control: the same resource, included",
            stack: "eval-included-resource",
            switch: "yes",
            template: guarded_by_a_condition(false),
            settles_in: status::ROLLBACK_COMPLETE,
            reason: Some(no_export_named()),
        },
        Reached {
            case: "the import stands in an output a false Condition excludes",
            stack: "eval-excluded-output",
            switch: "no",
            template: guarded_by_a_condition(true),
            settles_in: status::CREATE_COMPLETE,
            reason: None,
        },
        Reached {
            case: "the control: the same output, reported",
            stack: "eval-included-output",
            switch: "yes",
            template: guarded_by_a_condition(true),
            settles_in: status::ROLLBACK_COMPLETE,
            reason: Some(no_export_named()),
        },
    ]
}

#[tokio::test]
async fn only_what_a_deployment_reaches_is_evaluated() {
    for row in reached_rows() {
        let case = row.case;
        let router = router();
        let (code, body) = create_stack(
            &router,
            row.stack,
            &row.template,
            &[
                member("Parameters.member.1.ParameterKey", "Switch"),
                member("Parameters.member.1.ParameterValue", row.switch),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must be accepted, got {code} {body}"
        );
        let settled = settled_stack(&router, case, row.stack).await;
        let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
        assert_eq!(
            reported, row.settles_in,
            "case {case:?}: expected the stack to settle {:?}, got {reported:?} {settled}",
            row.settles_in
        );
        let reason = xml_text(&settled, "StackStatusReason");
        assert_eq!(
            reason, row.reason,
            "case {case:?}: expected the reason {:?}, got {reason:?}",
            row.reason
        );
    }
}

/// One row of the selection table: the index and the list a template's `Fn::Select` names,
/// and whether the submission is refused for it.
struct Selection {
    case: &'static str,
    stack: &'static str,
    /// The index the template asks for, spelled as the template spells it.
    index: &'static str,
    /// The list the selection reads from.
    list: Value,
    /// What the template declares beside the selection (`Parameters`, `Mappings`).
    declares: Value,
    /// The parameter values the request supplies.
    supplies: &'static [(&'static str, &'static str)],
    /// The index the refusal names, or `None` for a submission the rule accepts.
    refused_at: Option<usize>,
}

/// The template one selection row submits: the selection stands in a resource property, which
/// is where a deployment would read it.
fn selecting(row: &Selection) -> String {
    let mut template = row.declares.clone();
    template["Resources"] = json!({
        "Topic": {
            "Type": "AWS::SNS::Topic",
            "Properties": {"DisplayName": {"Fn::Select": [row.index, row.list.clone()]}},
        },
    });
    template.to_string()
}

fn selection_rows() -> Vec<Selection> {
    vec![
        Selection {
            case: "a literal list of two, one index past its end",
            stack: "select-literal-past",
            index: "2",
            list: json!(["a", "b"]),
            declares: json!({}),
            supplies: &[],
            refused_at: Some(2),
        },
        Selection {
            case: "a literal list of two, far past its end",
            stack: "select-literal-far",
            index: "7",
            list: json!(["a", "b"]),
            declares: json!({}),
            supplies: &[],
            refused_at: Some(7),
        },
        Selection {
            case: "a literal list of two, its LAST element",
            stack: "select-literal-last",
            index: "1",
            list: json!(["a", "b"]),
            declares: json!({}),
            supplies: &[],
            refused_at: None,
        },
        Selection {
            case: "a literal list of two, its first element",
            stack: "select-literal-first",
            index: "0",
            list: json!(["a", "b"]),
            declares: json!({}),
            supplies: &[],
            refused_at: None,
        },
        Selection {
            case: "a split string of three, one index past its end",
            stack: "select-split-past",
            index: "3",
            list: json!({"Fn::Split": [",", "a,b,c"]}),
            declares: json!({}),
            supplies: &[],
            refused_at: Some(3),
        },
        Selection {
            case: "a split string of three, its last element",
            stack: "select-split-last",
            index: "2",
            list: json!({"Fn::Split": [",", "a,b,c"]}),
            declares: json!({}),
            supplies: &[],
            refused_at: None,
        },
        Selection {
            case: "a list-typed parameter of two, one index past its end",
            stack: "select-parameter-past",
            index: "2",
            list: json!({"Ref": "Names"}),
            declares: json!({"Parameters": {"Names": {"Type": "CommaDelimitedList"}}}),
            supplies: &[("Names", "first,second")],
            refused_at: Some(2),
        },
        Selection {
            case: "a list-typed parameter of two, its last element",
            stack: "select-parameter-last",
            index: "1",
            list: json!({"Ref": "Names"}),
            declares: json!({"Parameters": {"Names": {"Type": "CommaDelimitedList"}}}),
            supplies: &[("Names", "first,second")],
            refused_at: None,
        },
        Selection {
            case: "a Mappings entry of two, one index past its end",
            stack: "select-mapping-past",
            index: "2",
            list: json!({"Fn::FindInMap": ["Sizes", "prod", "Allowed"]}),
            declares: json!({"Mappings": {"Sizes": {"prod": {"Allowed": ["small", "large"]}}}}),
            supplies: &[],
            refused_at: Some(2),
        },
        Selection {
            case: "a Mappings entry of two, its last element",
            stack: "select-mapping-last",
            index: "1",
            list: json!({"Fn::FindInMap": ["Sizes", "prod", "Allowed"]}),
            declares: json!({"Mappings": {"Sizes": {"prod": {"Allowed": ["small", "large"]}}}}),
            supplies: &[],
            refused_at: None,
        },
        Selection {
            case: "the Region's Availability Zones, far past the last of them",
            stack: "select-azs-far",
            index: "99",
            list: json!({"Fn::GetAZs": ""}),
            declares: json!({}),
            supplies: &[],
            refused_at: Some(99),
        },
        Selection {
            case: "the Region's Availability Zones, the first of them",
            stack: "select-azs-first",
            index: "0",
            list: json!({"Fn::GetAZs": ""}),
            declares: json!({}),
            supplies: &[],
            refused_at: None,
        },
    ]
}

#[tokio::test]
async fn a_selection_past_the_end_of_its_list_is_refused_before_the_stack_is_created() {
    for row in selection_rows() {
        let case = row.case;
        let router = router();
        let template = selecting(&row);
        let supplied: Vec<(String, String)> = row
            .supplies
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
            .collect();

        // `ValidateTemplate` reports on what the DOCUMENT declares and accepts the body
        // either way: the selection is evaluated work, which only a submission for deployment
        // is held to.
        let mut validated = vec![member("TemplateBody", &template)];
        validated.extend(supplied.clone());
        let (code, body) = call(&router, "ValidateTemplate", &validated).await;
        assert_eq!(
            code, 200,
            "case {case:?}: ValidateTemplate must accept the body, got {code} {body}"
        );

        let (code, body) = create_stack(&router, row.stack, &template, &supplied).await;
        match row.refused_at {
            Some(index) => {
                assert_eq!(
                    code, 400,
                    "case {case:?}: CreateStack must be refused, got {code} {body}"
                );
                assert_eq!(
                    xml_text(&body, "Code").as_deref(),
                    Some("ValidationError"),
                    "case {case:?}: expected a ValidationError, got {body}"
                );
                let message = xml_text(&body, "Message").unwrap_or_default();
                assert_eq!(
                    message,
                    cannot_select(index),
                    "case {case:?}: expected {:?}, got {message:?}",
                    cannot_select(index)
                );
                // ...and the refused call created nothing: no stack of that name is there.
                let (code, body) = call(
                    &router,
                    "DescribeStacks",
                    &[member("StackName", row.stack)],
                )
                .await;
                assert_eq!(
                    code, 400,
                    "case {case:?}: the refused create must leave no stack, got {code} {body}"
                );
            }
            None => {
                assert_eq!(
                    code, 200,
                    "case {case:?}: CreateStack must be accepted, got {code} {body}"
                );
                let settled = settled_stack(&router, case, row.stack).await;
                let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
                assert_eq!(
                    reported,
                    status::CREATE_COMPLETE,
                    "case {case:?}: expected the stack to complete, got {reported:?} {settled}"
                );
                // The account every ARN of this emulator carries, asserted once so the row
                // that deploys is reading a stack of this account rather than an echo.
                let stack_id = xml_text(&settled, "StackId").unwrap_or_default();
                assert!(
                    stack_id.contains(ACCOUNT_ID),
                    "case {case:?}: expected the stack's own id, got {stack_id:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_selection_inside_an_unselected_branch_is_left_to_the_deployment() {
    // The selection past the end of its list stands in the branch the condition does NOT
    // select, so the document that deploys never reads it: the submission is accepted, as it
    // is by AWS, and the deployment resolves the branch it does select.
    let case = "a selection past the end, inside the branch the condition does not select";
    let router = router();
    let template = json!({
        "Parameters": {"Switch": {"Type": "String", "Default": "no"}},
        "Conditions": {"Selects": {"Fn::Equals": [{"Ref": "Switch"}, "yes"]}},
        "Resources": {
            "Topic": {
                "Type": "AWS::SNS::Topic",
                "Properties": {
                    "DisplayName": {
                        "Fn::If": [
                            "Selects",
                            {"Fn::Select": ["9", ["a", "b"]]},
                            "the branch the condition selects",
                        ],
                    },
                },
            },
        },
    })
    .to_string();
    let (code, body) = create_stack(&router, "select-unselected", &template, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must be accepted, got {code} {body}"
    );
    let settled = settled_stack(&router, case, "select-unselected").await;
    let reported = xml_text(&settled, "StackStatus").unwrap_or_default();
    assert_eq!(
        reported,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the stack to complete, got {reported:?} {settled}"
    );
}
