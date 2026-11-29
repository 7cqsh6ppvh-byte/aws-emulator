// SPDX-License-Identifier: CC0-1.0

//! `AWS::Detective::Graph` is a resource type a template may DECLARE, and the catalogue entries
//! behind the declaration say what a resource of the type REPORTS.
//!
//! The rule under test: **a resource type whose documented `Ref` is the ARN the owning service
//! mints is catalogued as such — its identity is service-assigned, its primary identifier is
//! the published ARN attribute, and that one attribute is what `Fn::GetAtt` reads — so a body
//! declaring it is admitted and the identifier it publishes is an ARN rather than the
//! `<stack>-<logical-id>-<suffix>` name CloudFormation generates for a resource whose
//! declaration names none.** This is the half of the rule this crate owns on its own.
//!
//! What the stack then DOES with the declaration — the call to Amazon Detective's own
//! `CreateGraph`, the ARN that service draws, the graph's removal with the stack — needs that
//! service mounted beside this one, so it lives in the router's own cross-service suite
//! (`core/router/tests/all/cloudformation_detective_graph_ref_is_its_arn.rs`).
//!
//! The rows differ along what the rule generalises over: whether the declaration carries
//! properties at all, the spelling of its `Tags` (the `[{Key, Value}]` list the type publishes
//! and the map form a template may also write), the template spelling (JSON and YAML), which
//! readers the outputs publish the identifier through, how many graphs one body declares, and
//! whether the declaration stands beside a resource of another type.

use service_com_amazonaws_cloudformation_cloudformation::state::primary_identifier;
use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    identity_is_service_assigned, published_attribute_names, replacement_properties,
    DETECTIVE_GRAPH, DETECTIVE_GRAPH_ARN_ATTRIBUTE,
};

use crate::stack_lifecycle::{call, create_stack, member, router, xml_text};

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which
/// no row here may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// One row: a template body declaring the type, and the name of the stack it is submitted
/// under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
}

fn rows() -> Vec<Row> {
    vec![
        // The reported body: the graph with no properties at all, with both readers of its
        // identity published side by side.
        Row {
            case: "no properties, Ref beside Fn::GetAtt Arn",
            stack_name: "detective-graph-admitted",
            template: format!(
                r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                     "Resources": {{"Graph": {{"Type": "{DETECTIVE_GRAPH}"}}}},
                     "Outputs": {{"GraphRef": {{"Value": {{"Ref": "Graph"}}}},
                       "GraphArn": {{"Value": {{"Fn::GetAtt": ["Graph", "{DETECTIVE_GRAPH_ARN_ATTRIBUTE}"]}}}}}}}}"#
            ),
        },
        // The type's own `Tags` as the `[{Key, Value}]` list it publishes, read back through
        // `Fn::Sub` as well.
        Row {
            case: "declared tags as a list of pairs, read through Fn::Sub",
            stack_name: "detective-graph-tagged",
            template: format!(
                r#"{{"Resources": {{"Graph": {{"Type": "{DETECTIVE_GRAPH}",
                       "Properties": {{"Tags": [{{"Key": "owner", "Value": "security"}},
                         {{"Key": "tier", "Value": "audit"}}]}}}}}},
                     "Outputs": {{"GraphSubstituted": {{"Value": {{"Fn::Sub": "${{Graph}}"}}}}}}}}"#
            ),
        },
        // The MAP spelling of the same property, which a template may also write.
        Row {
            case: "declared tags as a map",
            stack_name: "detective-graph-tag-map",
            template: format!(
                r#"{{"Resources": {{"Graph": {{"Type": "{DETECTIVE_GRAPH}",
                       "Properties": {{"Tags": {{"owner": "security"}}}}}}}}}}"#
            ),
        },
        // The YAML spelling with a short-form intrinsic.
        Row {
            case: "the YAML spelling",
            stack_name: "detective-graph-yaml",
            template: format!(
                "\
Resources:
  Behavior:
    Type: {DETECTIVE_GRAPH}
    Properties:
      Tags:
        - Key: team
          Value: soc
Outputs:
  GraphArn:
    Value: !GetAtt Behavior.{DETECTIVE_GRAPH_ARN_ATTRIBUTE}
"
            ),
        },
        // Two graphs in one body, beside a resource of another type: the catalogue admits
        // every type a body declares or none of them.
        Row {
            case: "two graphs beside a resource of another type",
            stack_name: "detective-graph-mixed",
            template: format!(
                r#"{{"Resources": {{
                     "First": {{"Type": "{DETECTIVE_GRAPH}"}},
                     "Second": {{"Type": "{DETECTIVE_GRAPH}"}},
                     "Topic": {{"Type": "AWS::SNS::Topic",
                       "Properties": {{"TopicName": "detective-graph-topic"}}}}}}}}"#
            ),
        },
    ]
}

/// Assert one answer admitted the body rather than refusing its resource types.
fn assert_admitted(case: &str, status: u16, body: &str) {
    let message = xml_text(body, "Message").unwrap_or_default();
    assert!(
        !message.starts_with(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected a type Amazon Web Services publishes to be recognised, got \
         {message:?}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for a body declaring a published type, got {status} \
         with body {body}"
    );
}

/// Every operation that submits a template for deployment admits a body declaring the type,
/// and so does the operation whose whole answer is a verdict on the body.
#[tokio::test]
async fn every_operation_that_takes_a_template_admits_a_detective_graph() {
    for row in rows() {
        let router = router();
        let (status, body) = create_stack(&router, row.stack_name, &row.template, &[]).await;
        assert_admitted(row.case, status, &body);
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            stack_id.contains(":stack/"),
            "case {:?}: expected CreateStack to answer a stack id, got {body}",
            row.case
        );

        let (status, body) = call(
            &router,
            "ValidateTemplate",
            &[member("TemplateBody", &row.template)],
        )
        .await;
        assert_admitted(row.case, status, &body);

        let (status, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", &format!("{}-change-set", row.stack_name)),
                member("ChangeSetName", "a-change-set"),
                member("ChangeSetType", "CREATE"),
                member("TemplateBody", &row.template),
            ],
        )
        .await;
        assert_admitted(row.case, status, &body);
    }
}

/// The catalogue entries the rule rests on: the type is published and recognised, a near-miss
/// spelling of it still is not, its identity is the one Amazon Detective assigns, and the one
/// return value it publishes is the ARN — which is also the primary identifier a client names
/// an existing graph by.
#[test]
fn the_catalogue_publishes_the_detective_graph_type_and_what_it_returns() {
    assert!(
        AWS_RESOURCE_TYPES.contains(&DETECTIVE_GRAPH),
        "expected {DETECTIVE_GRAPH:?} in the published catalogue, it is absent"
    );
    assert!(
        is_published(DETECTIVE_GRAPH) && is_recognized(DETECTIVE_GRAPH),
        "expected {DETECTIVE_GRAPH:?} to be a type a template may declare, it is not"
    );
    // The catalogue is a list of names, not a shape test: a name it does not carry stays
    // unrecognised however close it is to one it does.
    for misspelled in [
        "AWS::Detective::Graphs",
        "AWS::Detective::BehaviorGraph",
        "AWS::Detective::Member",
    ] {
        assert!(
            !is_recognized(misspelled),
            "expected {misspelled:?} to stay unrecognised, it is recognised"
        );
    }
    // `CreateGraph` takes no identifier at all, so the identifier in force is the one that
    // service answered rather than a name computed from the template.
    assert!(
        identity_is_service_assigned(DETECTIVE_GRAPH),
        "expected the type's identity to be the one Amazon Detective assigns, it is not"
    );
    assert_eq!(
        published_attribute_names(DETECTIVE_GRAPH),
        &[DETECTIVE_GRAPH_ARN_ATTRIBUTE],
        "expected the ARN to be the one return value the type publishes, got {:?}",
        published_attribute_names(DETECTIVE_GRAPH)
    );
    // "Ref returns the ARN of the behavior graph", so the ARN attribute is what a client
    // supplies to name an existing graph.
    assert_eq!(
        primary_identifier::properties(DETECTIVE_GRAPH),
        vec![DETECTIVE_GRAPH_ARN_ATTRIBUTE.to_string()],
        "expected the published ARN to be the type's primary identifier, got {:?}",
        primary_identifier::properties(DETECTIVE_GRAPH)
    );
    // "An account can only be the administrator account for one behavior graph within a
    // Region … it always returns the same behavior graph ARN. It does not create a new
    // behavior graph" — so no declared property can ask for a DIFFERENT graph, and none of
    // them replaces the resource.
    assert!(
        replacement_properties(DETECTIVE_GRAPH).is_empty(),
        "expected no property of the type to replace the graph, got {:?}",
        replacement_properties(DETECTIVE_GRAPH)
    );
}
