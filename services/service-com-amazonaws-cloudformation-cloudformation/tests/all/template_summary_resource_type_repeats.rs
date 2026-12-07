// SPDX-License-Identifier: CC0-1.0

//! HOW MANY `ResourceTypes` entries a `GetTemplateSummary` answers with, end to end over the
//! awsQuery wire.
//!
//! THE RULE: `ResourceTypes` is a LIST of the type of EVERY resource the summarised template
//! declares, so the list is exactly as long as that template's `Resources` section and a type
//! declared several times contributes one entry per declaration — it is never the
//! de-duplicated set of the distinct types, and a one-entry list is still a list. The rule is
//! about the ONE document the summary is computed from, so it holds whichever way the request
//! names that document: the body the request carries, the template the stack it names holds,
//! or the template the StackSet it names holds. The ORDER the entries read back in is the
//! projection's own, ascending by type name (`state::template_summary::resource_types`), which
//! is what the suites below expect wherever a body declares more than one type.
//!
//! The rows differ along what the rule generalises over: HOW MANY resources share one type
//! (from a single resource up to the documented per-template resource ceiling, the crate's
//! own `MAX_RESOURCES_PER_TEMPLATE`) and WHICH document the request names.
//!
//! What a summary reports ABOUT those types — the ascending order over mixed types, and the
//! per-TYPE reading of the same section in `ResourceIdentifierSummaries` — is
//! `template_summary_resource_types.rs`, whose reader of this member is the one used here.

use serde_json::json;

use service_com_amazonaws_cloudformation_cloudformation::state::template::MAX_RESOURCES_PER_TEMPLATE;

use crate::stack_lifecycle::{call, create_stack, member, router, settled_stack, xml_text};
use crate::template_summary::{summarise_body, summarise_stack};
use crate::template_summary_resource_types::reported_types;

/// `AWS::CloudFormation::WaitConditionHandle` is "a resource that has no properties", so a
/// body of any length can be written out of it and every one of them deploys.
const HANDLE: &str = "AWS::CloudFormation::WaitConditionHandle";
/// A second property-less type, for the rows that mix repeats with other declarations.
const TOPIC: &str = "AWS::SNS::Topic";

/// A JSON body declaring `declarations` as `(logical id, type)` pairs, written out as text so
/// the body states the order rather than a serializer.
fn body_of(declarations: &[(String, &str)]) -> String {
    let resources = declarations
        .iter()
        .map(|(id, resource_type)| format!(r#""{id}":{{"Type":"{resource_type}"}}"#))
        .collect::<Vec<String>>()
        .join(",");
    format!(r#"{{"Resources":{{{resources}}}}}"#)
}

/// `count` declarations of one type, their logical ids built off `prefix` so each declaration
/// is its own resource.
fn one_type(prefix: &str, resource_type: &'static str, count: usize) -> Vec<(String, &'static str)> {
    (0..count)
        .map(|index| (format!("{prefix}{index:04}"), resource_type))
        .collect()
}

#[tokio::test]
async fn resource_types_is_as_long_as_the_resources_section_whatever_the_count() {
    let router = router();
    // The COUNT is the dimension a client reads this list's length for: one resource, a
    // handful, and the documented ceiling on what a template may declare at all.
    for count in [1usize, 2, 3, 11, MAX_RESOURCES_PER_TEMPLATE] {
        let case = format!("{count} resources of one type");
        let template = body_of(&one_type("R", HANDLE, count));

        let (status, body) = summarise_body(&router, &template).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the body summarised, got {status} {body}"
        );

        let reported = reported_types(&body);
        assert_eq!(
            reported.len(),
            count,
            "case {case:?}: expected the list as long as the Resources section ({count} \
             entries), got {} ({reported:?})",
            reported.len()
        );
        assert_eq!(
            reported,
            vec![HANDLE.to_string(); count],
            "case {case:?}: expected every entry to be {HANDLE:?}, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn the_repeats_are_reported_whichever_document_the_summary_is_computed_from() {
    // Three resources of one type and two of another: a body whose distinct-type count (2)
    // differs from its resource count (5), so a collapsed list is visible at once.
    let mut declarations = one_type("Handle", HANDLE, 3);
    declarations.extend(one_type("Topic", TOPIC, 2));
    let template = body_of(&declarations);
    // The list every source must answer: one entry per declared resource, ascending by type
    // name, which for these two types puts the handles first.
    let expected: Vec<String> = {
        let mut entries = vec![HANDLE.to_string(); 3];
        entries.extend(vec![TOPIC.to_string(); 2]);
        entries.sort();
        entries
    };

    let router = router();

    // 1. The body the request carries.
    let (status, body) = summarise_body(&router, &template).await;
    assert_eq!(
        status, 200,
        "case \"the submitted body\": expected the body summarised, got {status} {body}"
    );
    let reported = reported_types(&body);
    assert_eq!(
        reported, expected,
        "case \"the submitted body\": expected {expected:?}, got {reported:?}"
    );

    // 2. The template a stack holds, named by stack name and by stack id — the same document,
    // reached through the stack that deployed it.
    let stack = "summary-repeated-types";
    let (status, created) = create_stack(&router, stack, &template, &[]).await;
    assert_eq!(
        status, 200,
        "case \"the stack to summarise\": expected the create to succeed, got {status} {created}"
    );
    let stack_id = xml_text(&created, "StackId").unwrap_or_else(|| {
        panic!("case \"the stack to summarise\": expected a StackId, got {created}")
    });
    let settled = settled_stack(&router, "the stack to summarise", stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case \"the stack to summarise\": expected the stack deployed, got {settled}"
    );

    for (case, identifier) in [
        ("the stack by name", stack.to_string()),
        ("the stack by id", stack_id),
    ] {
        let (status, body) = summarise_stack(&router, &identifier).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the stack's template summarised, got {status} {body}"
        );
        let reported = reported_types(&body);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }

    // 3. The template a StackSet holds, named by StackSet name and by StackSet id.
    let stack_set = "summary-repeated-types-set";
    let (status, created) = call(
        &router,
        "CreateStackSet",
        &[
            member("StackSetName", stack_set),
            member("TemplateBody", &template),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the StackSet to summarise\": expected the create to succeed, got {status} \
         {created}"
    );
    let stack_set_id = xml_text(&created, "StackSetId").unwrap_or_else(|| {
        panic!("case \"the StackSet to summarise\": expected a StackSetId, got {created}")
    });

    for (case, identifier) in [
        ("the StackSet by name", stack_set.to_string()),
        ("the StackSet by id", stack_set_id),
    ] {
        let (status, body) = call(
            &router,
            "GetTemplateSummary",
            &[member("StackSetName", &identifier)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the StackSet's template summarised, got {status} {body}"
        );
        let reported = reported_types(&body);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }

    // The same section spelled as YAML, the other language CloudFormation reads: the
    // cardinality is the section's, not the spelling's.
    let yaml = declarations
        .iter()
        .map(|(id, resource_type)| format!("  {id}:\n    Type: {resource_type}\n"))
        .collect::<Vec<String>>()
        .join("");
    let (status, body) = summarise_body(&router, &format!("Resources:\n{yaml}")).await;
    assert_eq!(
        status, 200,
        "case \"the same section spelled as YAML\": expected the body summarised, got {status} \
         {body}"
    );
    let reported = reported_types(&body);
    assert_eq!(
        reported, expected,
        "case \"the same section spelled as YAML\": expected {expected:?}, got {reported:?}"
    );

    // A control on the reader itself: a one-resource body reads back as a one-entry list, so
    // the repeats above are the body's and not the reader's.
    let one = json!({"Resources": {"Only": {"Type": TOPIC}}}).to_string();
    let (status, body) = summarise_body(&router, &one).await;
    assert_eq!(
        status, 200,
        "case \"one resource\": expected the body summarised, got {status} {body}"
    );
    let reported = reported_types(&body);
    assert_eq!(
        reported,
        vec![TOPIC.to_string()],
        "case \"one resource\": expected a single entry, got {reported:?}"
    );
}
