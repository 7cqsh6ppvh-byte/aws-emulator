// SPDX-License-Identifier: CC0-1.0

//! What a SUMMARY of a stack's template answers while that stack is the record a `CREATE`
//! change set brought into existence, end to end over the awsQuery wire.
//!
//! RULE: the operations that read a stack's template answer from ONE document — the body the
//! stack was deployed from, or, for a stack that holds none of its own but carries the change
//! set that registered it (`Stack$ChangeSetId`), that change set's template, which is the
//! document the stack would be deployed from. So a summary of such a stack is the summary of
//! that template: the same answer as summarising the very body the change set submitted,
//! however the stack is addressed, and the same answer once the execution has put that
//! document on the stack. `change_set_created_stack_template_reads.rs` holds the same rule for
//! `GetTemplate`; what is new here is that `GetTemplateSummary` — the other read of a stack's
//! template, and the one a deploying tool asks for a template's parameters with — answers from
//! that same document rather than refusing a stack in review as holding no template.
//!
//! The recorded trace this suite was written for deploys one template through
//! `CreateChangeSet(ChangeSetType=CREATE)`; that is ONE row of the table below. The rows differ
//! along what the rule generalises over: the language of the body, how many resources it
//! declares and of how many types, whether it declares parameters a supplied value feeds, and
//! whether it carries the optional sections a summary reports (a format version, a
//! `Description`, a `Metadata` section). Every row is read through both spellings of the stack
//! identifier the model admits — the name and the stack id — before and after the execution.
//!
//! Each row's expectation is the summary of the SUBMITTED BODY, taken from the request-carried
//! form of the same read, so no row restates what the implementation computes; the resource
//! types and parameter keys each row states are asserted beside it, so a pair of empty answers
//! cannot pass for agreement.

use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::change_set_created_stack_template_reads::parameter_members;
use crate::change_set_lifecycle::{create_change_set, execute_change_set, settle_the_store};
use crate::harness::{refusal, router_with_engine};
use crate::stack_lifecycle::{call, describe_stack, list_members, member, xml_text};
use crate::template_summary::{summarise_body, summarise_stack, without_request_id};

/// The `ChangeSetType` that brings the stack into existence
/// (`CreateChangeSetInput$ChangeSetType`, one of CREATE | IMPORT | UPDATE).
const CREATE: &str = "CREATE";

/// One row of the table: a template submitted through a `CREATE` change set.
struct Row {
    case: &'static str,
    stack: &'static str,
    change_set: &'static str,
    template: &'static str,
    /// The `(ParameterKey, ParameterValue)` pairs the request supplies for the parameters the
    /// body declares.
    parameters: &'static [(&'static str, &'static str)],
    /// The parameter keys the summary must declare, as a SET (sorted here).
    declared_parameters: &'static [&'static str],
    /// The resource types the summary must report, as a SET (sorted here) — "each resource
    /// type it defines without repetition".
    resource_types: &'static [&'static str],
}

/// The class the rule covers: any template CloudFormation reads, submitted through a change
/// set that creates its stack.
const ROWS: &[Row] = &[
    Row {
        case: "one resource in a JSON body, the recorded trace's own shape",
        stack: "summary-one",
        change_set: "summary-one-set",
        template: r#"{"AWSTemplateFormatVersion":"2010-09-09","Resources":{"Topic":{"Type":"AWS::SNS::Topic"}}}"#,
        parameters: &[],
        declared_parameters: &[],
        resource_types: &["AWS::SNS::Topic"],
    },
    Row {
        case: "two resources of two types in a YAML body, the other language CloudFormation reads",
        stack: "summary-yaml",
        change_set: "summary-yaml-set",
        template: "Resources:\n  Group:\n    Type: AWS::Logs::LogGroup\n  Topic:\n    Type: AWS::SNS::Topic\n    Properties:\n      DisplayName: yaml\n",
        parameters: &[],
        declared_parameters: &[],
        resource_types: &["AWS::Logs::LogGroup", "AWS::SNS::Topic"],
    },
    Row {
        case: "declared parameters a supplied value feeds, with a description and a metadata section",
        stack: "summary-parameterised",
        change_set: "summary-parameterised-set",
        template: r#"{"AWSTemplateFormatVersion":"2010-09-09","Description":"a summarised plan","Metadata":{"Build":{"Number":3}},"Parameters":{"Label":{"Type":"String","Default":"unset"},"Retention":{"Type":"Number","Default":"7"}},"Resources":{"Topic":{"Type":"AWS::SNS::Topic","Properties":{"DisplayName":{"Ref":"Label"}}}}}"#,
        parameters: &[("Label", "supplied")],
        declared_parameters: &["Label", "Retention"],
        resource_types: &["AWS::SNS::Topic"],
    },
    Row {
        case: "three resources of three types, in a body declaring no format version",
        stack: "summary-three",
        change_set: "summary-three-set",
        template: r#"{"Resources":{"Group":{"Type":"AWS::Logs::LogGroup","Properties":{"RetentionInDays":7}},"Topic":{"Type":"AWS::SNS::Topic"},"Handle":{"Type":"AWS::CloudFormation::WaitConditionHandle"}}}"#,
        parameters: &[],
        declared_parameters: &[],
        resource_types: &[
            "AWS::CloudFormation::WaitConditionHandle",
            "AWS::Logs::LogGroup",
            "AWS::SNS::Topic",
        ],
    },
];

/// A `CREATE` change set for `row`'s stack, carrying its template and whatever parameters it
/// declares.
async fn create_the_stacks_change_set(router: &MultiServiceRouter, row: &Row) -> (u16, String) {
    let mut extra = vec![
        member("ChangeSetType", CREATE),
        member("TemplateBody", row.template),
    ];
    extra.extend(parameter_members(row.parameters));
    create_change_set(router, row.stack, row.change_set, &extra).await
}

/// The members of one named list the summary reports, sorted, so a SET is compared without
/// pinning an order this suite is not about.
fn reported_set(xml: &str, tag: &str) -> Vec<String> {
    let mut values: Vec<String> = list_members(xml, tag)
        .iter()
        .map(|entry| entry.trim().to_string())
        .collect();
    values.sort();
    values
}

/// The parameter keys the summary declares, sorted.
fn declared_parameter_keys(xml: &str) -> Vec<String> {
    let mut keys: Vec<String> = list_members(xml, "Parameters")
        .iter()
        .filter_map(|entry| xml_text(entry, "ParameterKey"))
        .collect();
    keys.sort();
    keys
}

/// `expected`, as a sorted vector of owned strings.
fn as_set(expected: &[&str]) -> Vec<String> {
    let mut values: Vec<String> = expected.iter().map(|value| (*value).to_string()).collect();
    values.sort();
    values
}

/// Assert that summarising the stack each of `identifiers` addresses answers the summary of
/// `expected_body` — the same read over the body the change set submitted — and that the
/// summary really reports what the row declares.
async fn assert_the_stack_is_summarised_from(
    case: &str,
    when: &str,
    router: &MultiServiceRouter,
    identifiers: &[String],
    row: &Row,
) {
    let (code, of_the_body) = summarise_body(router, row.template).await;
    assert_eq!(
        code, 200,
        "case {case:?} {when}: GetTemplateSummary(TemplateBody) must answer, got {code} \
         {of_the_body}"
    );
    for identifier in identifiers {
        let (code, of_the_stack) = summarise_stack(router, identifier).await;
        assert_eq!(
            code, 200,
            "case {case:?} {when}: GetTemplateSummary(StackName={identifier}) must summarise \
             the document the stack would be deployed from, got {code} {of_the_stack}"
        );
        assert_eq!(
            without_request_id(&of_the_stack),
            without_request_id(&of_the_body),
            "case {case:?} {when}: GetTemplateSummary(StackName={identifier}) must answer the \
             summary of the submitted body"
        );
        assert_eq!(
            reported_set(&of_the_stack, "ResourceTypes"),
            as_set(row.resource_types),
            "case {case:?} {when}: GetTemplateSummary(StackName={identifier}) must report the \
             types the body declares, got {of_the_stack}"
        );
        assert_eq!(
            declared_parameter_keys(&of_the_stack),
            as_set(row.declared_parameters),
            "case {case:?} {when}: GetTemplateSummary(StackName={identifier}) must declare the \
             parameters the body declares, got {of_the_stack}"
        );
    }
}

#[tokio::test]
async fn a_stack_in_review_is_summarised_from_the_template_of_the_change_set_that_created_it() {
    for row in ROWS {
        // One store per row, so no row can read another's stack.
        let (router, engine) = router_with_engine();

        let (code, created) = create_the_stacks_change_set(&router, row).await;
        assert_eq!(
            code, 200,
            "case {:?}: expected CreateChangeSet to succeed, got {code} {created}",
            row.case
        );
        let change_set_id = xml_text(&created, "Id")
            .unwrap_or_else(|| panic!("case {:?}: CreateChangeSet answered no Id", row.case));
        let stack_id = xml_text(&created, "StackId")
            .unwrap_or_else(|| panic!("case {:?}: CreateChangeSet answered no StackId", row.case));

        // The stack the call registered is in review, carrying the change set that created it
        // — the state in which it holds no template of its own.
        let (code, described) = describe_stack(&router, row.stack).await;
        assert_eq!(
            code, 200,
            "case {:?}: the registered stack must be readable, got {code} {described}",
            row.case
        );
        assert_eq!(
            (
                xml_text(&described, "StackStatus").as_deref(),
                xml_text(&described, "ChangeSetId").as_deref(),
            ),
            (
                Some(status::REVIEW_IN_PROGRESS),
                Some(change_set_id.as_str()),
            ),
            "case {:?}: the stack is in review carrying its change set, got {described}",
            row.case
        );

        let identifiers = [row.stack.to_string(), stack_id.clone()];
        assert_the_stack_is_summarised_from(
            row.case,
            "while the stack is in review",
            &router,
            &identifiers,
            row,
        )
        .await;

        // The execution puts that same document on the stack, so the summary it answers is
        // unchanged by it.
        settle_the_store(&router, &engine).await;
        let (code, executed) = execute_change_set(&router, row.change_set, Some(row.stack)).await;
        assert_eq!(
            code, 200,
            "case {:?}: expected ExecuteChangeSet to succeed, got {code} {executed}",
            row.case
        );
        settle_the_store(&router, &engine).await;
        let (code, settled) = describe_stack(&router, row.stack).await;
        assert_eq!(
            code, 200,
            "case {:?}: the executed stack must be readable, got {code} {settled}",
            row.case
        );
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some(status::CREATE_COMPLETE),
            "case {:?}: the execution completes the stack the change set created, got {settled}",
            row.case
        );
        assert_the_stack_is_summarised_from(
            row.case,
            "once the plan has been executed",
            &router,
            &identifiers,
            row,
        )
        .await;
    }
}

/// One row of the discarded-plan table: the plan a client abandons, leaving its stack in
/// review with no document anywhere.
struct Discarded {
    case: &'static str,
    stack: &'static str,
    change_set: &'static str,
    template: &'static str,
}

const DISCARDED: &[Discarded] = &[
    Discarded {
        case: "a one-resource JSON plan",
        stack: "summary-dropped",
        change_set: "summary-dropped-set",
        template: r#"{"Resources":{"Topic":{"Type":"AWS::SNS::Topic"}}}"#,
    },
    Discarded {
        case: "a two-resource YAML plan",
        stack: "summary-dropped-yaml",
        change_set: "summary-dropped-yaml-set",
        template: "Resources:\n  Group:\n    Type: AWS::Logs::LogGroup\n  Handle:\n    Type: AWS::CloudFormation::WaitConditionHandle\n",
    },
];

#[tokio::test]
async fn a_stack_whose_plan_was_deleted_cannot_be_summarised() {
    for row in DISCARDED {
        let (router, engine) = router_with_engine();

        let (code, created) = create_change_set(
            &router,
            row.stack,
            row.change_set,
            &[
                member("ChangeSetType", CREATE),
                member("TemplateBody", row.template),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {:?}: expected CreateChangeSet to succeed, got {code} {created}",
            row.case
        );
        let stack_id = xml_text(&created, "StackId")
            .unwrap_or_else(|| panic!("case {:?}: CreateChangeSet answered no StackId", row.case));

        // A plan is deletable once its creation has concluded, which is the state a client
        // abandoning a deploy finds it in.
        settle_the_store(&router, &engine).await;
        let (code, deleted) = call(
            &router,
            "DeleteChangeSet",
            &[
                member("ChangeSetName", row.change_set),
                member("StackName", row.stack),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {:?}: expected DeleteChangeSet to succeed, got {code} {deleted}",
            row.case
        );

        // The stack is still in review and now there is no document anywhere that it would be
        // deployed from — the one state "if the template doesn't exist, a ValidationError is
        // returned" is about. The variable parts of that refusal are the stack as the REQUEST
        // named it and the status the STORE holds for it.
        for identifier in [row.stack.to_string(), stack_id.clone()] {
            let (code, body) = summarise_stack(&router, &identifier).await;
            assert_eq!(
                code, 400,
                "case {:?}: GetTemplateSummary(StackName={identifier}) must be refused once no \
                 template exists, got {code} {body}",
                row.case
            );
            assert_eq!(
                refusal(&body),
                (
                    "ValidationError".to_string(),
                    format!(
                        "Template does not exist for stack [{identifier}] in {} state",
                        status::REVIEW_IN_PROGRESS
                    )
                ),
                "case {:?}: GetTemplateSummary(StackName={identifier}) must name the stack as \
                 asked for and the status it is in, got {body}",
                row.case
            );
        }
    }
}
