// SPDX-License-Identifier: CC0-1.0

//! What a stack declaring a security group WITHOUT the description Amazon EC2 requires
//! reports, end to end over the awsQuery wire.
//!
//! RULE under test: **the pre-deployment stage refuses a stack operation only for a property
//! the resource TYPE's own schema states as required; a type whose schema defers that question
//! to the owning API is deployed as written, so the API's refusal of the create is reported as
//! that logical resource's own `CREATE_FAILED` event — exactly one, whose
//! `ResourceStatusReason` carries the owning service's message, the name its SDK states, the
//! status it answered and the `HandlerErrorCode` class the refusal falls in — and the stack
//! then reaches `ROLLBACK_COMPLETE` with the resource it never created disposed of at
//! `DELETE_COMPLETE`.**
//!
//! `AWS::EC2::SecurityGroup` is such a type: `GroupDescription` is published "Required: Yes"
//! and its schema structure nevertheless defers the presence of it to Amazon EC2, whose
//! `CreateSecurityGroup` answers `The request must contain the parameter GroupDescription`.
//! That type's provider words the attempt-counting SDK diagnostic, which is the one half of
//! the reason that is the PROVIDER's rather than this rule's.
//!
//! Why it matters: `ResourceStatusReason` is how a client — and every `cfn deploy`/CDK wrapper
//! that prints a failure — learns WHY a deployment rolled back. A rollback with no
//! `CREATE_FAILED` event for the resource states no reason at all, so a schema mistake cannot
//! be told from a quota or a permission failure.
//!
//! The rows differ along what the rule generalises over: the FORM a declaration takes that
//! leaves the owning service without the value it requires — a property document that states
//! other properties and not that one, no `Properties` member at all, and the property declared
//! as the empty string — the refusal CLASS the reason is reported under (a group whose declared
//! VPC that service does not hold is the same provider's refusal in another class), and the
//! declaration that DOES carry the description, which is deployed and readable in Amazon EC2.

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, physical_resource_id,
    quoted_and_class, REGION,
};
use crate::stack_lifecycle::{
    call, create_stack, describe_stack, ec2, member, router, settled_stack,
    wait_for_the_transition, xml_blocks, xml_text,
};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The SDK's own name for Amazon EC2, as the exception its SDK raises states it. Source:
/// `state::provisioning::sdk_diagnostics::SDK_SERVICE_NAMES`.
const EC2_SERVICE: &str = "Ec2";

/// The HTTP status Amazon EC2 answers a refused request with: `ec2Query` carries every
/// client-side refusal at 400.
const REFUSED_STATUS: u16 = 400;

/// The `HandlerErrorCode` classes these refusals fall in — both values of the model's own
/// `HandlerErrorCode` enum (`smithy_query(query="shape", shape="HandlerErrorCode")`).
const INVALID_REQUEST: &str = "InvalidRequest";
const NOT_FOUND: &str = "NotFound";

/// The status a resource its provider could not create records, and the one the rollback
/// disposes of it at.
const CREATE_FAILED: &str = "CREATE_FAILED";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The validation CloudFormation names for the stage that holds a declaration's properties to
/// its type's contract. Source: `state::property_validation::PROPERTY_VALIDATION`.
const PROPERTY_VALIDATION: &str = "PROPERTY_VALIDATION";

/// Amazon EC2's own sentence for the parameter `CreateSecurityGroup` requires and the request
/// did not carry. Source: that service's `CreateSecurityGroup` handler, whose fixed text names
/// the parameter as the ec2Query wire carries it (`GroupDescription`, the `@xmlName` of that
/// call's `Description` member).
const MISSING_DESCRIPTION: &str = "The request must contain the parameter GroupDescription";

/// A VPC id of the form Amazon EC2 mints (`vpc-` plus 17 hexadecimal characters) that no VPC of
/// the account answers to, so a declaration naming it names a VPC that service does not hold.
const ABSENT_VPC_ID: &str = "vpc-0123456789abcdef0";

/// The logical id every row declares its group under.
const LOGICAL_ID: &str = "Sg";

/// How much of the owning service's own sentence a row holds the quoted message to.
enum Sentence {
    /// The WHOLE sentence, for a refusal whose text is fixed and carries no variable part.
    Whole(&'static str),
    /// A fragment of it, for a refusal whose text names a value taken from the request.
    Carrying(&'static str),
}

/// One row: a template, and what the owning service answers for it.
struct Row {
    case: &'static str,
    stack: &'static str,
    template: &'static str,
    /// The sentence the refusal must carry and the `HandlerErrorCode` class it falls in, or
    /// `None` for a declaration the owning service accepts.
    refused: Option<(Sentence, &'static str)>,
    /// The description the group must carry once deployed, for the declaration that is.
    deployed_description: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "a group whose document states another property and not the description",
        stack: "group-defer-no-description",
        template: r#"{"Resources":{"Sg":{"Type":"AWS::EC2::SecurityGroup","Properties":{
            "Tags":[{"Key":"owner","Value":"networking"}]}}}}"#,
        refused: Some((Sentence::Whole(MISSING_DESCRIPTION), INVALID_REQUEST)),
        deployed_description: None,
    },
    Row {
        case: "a group with no Properties member at all",
        stack: "group-defer-no-properties",
        template: r#"{"Resources":{"Sg":{"Type":"AWS::EC2::SecurityGroup"}}}"#,
        refused: Some((Sentence::Whole(MISSING_DESCRIPTION), INVALID_REQUEST)),
        deployed_description: None,
    },
    Row {
        case: "a group whose declared description is the empty string",
        stack: "group-defer-empty-description",
        template: r#"{"Resources":{"Sg":{"Type":"AWS::EC2::SecurityGroup","Properties":{
            "GroupDescription":""}}}}"#,
        refused: Some((Sentence::Whole(MISSING_DESCRIPTION), INVALID_REQUEST)),
        deployed_description: None,
    },
    Row {
        case: "a group whose declared VPC that service does not hold",
        stack: "group-defer-absent-vpc",
        template: r#"{"Resources":{"Sg":{"Type":"AWS::EC2::SecurityGroup","Properties":{
            "GroupDescription":"a group in a VPC the service does not hold",
            "VpcId":"vpc-0123456789abcdef0"}}}}"#,
        refused: Some((Sentence::Carrying(ABSENT_VPC_ID), NOT_FOUND)),
        deployed_description: None,
    },
    Row {
        case: "a group carrying the description the owning service requires",
        stack: "group-defer-described",
        template: r#"{"Resources":{"Sg":{"Type":"AWS::EC2::SecurityGroup","Properties":{
            "GroupDescription":"the group the template described"}}}}"#,
        refused: None,
        deployed_description: Some("the group the template described"),
    },
];

/// The owning service's own sentence, ahead of the diagnostic its SDK appended.
fn service_sentence(case: &str, quoted: &str) -> String {
    const OPENS: &str = " (Service: ";
    let (sentence, _) = quoted.rsplit_once(OPENS).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the SDK diagnostic after the service's own sentence, got \
             {quoted:?}"
        )
    });
    sentence.to_string()
}

/// The `ResourceStatusReason` of every event `logical_id` recorded in `resource_status`.
async fn resource_events(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    stack: &str,
    logical_id: &str,
    resource_status: &str,
) -> Vec<String> {
    let (code, body) = call(
        router,
        "DescribeStackEvents",
        &[member("StackName", stack)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackEvents({stack}) must answer 200, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| {
            xml_text(event, "LogicalResourceId").as_deref() == Some(logical_id)
                && xml_text(event, "ResourceStatus").as_deref() == Some(resource_status)
        })
        .map(|event| xml_text(event, "ResourceStatusReason").unwrap_or_default())
        .collect()
}

/// The `ResourceStatus` the stack reports for `logical_id` now.
async fn resource_status_of(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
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
    xml_text(&body, "ResourceStatus").unwrap_or_default()
}

#[tokio::test]
async fn a_group_the_owning_service_refused_reports_that_refusal_on_its_failed_event() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let (code, created) = create_stack(&router, row.stack, row.template, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the request is valid and the stack \
             exists — got {code} {created}"
        );

        let Some((expected, expected_class)) = &row.refused else {
            // The declaration the owning service accepts IS deployed, and the group is
            // readable in Amazon EC2 under the id the stack published for it, carrying the
            // description the template declared.
            let description = row
                .deployed_description
                .expect("a row the service accepts states the description it deployed");
            wait_for_the_transition().await;
            let (code, described) = describe_stack(&router, row.stack).await;
            assert_eq!(
                code, 200,
                "case {case:?}: the stack must be readable, got {code} {described}"
            );
            assert_eq!(
                xml_text(&described, "StackStatus").as_deref(),
                Some(status::CREATE_COMPLETE),
                "case {case:?}: expected the create to complete, got {described}"
            );
            let failures =
                resource_events(&router, case, row.stack, LOGICAL_ID, CREATE_FAILED).await;
            assert!(
                failures.is_empty(),
                "case {case:?}: expected no {CREATE_FAILED} event, got {failures:?}"
            );
            let group_id = physical_resource_id(&router, case, row.stack, LOGICAL_ID).await;
            let (code, group) = ec2(
                &router,
                "DescribeSecurityGroups",
                &[("GroupId.1", group_id.as_str())],
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: DescribeSecurityGroups({group_id}) must answer 200, got {code} \
                 {group}"
            );
            assert_eq!(
                xml_text(&group, "groupDescription").as_deref(),
                Some(description),
                "case {case:?}: expected the group to carry the declared description, got \
                 {group}"
            );
            continue;
        };

        // The refusal is the owning service's own, quoted in the handler envelope on the
        // resource's own failed event, with the diagnostic that provider's SDK appends.
        let reason =
            failed_resource_reason(case, &router, REGION, row.stack, LOGICAL_ID, CREATE_FAILED)
                .await;
        let (quoted, class) = quoted_and_class(case, &reason);
        let sentence = service_sentence(case, &quoted);
        match expected {
            Sentence::Whole(whole) => assert_eq!(
                sentence, *whole,
                "case {case:?}: expected the owning service's own fixed sentence, got \
                 {sentence:?}"
            ),
            Sentence::Carrying(fragment) => assert!(
                sentence.contains(fragment),
                "case {case:?}: expected the owning service's own sentence carrying \
                 {fragment:?}, got {sentence:?}"
            ),
        }
        assert_sdk_diagnostic_with_attempts(case, &quoted, EC2_SERVICE, REFUSED_STATUS);
        assert_eq!(
            class, *expected_class,
            "case {case:?}: expected the {expected_class} class, got {class:?}"
        );

        // EXACTLY ONE such event, for the one create the deployment made.
        let failures = resource_events(&router, case, row.stack, LOGICAL_ID, CREATE_FAILED).await;
        assert_eq!(
            failures.len(),
            1,
            "case {case:?}: expected one {CREATE_FAILED} event for {LOGICAL_ID}, got {failures:?}"
        );

        // ...and the deployment was NOT refused before it: the stage that fails a stack
        // operation ahead of provisioning recorded no result at all, which is what makes the
        // owning service the authority on this property.
        let (code, events) =
            call(&router, "DescribeEvents", &[member("StackName", row.stack)]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the operation's events must be readable, got {code} {events}"
        );
        assert!(
            !events.contains(PROPERTY_VALIDATION),
            "case {case:?}: expected no pre-deployment validation result, got {events}"
        );

        // The stack rolls back, and the resource nothing created is disposed of.
        let described = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::ROLLBACK_COMPLETE),
            "case {case:?}: expected the failed create to roll back, got {described}"
        );
        let settled = resource_status_of(&router, case, row.stack, LOGICAL_ID).await;
        assert_eq!(
            settled, DELETE_COMPLETE,
            "case {case:?}: expected the never-created group to read {DELETE_COMPLETE}, got \
             {settled:?}"
        );
    }
}
