// SPDX-License-Identifier: CC0-1.0

//! How MANY errors CloudFormation's pre-deployment property validation collects for one
//! submitted template, and the count the refused stack reports — end to end over the awsQuery
//! wire.
//!
//! RULE: the stage holds a declared property to the conditions the registered resource TYPE's
//! own schema states for it and to no others, so each condition of that schema a declaration
//! breaks is ONE error — and the count in the sentence the stack carries for a failed
//! pre-deployment validation is the number of errors the stage collected, which is the number
//! `DescribeEvents` then returns. A constraint only the OWNING API publishes for the member a
//! property is carried onto is no condition of this stage: a value outside it is left to the
//! service that owns the resource, and adds no error here.
//!
//! The rows differ along what the rule generalises over: which condition the declaration breaks
//! (a property the type requires and the declaration omits, a lower length bound, an upper one,
//! a numeric minimum, a spelling), how many conditions one value breaks at once (none, one,
//! two), over how many properties they are spread (one, two), the resource TYPE judged (one
//! whose schema states a length bound alone, one whose schema states a bound, a spelling and a
//! range) and whether a refused value is also outside a form only the owning API publishes.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use ::serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::bounded_properties::{
    length_failure_reason, Bound,
};
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::patterned_properties::{
    pattern_failure_reason, PATTERNED_PROPERTIES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::ranged_properties::minimum_failure_reason;
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::missing_property_reason;
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    AIOPS_INVESTIGATION_GROUP, KINESIS_STREAM,
};
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

use crate::harness::{
    call, create_stack, member, router, settled_stack, xml_blocks, xml_text, REGION,
};

/// The logical id every template below declares its one resource under.
const LOGICAL_ID: &str = "TheResource";

/// The fixed sentence a stack carries for a failed pre-deployment validation, whose ONE
/// variable part is how many errors the stage collected. Source:
/// `state::early_validation::validation_failure_summary`.
fn summary(errors: usize) -> String {
    format!(
        "Validation failed with {errors} error(s). Call DescribeEvents to retrieve the full \
         list of issues with resource and property details, resolve each error, then retry \
         the operation."
    )
}

/// The first words of that sentence, for a row that must not see it at all.
const SUMMARY_PREFIX: &str = "Validation failed with";

/// The spelling the stage holds a property of `resource_type` to, read from the catalogue the
/// stage judges against rather than restated here, so this suite and the rule cannot drift
/// apart. Source: `state::property_validation::patterned_properties::PATTERNED_PROPERTIES`,
/// whose rows carry the `pattern` each resource type's registry schema states.
fn stated_pattern(resource_type: &str, property: &str) -> &'static str {
    PATTERNED_PROPERTIES
        .iter()
        .find(|row| row.resource_type == resource_type && row.property == [property])
        .map(|row| row.pattern)
        .unwrap_or_else(|| panic!("the schema of {resource_type} states a {property} pattern"))
}

/// An ARN exactly `length` characters long: the shortest well-formed ARN this emulator's own
/// account can spell, padded to the width asked for, so a row that probes a LENGTH bound varies
/// the length alone and not whether the value is an ARN.
fn arn_of_length(length: usize) -> String {
    let prefix = format!("arn:aws:iam::{}:role/", engine::emulator_account_id());
    if length <= prefix.chars().count() {
        return prefix.chars().take(length).collect();
    }
    format!("{prefix}{}", "a".repeat(length - prefix.chars().count()))
}

/// One row: the declaration submitted, and the errors the stage must collect for it — one
/// `(reason, the path under the resource the result names)` per condition of the type's schema
/// the declaration breaks, in the order the stage reports them.
struct Row {
    case: &'static str,
    stack: &'static str,
    resource_type: &'static str,
    properties: Value,
    errors: Vec<(String, String)>,
}

/// The length bounds `AWS::AIOps::InvestigationGroup`'s schema states for its two scalar
/// properties, the conditions it states about their values. Source:
/// `state::property_validation::bounded_properties::BOUNDED_PROPERTIES`.
const ROLE_MIN: usize = 20;
const NAME_MIN: usize = 1;
const NAME_MAX: usize = 512;

/// The lower end of the range `AWS::Kinesis::Stream`'s schema states for its retention window.
/// Source: `state::property_validation::ranged_properties::KINESIS_STREAM_MIN_RETENTION_HOURS`.
const RETENTION_MIN: i64 = 24;

fn rows() -> Vec<Row> {
    let role = arn_of_length(40);
    let kinesis_name_pattern = stated_pattern(KINESIS_STREAM, "Name");
    vec![
        Row {
            // The reported class: ONE property under the one bound its type's schema states
            // about it, with a value the owning API would refuse on its spelling too — which is
            // that API's condition, not this stage's, so the count stays one.
            case: "a role shorter than the bound, which is no ARN either",
            stack: "count-role-short-and-no-arn",
            resource_type: AIOPS_INVESTIGATION_GROUP,
            properties: json!({"Name": "retail-ops", "RoleArn": "role-abc", "RetentionInDays": 30}),
            errors: vec![(
                length_failure_reason(&["RoleArn"], Bound::Minimum(ROLE_MIN), 8),
                "Properties/RoleArn".to_string(),
            )],
        },
        Row {
            // ...and the same bound broken by a value that IS an ARN: one condition, one error,
            // whatever the spelling.
            case: "a role one character short of the bound, which is an ARN",
            stack: "count-role-short-arn",
            resource_type: AIOPS_INVESTIGATION_GROUP,
            properties: json!({
                "Name": "retail-ops",
                "RoleArn": arn_of_length(ROLE_MIN - 1),
                "RetentionInDays": 30,
            }),
            errors: vec![(
                length_failure_reason(&["RoleArn"], Bound::Minimum(ROLE_MIN), ROLE_MIN - 1),
                "Properties/RoleArn".to_string(),
            )],
        },
        Row {
            // A value inside every condition that type's schema states, outside the form only
            // the owning API publishes: no error of this stage at all.
            case: "a role inside the bounds that is no ARN, which this stage judges no form of",
            stack: "count-role-long-and-no-arn",
            resource_type: AIOPS_INVESTIGATION_GROUP,
            properties: json!({
                "Name": "retail-ops",
                "RoleArn": "not-an-arn-but-long-enough-xyz",
                "RetentionInDays": 30,
            }),
            errors: Vec::new(),
        },
        Row {
            case: "a name under the lower bound its schema states",
            stack: "count-name-empty",
            resource_type: AIOPS_INVESTIGATION_GROUP,
            properties: json!({"Name": "", "RoleArn": role.clone(), "RetentionInDays": 30}),
            errors: vec![(
                length_failure_reason(&["Name"], Bound::Minimum(NAME_MIN), 0),
                "Properties/Name".to_string(),
            )],
        },
        Row {
            case: "a name one character past the upper bound its schema states",
            stack: "count-name-too-long",
            resource_type: AIOPS_INVESTIGATION_GROUP,
            properties: json!({
                "Name": "n".repeat(NAME_MAX + 1),
                "RoleArn": role.clone(),
                "RetentionInDays": 30,
            }),
            errors: vec![(
                length_failure_reason(&["Name"], Bound::Maximum(NAME_MAX), NAME_MAX + 1),
                "Properties/Name".to_string(),
            )],
        },
        Row {
            case: "a declaration omitting the property its type requires",
            stack: "count-no-role",
            resource_type: AIOPS_INVESTIGATION_GROUP,
            properties: json!({"Name": "retail-ops", "RetentionInDays": 30}),
            errors: vec![(
                missing_property_reason("RoleArn"),
                "Properties".to_string(),
            )],
        },
        Row {
            // A type whose schema states a bound AND a spelling for the same property: a value
            // breaking both is the two errors those two conditions are.
            case: "a stream name breaking the two conditions its schema states about it",
            stack: "count-stream-name-empty",
            resource_type: KINESIS_STREAM,
            properties: json!({"Name": ""}),
            errors: vec![
                (
                    length_failure_reason(&["Name"], Bound::Minimum(1), 0),
                    "Properties/Name".to_string(),
                ),
                (
                    pattern_failure_reason("", kinesis_name_pattern),
                    "Properties/Name".to_string(),
                ),
            ],
        },
        Row {
            // ...and the same declaration with a second property outside the range its schema
            // states: three conditions over two properties, three errors.
            case: "a stream breaking two conditions of one property and one of another",
            stack: "count-stream-name-and-retention",
            resource_type: KINESIS_STREAM,
            properties: json!({"Name": "", "RetentionPeriodHours": 1}),
            errors: vec![
                (
                    length_failure_reason(&["Name"], Bound::Minimum(1), 0),
                    "Properties/Name".to_string(),
                ),
                (
                    pattern_failure_reason("", kinesis_name_pattern),
                    "Properties/Name".to_string(),
                ),
                (
                    minimum_failure_reason(&["RetentionPeriodHours"], "1", RETENTION_MIN),
                    "Properties/RetentionPeriodHours".to_string(),
                ),
            ],
        },
    ]
}

/// The `(ValidationStatusReason, ValidationPath)` of every validation result `DescribeEvents`
/// reports for `stack`, in the order it reports them.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String)> {
    let (code, body) = call(router, "DescribeEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the operation's events must be readable, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| xml_text(event, "ValidationName").is_some())
        .map(|event| {
            (
                xml_text(event, "ValidationStatusReason").unwrap_or_default(),
                xml_text(event, "ValidationPath").unwrap_or_default(),
            )
        })
        .collect()
}

/// The `ResourceStatusReason` of every stack-level `CREATE_FAILED` event of `stack` — the
/// surface a client reads a refused deployment's own verdict off.
async fn stack_failure_reasons(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<String> {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the stack's events must be readable, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| {
            xml_text(event, "LogicalResourceId").as_deref() == Some(stack)
                && xml_text(event, "ResourceStatus").as_deref()
                    == Some(resource_status::CREATE_FAILED)
        })
        .map(|event| xml_text(event, "ResourceStatusReason").unwrap_or_default())
        .collect()
}

/// Every row: the stage collects one error per condition of the resource type's schema the
/// declaration breaks — and no error for a constraint only the owning API publishes — while the
/// refused stack reports that same number in the sentence it carries.
#[tokio::test]
async fn the_reported_count_is_the_number_of_schema_conditions_broken() {
    for row in rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own declaration, not what
        // another row left behind.
        let router = router();
        let template = json!({
            "Resources": {
                LOGICAL_ID: {"Type": row.resource_type, "Properties": row.properties},
            },
        })
        .to_string();

        let (code, created) = create_stack(&router, row.stack, &template, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the body declares a type AWS \
             publishes — got {code} {created}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;

        let results = validation_results(&router, case, row.stack).await;
        let expected: Vec<(String, String)> = row
            .errors
            .iter()
            .map(|(reason, path)| {
                (
                    reason.clone(),
                    format!("/Resources/{LOGICAL_ID}/{path}"),
                )
            })
            .collect();
        assert_eq!(
            results, expected,
            "case {case:?}: expected one validation result per condition of the type's schema \
             the declaration breaks, got {results:?}"
        );

        let reasons = stack_failure_reasons(&router, case, row.stack).await;
        if row.errors.is_empty() {
            // Nothing this stage judges was broken, so the stack carries no verdict of this
            // stage at all — whatever the service that owns the resource then made of the
            // declaration.
            assert!(
                !reasons
                    .iter()
                    .any(|reason| reason.contains(SUMMARY_PREFIX)),
                "case {case:?}: expected no pre-deployment validation verdict on the stack, got \
                 {reasons:?}"
            );
            continue;
        }
        let settled = xml_text(&described, "StackStatus").unwrap_or_default();
        assert_eq!(
            settled,
            status::ROLLBACK_COMPLETE,
            "case {case:?}: expected a refused declaration to roll the stack back, got \
             {settled:?} ({described})"
        );
        assert_eq!(
            reasons,
            vec![summary(row.errors.len())],
            "case {case:?}: expected the stack to report the {} error(s) the stage collected, \
             got {reasons:?}",
            row.errors.len()
        );
    }
}
