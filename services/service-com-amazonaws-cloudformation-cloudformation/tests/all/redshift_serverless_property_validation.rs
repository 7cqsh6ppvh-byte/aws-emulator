// SPDX-License-Identifier: CC0-1.0

//! A declared Amazon Redshift Serverless name outside the form its resource type publishes is
//! refused BEFORE anything is provisioned, and the refusal is readable as the operation's own
//! validation event.
//!
//! RULE under test: **a declared property value outside a condition its resource type's schema
//! publishes for that property — the spelling, the length bounds — fails the stage that runs
//! before any provider is invoked, which records one `VALIDATION_ERROR` operation event per
//! condition broken for the resource that declared it (`PROPERTY_VALIDATION`, `FAILED`, handled
//! by `FAIL`, the reason that condition is worded with and the JSON pointer of the property in
//! the submitted template) and the stack rolls back having created nothing; a value every
//! condition admits passes the stage and the declaration is deployed as written.**
//!
//! The rows differ along what the rule generalises over: the resource TYPE (the namespace and
//! the workgroup that serves one), the PROPERTY judged (two names over the lower-case alphabet
//! those resources are created under, the same name declared on the other type, and a track
//! name over a different alphabet), the form of the refused value (an upper-case character, an
//! underscore, a dot, a space, a character no alphabet of either property carries), the
//! CONDITION broken (the spelling, each published length bound, and both at once), and whether
//! the value is admitted at all.
//!
//! Nothing here waits out a span: every stack is polled to its terminal status.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::bounded_properties::{
    length_failure_reason, Bound, BOUNDED_PROPERTIES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::patterned_properties::{
    pattern_failure_reason, PATTERNED_PROPERTIES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::property_validation::PROPERTY_VALIDATION;
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, create_stack, member, router, settled_stack_status, xml_blocks, xml_text, REGION,
};

/// The two types under test, as a template declares them.
const NAMESPACE: &str = "AWS::RedshiftServerless::Namespace";
const WORKGROUP: &str = "AWS::RedshiftServerless::Workgroup";

/// The logical id every template below declares its resource under.
const DECLARED: &str = "Declared";

/// The `EventType` a validation result is reported under, from the model's own `EventType` enum
/// (`smithy_query(query="shape", shape="EventType")`).
const VALIDATION_ERROR: &str = "VALIDATION_ERROR";

/// `OperationEvent$ValidationStatus` for a validation the declaration did not pass, and
/// `OperationEvent$ValidationFailureMode` for one whose failure was handled by FAILING the
/// operation.
const FAILED: &str = "FAILED";
const FAIL: &str = "FAIL";

/// A namespace name every condition of that property admits, for the rows that judge another
/// property of another type.
const A_GOOD_NAMESPACE_NAME: &str = "retail-analytics-1";

/// The pattern the catalogue the stage judges against holds for one property of one type, read
/// from that catalogue rather than restated here, so the suite and the rule cannot drift apart.
fn published_pattern(resource_type: &str, property: &str) -> &'static str {
    PATTERNED_PROPERTIES
        .iter()
        .find(|row| row.resource_type == resource_type && row.property == [property])
        .map(|row| row.pattern)
        .unwrap_or_else(|| panic!("the pattern of {resource_type} {property} is catalogued"))
}

/// The length bounds that same catalogue holds for it, read the same way.
fn published_bounds(resource_type: &str, property: &str) -> (usize, usize) {
    let row = BOUNDED_PROPERTIES
        .iter()
        .find(|row| row.resource_type == resource_type && row.property == [property])
        .unwrap_or_else(|| panic!("the bounds of {resource_type} {property} are catalogued"));
    (
        row.min_length.expect("a published minimum"),
        row.max_length.expect("a published maximum"),
    )
}

/// What the stage must make of one declared value: the verdict the type's published contract
/// owes it.
enum Verdict {
    /// Every condition the type publishes for the property admits the value.
    Admitted,
    /// The value is outside the SPELLING the property publishes.
    Pattern,
    /// The value is shorter than the property's published `minLength`, which is that bound.
    TooShort(usize),
    /// ...and longer than its published `maxLength`.
    TooLong(usize),
    /// The value is shorter than that bound AND outside the spelling the property publishes:
    /// two conditions of the type's schema, each reported as its own error.
    TooShortAndOutsideThePattern(usize),
}

/// One row: the type declared, the property whose value the stage judges, the value stated for
/// it and the verdict the published contract owes that value.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    resource_type: &'static str,
    property: &'static str,
    value: String,
    verdict: Verdict,
}

fn rows() -> Vec<Row> {
    let (name_min, name_max) = published_bounds(NAMESPACE, "NamespaceName");
    let (track_min, track_max) = published_bounds(WORKGROUP, "TrackName");
    vec![
        // The reported class: a namespace name carrying upper-case characters, which the
        // lower-case alphabet the property publishes does not admit.
        Row {
            case: "a namespace name carrying upper-case characters",
            stack_name: "rss-namespace-upper-case",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "retail-BAD-analytics".to_string(),
            verdict: Verdict::Pattern,
        },
        // The same property, other characters outside the same alphabet.
        Row {
            case: "a namespace name carrying an underscore",
            stack_name: "rss-namespace-underscore",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "retail_analytics".to_string(),
            verdict: Verdict::Pattern,
        },
        Row {
            case: "a namespace name carrying a dot",
            stack_name: "rss-namespace-dot",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "retail.analytics".to_string(),
            verdict: Verdict::Pattern,
        },
        Row {
            case: "a namespace name carrying a space",
            stack_name: "rss-namespace-space",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "retail analytics".to_string(),
            verdict: Verdict::Pattern,
        },
        // ...and names that alphabet does admit: letters, digits and the hyphen.
        Row {
            case: "a namespace name over lower-case letters, digits and the hyphen",
            stack_name: "rss-namespace-admitted",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "retail-analytics-2026".to_string(),
            verdict: Verdict::Admitted,
        },
        Row {
            case: "a namespace name of digits alone",
            stack_name: "rss-namespace-digits",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "2026".to_string(),
            verdict: Verdict::Admitted,
        },
        // The published length bounds of that same property: each bound, and one character
        // past it.
        Row {
            case: "a namespace name at the published lower length bound",
            stack_name: "rss-namespace-shortest",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "a".repeat(name_min),
            verdict: Verdict::Admitted,
        },
        Row {
            case: "a namespace name at the published upper length bound",
            stack_name: "rss-namespace-longest",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "a".repeat(name_max),
            verdict: Verdict::Admitted,
        },
        Row {
            case: "a namespace name one character short of the lower bound",
            stack_name: "rss-namespace-too-short",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "a".repeat(name_min - 1),
            verdict: Verdict::TooShort(name_min),
        },
        Row {
            case: "a namespace name one character past the upper bound",
            stack_name: "rss-namespace-too-long",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "a".repeat(name_max + 1),
            verdict: Verdict::TooLong(name_max),
        },
        // Both conditions at once: a name under the lower bound whose characters are outside
        // the alphabet too is two errors, because the length and the spelling are two
        // conditions of the type's schema and neither stands in for the other.
        Row {
            case: "a namespace name both too short and outside its alphabet",
            stack_name: "rss-namespace-short-and-upper",
            resource_type: NAMESPACE,
            property: "NamespaceName",
            value: "AB".to_string(),
            verdict: Verdict::TooShortAndOutsideThePattern(name_min),
        },
        // Another TYPE, judged on its own name over the same alphabet.
        Row {
            case: "a workgroup name carrying upper-case characters",
            stack_name: "rss-workgroup-upper-case",
            resource_type: WORKGROUP,
            property: "WorkgroupName",
            value: "retail-BAD-compute".to_string(),
            verdict: Verdict::Pattern,
        },
        Row {
            case: "a workgroup name over lower-case letters, digits and the hyphen",
            stack_name: "rss-workgroup-admitted",
            resource_type: WORKGROUP,
            property: "WorkgroupName",
            value: "retail-compute-1".to_string(),
            verdict: Verdict::Admitted,
        },
        // ...and on the SAME property the other type publishes, which it declares to name the
        // namespace it serves: one pattern, judged wherever the property is declared.
        Row {
            case: "a workgroup naming its namespace with an upper-case character",
            stack_name: "rss-workgroup-namespace-upper",
            resource_type: WORKGROUP,
            property: "NamespaceName",
            value: "retail-Analytics".to_string(),
            verdict: Verdict::Pattern,
        },
        Row {
            case: "a workgroup naming its namespace one character past the upper bound",
            stack_name: "rss-workgroup-namespace-long",
            resource_type: WORKGROUP,
            property: "NamespaceName",
            value: "a".repeat(name_max + 1),
            verdict: Verdict::TooLong(name_max),
        },
        // A property of the same type over a DIFFERENT alphabet: letters, digits and the
        // underscore, so the hyphen its names are full of is what this one refuses.
        Row {
            case: "a workgroup track name carrying a hyphen, which its alphabet does not admit",
            stack_name: "rss-workgroup-track-hyphen",
            resource_type: WORKGROUP,
            property: "TrackName",
            value: "current-track".to_string(),
            verdict: Verdict::Pattern,
        },
        Row {
            case: "a workgroup track name over letters, digits and the underscore",
            stack_name: "rss-workgroup-track-admitted",
            resource_type: WORKGROUP,
            property: "TrackName",
            value: "current_2026".to_string(),
            verdict: Verdict::Admitted,
        },
        Row {
            case: "a workgroup track name at the published lower length bound",
            stack_name: "rss-workgroup-track-shortest",
            resource_type: WORKGROUP,
            property: "TrackName",
            value: "t".repeat(track_min),
            verdict: Verdict::Admitted,
        },
        Row {
            case: "a workgroup track name one character past the upper bound",
            stack_name: "rss-workgroup-track-too-long",
            resource_type: WORKGROUP,
            property: "TrackName",
            value: "t".repeat(track_max + 1),
            verdict: Verdict::TooLong(track_max),
        },
    ]
}

/// The property document a row declares: the type's own required handles, with the judged
/// property set to the value the row states.
fn properties(row: &Row) -> Value {
    let mut properties = match row.resource_type {
        WORKGROUP => json!({
            "WorkgroupName": "retail-compute",
            "NamespaceName": A_GOOD_NAMESPACE_NAME,
        }),
        _ => json!({
            "NamespaceName": A_GOOD_NAMESPACE_NAME,
            "DbName": "analytics",
            "AdminUsername": "estateadmin",
        }),
    };
    properties[row.property] = Value::String(row.value.clone());
    properties
}

/// The sentences the stage reports for one refused row, as the published contract words each
/// condition — one per condition the value breaks, in the order the stage reports them.
fn refusal_reasons(row: &Row) -> Vec<String> {
    let length = row.value.chars().count();
    let too_short = |bound| length_failure_reason(&[row.property], Bound::Minimum(bound), length);
    let misspelled =
        || pattern_failure_reason(&row.value, published_pattern(row.resource_type, row.property));
    match row.verdict {
        Verdict::Admitted => Vec::new(),
        Verdict::Pattern => vec![misspelled()],
        Verdict::TooShort(bound) => vec![too_short(bound)],
        Verdict::TooLong(bound) => vec![length_failure_reason(
            &[row.property],
            Bound::Maximum(bound),
            length,
        )],
        Verdict::TooShortAndOutsideThePattern(bound) => vec![too_short(bound), misspelled()],
    }
}

/// The validation RESULTS the operation's own events report for `stack`: one tuple per event
/// carrying a validation, in the order they are reported.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String, String, String, String, String)> {
    let (code, body) = call(router, "DescribeEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: the operation's events must be readable, got {code} {body}"
    );
    xml_blocks(&body, "member")
        .iter()
        .filter(|event| xml_text(event, "EventType").as_deref() == Some(VALIDATION_ERROR))
        .map(|event| {
            (
                xml_text(event, "LogicalResourceId").unwrap_or_default(),
                xml_text(event, "ValidationName").unwrap_or_default(),
                xml_text(event, "ValidationStatus").unwrap_or_default(),
                xml_text(event, "ValidationFailureMode").unwrap_or_default(),
                xml_text(event, "ValidationStatusReason").unwrap_or_default(),
                xml_text(event, "ValidationPath").unwrap_or_default(),
            )
        })
        .collect()
}

/// A value outside a condition its type publishes for the property fails the stage that runs
/// before any provider is invoked — naming the resource, the condition it broke and the
/// property's own path — while a value every condition admits passes it, whatever the stack then
/// does about the service that owns the resource.
#[tokio::test]
async fn a_name_outside_its_published_form_fails_property_validation() {
    for row in rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own declaration, not what
        // another row left behind.
        let router = router();
        let template = json!({
            "Resources": {
                DECLARED: { "Type": row.resource_type, "Properties": properties(&row) }
            }
        })
        .to_string();

        let (code, created) = create_stack(&router, row.stack_name, &template, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the body declares a type AWS \
             publishes — got {code} {created}"
        );

        let settled = settled_stack_status(case, &router, REGION, row.stack_name).await;
        let results = validation_results(&router, case, row.stack_name).await;
        let reasons = refusal_reasons(&row);
        if reasons.is_empty() {
            assert!(
                results.is_empty(),
                "case {case:?}: expected a value the published form admits to pass the stage, \
                 got {results:?}"
            );
            continue;
        }
        assert_eq!(
            settled,
            status::ROLLBACK_COMPLETE,
            "case {case:?}: expected a value outside the published form to roll the stack back, \
             got {settled:?}"
        );
        let expected: Vec<(String, String, String, String, String, String)> = reasons
            .into_iter()
            .map(|reason| {
                (
                    DECLARED.to_string(),
                    PROPERTY_VALIDATION.to_string(),
                    FAILED.to_string(),
                    FAIL.to_string(),
                    reason,
                    format!("/Resources/{DECLARED}/Properties/{}", row.property),
                )
            })
            .collect();
        assert_eq!(
            results, expected,
            "case {case:?}: expected one validation result per condition the refused value \
             breaks, got {results:?}"
        );
    }
}

/// The WORDING the spelling failure carries for this family, pinned literally beside the
/// alphabet each of the two properties publishes: the rows above build their expectation through
/// the same function the stage reports with, so pinning the sentence here is what keeps the two
/// from drifting together.
#[test]
fn the_refusal_sentence_is_worded_as_the_contract_words_it() {
    let rows: [(&str, String, &str); 2] = [
        (
            "a namespace name outside the alphabet its property publishes",
            pattern_failure_reason(
                "retail-BAD-analytics",
                published_pattern(NAMESPACE, "NamespaceName"),
            ),
            "Property value [retail-BAD-analytics] does not match pattern: ^[a-z0-9-]+$",
        ),
        (
            "a track name outside the alphabet its property publishes",
            pattern_failure_reason(
                "current-track",
                published_pattern(WORKGROUP, "TrackName"),
            ),
            "Property value [current-track] does not match pattern: ^[a-zA-Z0-9_]+$",
        ),
    ];
    for (case, reported, expected) in rows {
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }
}
