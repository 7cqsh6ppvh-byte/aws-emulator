// SPDX-License-Identifier: CC0-1.0

//! `AWS::Bedrock::Prompt`, `AWS::Bedrock::PromptVersion`, `AWS::Bedrock::FlowVersion` and
//! `AWS::Bedrock::FlowAlias` are resource types a template may DECLARE: every operation that
//! submits a template admits a body declaring one, and the catalogue entries behind that say
//! what a resource of each type is identified by and reports.
//!
//! The rule under test: **a resource type Amazon Web Services publishes belongs to the catalogue
//! a submitted template is held to, so a body declaring it is admitted and the type reports the
//! identity and the return values its own "Return values" section publishes** — the half of the
//! rule this crate owns on its own. It is the mirror of `unrecognized_resource_types.rs`, which
//! pins the other direction: a type CloudFormation does NOT know is refused `Template format
//! error: Unrecognized resource types: [<types>]`, and that refusal must never be the answer for
//! a type AWS publishes.
//!
//! What a stack then DOES with each declaration — the calls to Amazon Bedrock Agent's own
//! `CreatePrompt`, `CreatePromptVersion`, `CreateFlowVersion` and `CreateFlowAlias`, the
//! resources that service holds afterwards and their removal with the stack — needs that service
//! mounted beside this one, so it lives in the router's own cross-service suite
//! (`core/router/tests/all/cloudformation_provisions_bedrock_prompts_and_flow_versions.rs`).
//! This suite asserts admission and the catalogue, which is what a client sees before any
//! resource is attempted.
//!
//! The rows differ along what the rule generalises over: which of the four types the body
//! declares, whether the declaration names the resource, whether it carries a description, a
//! customer-managed key, variants or the type's own `Tags`, the template spelling (JSON and
//! YAML), how many resources one body declares, and whether a declaration stands beside a
//! resource of another type.

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    composite_identity_properties, identity_is_service_assigned, name_is_create_only,
    published_attribute_names, replacement_properties, BEDROCK_FLOW, BEDROCK_FLOW_ALIAS,
    BEDROCK_FLOW_VERSION, BEDROCK_PROMPT, BEDROCK_PROMPT_VERSION,
};

use crate::stack_lifecycle::{call, create_stack, member, router, xml_text};

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which no
/// row here may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// The execution role a declared flow runs as, of the form `FlowExecutionRoleArn`'s own pattern
/// requires (`^arn:aws(-[^:]+)?:iam::([0-9]{12})?:role/(service-role/)?.+$`).
const EXECUTION_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/cfn-authoring";

/// A customer-managed key a prompt may declare, of the form `KmsKeyArn`'s own pattern requires.
const KEY_ARN: &str = "arn:aws:kms:us-east-1:000000000000:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// A prompt ARN a version may be cut from, of the form the modelled `PromptArn` admits
/// (`^arn:aws:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:prompt/[0-9a-zA-Z]{10}(?::[0-9]{1,5})?$`).
const PROMPT_ARN: &str = "arn:aws:bedrock:us-east-1:000000000000:prompt/ABCDEFGHIJ";

/// A flow ARN a version or an alias may be declared on, of the form the modelled `FlowArn`
/// admits (`^arn:aws:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:flow/[0-9a-zA-Z]{10}$`).
const FLOW_ARN: &str = "arn:aws:bedrock:us-east-1:000000000000:flow/ABCDEFGHIJ";

/// One prompt VARIANT in the TEMPLATE's spelling — every property is the API member of the same
/// name with an upper-cased initial. `TemplateType` and the configuration union key are the
/// build-time model's own `PromptTemplateType` / `PromptTemplateConfiguration` values.
fn variant(name: &str) -> String {
    format!(
        r#"{{"Name": "{name}", "TemplateType": "TEXT",
            "TemplateConfiguration": {{"Text": {{"Text": "Summarise {{{{input}}}}.",
              "InputVariables": [{{"Name": "input"}}]}}}},
            "ModelId": "anthropic.claude-3-haiku-20240307-v1:0"}}"#
    )
}

/// One row: a template body declaring one of the four types, and the stack name it is submitted
/// under.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
}

fn rows() -> Vec<Row> {
    vec![
        // A named prompt with one variant it defaults to, its ARN read back through `Ref`.
        Row {
            case: "a named prompt whose DefaultVariant names its one variant",
            stack_name: "bedrock-prompt-admitted",
            template: format!(
                r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                     "Resources": {{"Prompt": {{"Type": "{BEDROCK_PROMPT}",
                       "Properties": {{"Name": "cfn-prompt-admitted",
                         "Description": "The prompt this stack deploys.",
                         "DefaultVariant": "primary",
                         "Variants": [{}]}}}}}},
                     "Outputs": {{"PromptArn": {{"Value": {{"Ref": "Prompt"}}}}}}}}"#,
                variant("primary")
            ),
        },
        // The prompt's name left to CloudFormation, a customer-managed key declared, and no
        // variants at all: `variants` is an optional member of `CreatePrompt`.
        Row {
            case: "an unnamed prompt over a customer-managed key, no variants",
            stack_name: "bedrock-prompt-generated-name",
            template: format!(
                r#"{{"Resources": {{"Prompt": {{"Type": "{BEDROCK_PROMPT}",
                     "Properties": {{"CustomerEncryptionKeyArn": "{KEY_ARN}"}}}}}},
                     "Outputs": {{"PromptId": {{"Value": {{"Fn::GetAtt": ["Prompt", "Id"]}}}}}}}}"#
            ),
        },
        // A prompt and a VERSION cut from it, the version naming the prompt through `Fn::GetAtt`
        // — the relation the two types are deployed in.
        Row {
            case: "a prompt and a version cut from it, in one body",
            stack_name: "bedrock-prompt-version-admitted",
            template: format!(
                r#"{{"Resources": {{
                     "Prompt": {{"Type": "{BEDROCK_PROMPT}",
                       "Properties": {{"Name": "cfn-prompt-versioned",
                         "DefaultVariant": "primary",
                         "Variants": [{}]}}}},
                     "Version": {{"Type": "{BEDROCK_PROMPT_VERSION}",
                       "Properties": {{"PromptArn": {{"Fn::GetAtt": ["Prompt", "Arn"]}},
                         "Description": "The first cut."}}}}}},
                     "Outputs": {{"VersionRef": {{"Value": {{"Ref": "Version"}}}}}}}}"#,
                variant("primary")
            ),
        },
        // A version cut from a prompt the template only NAMES, with the type's own `Tags`, in
        // the YAML spelling.
        Row {
            case: "a prompt version on a literal prompt ARN, YAML spelling",
            stack_name: "bedrock-prompt-version-yaml",
            template: format!(
                "\
Resources:
  Version:
    Type: {BEDROCK_PROMPT_VERSION}
    Properties:
      PromptArn: {PROMPT_ARN}
      Tags:
        team: platform
Outputs:
  VersionRef:
    Value: !Ref Version
"
            ),
        },
        // A flow, a VERSION of it and an ALIAS pointing at that version: three types in one
        // body, each naming the one before it.
        Row {
            case: "a flow, a version of it and an alias on that version",
            stack_name: "bedrock-flow-version-alias-admitted",
            template: format!(
                r#"{{"Resources": {{
                     "Flow": {{"Type": "{BEDROCK_FLOW}",
                       "Properties": {{"Name": "cfn-flow-versioned",
                         "ExecutionRoleArn": "{EXECUTION_ROLE_ARN}"}}}},
                     "Version": {{"Type": "{BEDROCK_FLOW_VERSION}",
                       "Properties": {{"FlowArn": {{"Fn::GetAtt": ["Flow", "Arn"]}},
                         "Description": "The first cut."}}}},
                     "Alias": {{"Type": "{BEDROCK_FLOW_ALIAS}",
                       "Properties": {{"FlowArn": {{"Fn::GetAtt": ["Flow", "Arn"]}},
                         "Name": "live",
                         "RoutingConfiguration": [
                           {{"FlowVersion": {{"Fn::GetAtt": ["Version", "Version"]}}}}]}}}}}},
                     "Outputs": {{"AliasRef": {{"Value": {{"Ref": "Alias"}}}}}}}}"#
            ),
        },
        // An alias on a flow the template only NAMES, carrying a concurrency configuration and
        // the type's own `Tags`, in the YAML spelling — beside a resource of another type.
        Row {
            case: "a flow alias with concurrency and tags, beside another type, YAML spelling",
            stack_name: "bedrock-flow-alias-yaml",
            template: format!(
                "\
Resources:
  Alias:
    Type: {BEDROCK_FLOW_ALIAS}
    Properties:
      FlowArn: {FLOW_ARN}
      Name: staging
      Description: The alias clients invoke.
      RoutingConfiguration:
        - FlowVersion: '1'
      ConcurrencyConfiguration:
        Type: Automatic
        MaxConcurrency: 4
      Tags:
        team: platform
  Topic:
    Type: AWS::SNS::Topic
    Properties:
      TopicName: bedrock-authoring-topic
Outputs:
  AliasRef:
    Value: !Ref Alias
"
            ),
        },
        // Two versions of one flow in a single body: the catalogue admits every type a body
        // declares or none of them, however many times it declares one.
        Row {
            case: "two flow versions in one body",
            stack_name: "bedrock-flow-two-versions",
            template: format!(
                r#"{{"Resources": {{
                     "First": {{"Type": "{BEDROCK_FLOW_VERSION}",
                       "Properties": {{"FlowArn": "{FLOW_ARN}"}}}},
                     "Second": {{"Type": "{BEDROCK_FLOW_VERSION}",
                       "Properties": {{"FlowArn": "{FLOW_ARN}",
                         "Description": "The second cut."}}}}}}}}"#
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

/// Every operation that submits a template for deployment admits a body declaring one of these
/// types, and so does the operation whose whole answer is a verdict on the body.
#[tokio::test]
async fn every_operation_that_takes_a_template_admits_the_authoring_types() {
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

/// The catalogue entries the rule rests on, one row per type: it is published and recognised,
/// its identity is the owning service's, and it reports the attributes and the identifier its
/// own "Return values" section publishes.
///
/// The expected values are each type's own published set: a prompt and a cut prompt version
/// publish the ARN Amazon Bedrock Agent minted, the id inside it and the version in force; a
/// flow version publishes the number the cut was given and the flow's id, carrying no ARN of its
/// own; and a flow alias publishes the alias ARN, the id that service minted and the flow's id.
#[test]
fn the_catalogue_publishes_each_authoring_type_and_what_it_returns() {
    // (the type, the attributes it publishes, the properties its composite identity joins)
    let rows: &[(&str, &[&str], &[&str])] = &[
        (BEDROCK_PROMPT, &["Arn", "Id", "Version"], &[]),
        (BEDROCK_PROMPT_VERSION, &["Arn", "Id", "Version"], &[]),
        (
            BEDROCK_FLOW_VERSION,
            &["FlowId", "Version"],
            &["FlowArn", "Version"],
        ),
        (
            BEDROCK_FLOW_ALIAS,
            &["Arn", "FlowId", "Id"],
            &["Arn", "FlowArn"],
        ),
    ];
    for (resource_type, attributes, identity) in rows {
        assert!(
            AWS_RESOURCE_TYPES.contains(resource_type),
            "case {resource_type:?}: expected the type in the published catalogue, it is absent"
        );
        assert!(
            is_published(resource_type) && is_recognized(resource_type),
            "case {resource_type:?}: expected a type a template may declare, it is not"
        );
        // Every one of these identities is the owning service's: it mints the prompt id, the
        // alias id and the ARNs around them, and it NUMBERS every version it cuts.
        assert!(
            identity_is_service_assigned(resource_type),
            "case {resource_type:?}: expected the identity to be the owning service's, it is not"
        );
        assert_eq!(
            published_attribute_names(resource_type),
            *attributes,
            "case {resource_type:?}: expected the type's published attributes, got {:?}",
            published_attribute_names(resource_type)
        );
        assert_eq!(
            composite_identity_properties(resource_type),
            *identity,
            "case {resource_type:?}: expected the properties its identity joins, got {:?}",
            composite_identity_properties(resource_type)
        );
    }

    // The catalogue is a list of names, not a shape test: a name it does not carry stays
    // unrecognised however close it is to one it does.
    for misspelled in [
        "AWS::Bedrock::Prompts",
        "AWS::Bedrock::PromptVersions",
        "AWS::Bedrock::FlowVersions",
        "AWS::Bedrock::FlowAliases",
        "AWS::BedrockPrompt::Prompt",
    ] {
        assert!(
            !is_recognized(misspelled),
            "case {misspelled:?}: expected the name to stay unrecognised, it is recognised"
        );
    }

    // `UpdatePrompt` and `UpdateFlowAlias` each take the resource's identity together with a new
    // required `name`, so renaming one modifies it rather than recreating it; the resource each
    // of the three CHILD types belongs to is create-only, no call of that service moving a
    // version or an alias to another prompt or flow.
    for renamed_in_place in [BEDROCK_PROMPT, BEDROCK_FLOW_ALIAS] {
        assert!(
            !name_is_create_only(renamed_in_place),
            "case {renamed_in_place:?}: expected a rename to be applied in place, it is reported \
             as create-only"
        );
    }
    for (resource_type, create_only) in [
        (BEDROCK_PROMPT_VERSION, "PromptArn"),
        (BEDROCK_FLOW_VERSION, "FlowArn"),
        (BEDROCK_FLOW_ALIAS, "FlowArn"),
    ] {
        assert!(
            replacement_properties(resource_type).contains(&create_only),
            "case {resource_type:?}: expected {create_only:?} to replace the resource, got {:?}",
            replacement_properties(resource_type)
        );
    }
    // A prompt itself has no create-only property: every member of its declaration but the tags
    // is a member of `UpdatePrompt`, so a changed declaration reaches the prompt in place.
    assert!(
        replacement_properties(BEDROCK_PROMPT).is_empty(),
        "case {BEDROCK_PROMPT:?}: expected no create-only property, got {:?}",
        replacement_properties(BEDROCK_PROMPT)
    );
}
