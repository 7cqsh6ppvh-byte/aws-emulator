// SPDX-License-Identifier: CC0-1.0

//! What a conformance pack's deployment does with a template whose declared Config rule
//! Config would not create, end to end over the wire.
//!
//! The rule pinned here: a conformance pack's deployment CREATES the Config rules its
//! template declares, so a declared rule whose own definition is one `PutConfigRule`
//! would refuse — an `Owner` that is none of the values the model declares, a rule that
//! names neither the evaluator it is identified by (`Source$SourceIdentifier`) nor the
//! policy that evaluates a `CUSTOM_POLICY` rule (`Source$CustomPolicyDetails`), or a
//! `Scope` that selects along both of a scope's dimensions — is a rule the deployment
//! cannot create. Such a deployment creates NOTHING: the pack settles in the modelled
//! `CREATE_FAILED` state carrying the reason it failed for (naming the rule the template
//! declared), no CloudFormation stack is created, and none of the template's rules is
//! written. A template whose every declared rule Config WOULD create deploys: the pack
//! settles `CREATE_COMPLETE`, carries a stack ARN and no reason, and its rules are
//! reported under the names Config gives a pack's rules.
//!
//! The rows differ along what the rule generalises over: which member of the declaration
//! is the one Config refuses (the owner, the source identifier, the custom policy, the
//! scope), which owner the declaration carries, and how many rules the template declares
//! and which of them is the unusable one. Every case drives the emulator the way a client
//! does — an `awsJson1_1` `POST /` through the same `MultiServiceRouter` the production
//! router builds — using the `Emulator` harness `config_setup_and_rule_loop` defines.
//!
//! The one precondition of a declared rule that another service answers — the AWS Lambda
//! function a `CUSTOM_LAMBDA` rule is evaluated by — is driven from
//! `core/router/tests/all/config_pack_rule_evaluator_is_lambdas_answer.rs`, because only a
//! mounted Lambda can answer it; the row below that declares one here is the control for
//! an emulator with no Lambda to ask, where nothing is established and nothing is refused.

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::state::{
    conformance_pack_rule_name, CONFORMANCE_PACK_STATE_CREATE_COMPLETE,
    CONFORMANCE_PACK_STATE_CREATE_FAILED,
};

use crate::config_setup_and_rule_loop::Emulator;
use crate::conformance_pack_rule_names::rule_names;
use crate::conformance_pack_type_and_stack_identity::settled;

/// The resource type a conformance pack template declares a Config rule as, from
/// `PutConformancePack`'s own model doc.
const CONFIG_RULE_TYPE: &str = "AWS::Config::ConfigRule";

/// The `Owner` values the model declares for a rule's `Source`
/// (`smithy_query(query="shape", shape="Owner")`): `CUSTOM_LAMBDA`, `AWS`,
/// `CUSTOM_POLICY`.
const OWNER_AWS: &str = "AWS";
/// See [`OWNER_AWS`].
const OWNER_CUSTOM_LAMBDA: &str = "CUSTOM_LAMBDA";
/// See [`OWNER_AWS`].
const OWNER_CUSTOM_POLICY: &str = "CUSTOM_POLICY";

/// A Config managed rule identifier a well-formed declaration names.
const MANAGED_IDENTIFIER: &str = "S3_BUCKET_VERSIONING_ENABLED";

/// The runtime a `CUSTOM_POLICY` rule's policy is written for
/// (`CustomPolicyDetails$PolicyRuntime`).
const POLICY_RUNTIME: &str = "guard-2.x.x";

/// One Guard rule, as `CustomPolicyDetails$PolicyText` carries it.
const POLICY_TEXT: &str = "rule tagged when resourceType == \"AWS::S3::Bucket\" { \
                           configuration.name exists }";

/// One declared rule of a row's template: the name the template gives it and the
/// `Properties` members beside that name.
struct Declared {
    /// `Properties.ConfigRuleName`.
    name: &'static str,
    /// The `Properties` the resource declares beside its name.
    properties: Value,
}

/// One row: the case, the rules the template declares, and the name of the declared rule
/// the deployment cannot create — `None` for a template it can deploy whole.
struct Row {
    case: &'static str,
    declared: Vec<Declared>,
    unusable: Option<&'static str>,
}

/// A template declaring one resource per entry of `declared`.
fn template(declared: &[Declared]) -> String {
    let resources: serde_json::Map<String, Value> = declared
        .iter()
        .enumerate()
        .map(|(index, rule)| {
            let mut properties = rule.properties.clone();
            properties["ConfigRuleName"] = json!(rule.name);
            (
                format!("Rule{index}"),
                json!({ "Type": CONFIG_RULE_TYPE, "Properties": properties }),
            )
        })
        .collect();
    json!({ "Resources": resources }).to_string()
}

/// A declaration Config creates without question: an Amazon Web Services-owned rule
/// naming one of Config's managed rules.
fn well_formed(name: &'static str) -> Declared {
    Declared {
        name,
        properties: json!({
            "Source": { "Owner": OWNER_AWS, "SourceIdentifier": MANAGED_IDENTIFIER },
        }),
    }
}

/// The deployments this suite reads back.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a template whose only rule is one Config creates",
            declared: vec![well_formed("managed-rule")],
            unusable: None,
        },
        Row {
            case: "a Custom Policy rule carrying the policy that evaluates it",
            declared: vec![Declared {
                name: "policy-rule",
                properties: json!({
                    "Source": {
                        "Owner": OWNER_CUSTOM_POLICY,
                        "CustomPolicyDetails": {
                            "PolicyRuntime": POLICY_RUNTIME,
                            "PolicyText": POLICY_TEXT,
                            "EnableDebugLogDelivery": true,
                        },
                    },
                }),
            }],
            unusable: None,
        },
        Row {
            case: "a Custom Lambda rule naming a function, with no Lambda to ask",
            declared: vec![Declared {
                name: "lambda-rule",
                properties: json!({
                    "Source": {
                        "Owner": OWNER_CUSTOM_LAMBDA,
                        "SourceIdentifier":
                            "arn:aws:lambda:us-east-1:000000000000:function:evaluator",
                    },
                }),
            }],
            unusable: None,
        },
        Row {
            case: "an owner the model does not declare",
            declared: vec![Declared {
                name: "unowned-rule",
                properties: json!({
                    "Source": { "Owner": "AWS_MANAGED", "SourceIdentifier": MANAGED_IDENTIFIER },
                }),
            }],
            unusable: Some("unowned-rule"),
        },
        Row {
            case: "an Amazon Web Services-owned rule naming no managed rule",
            declared: vec![Declared {
                name: "identifierless-rule",
                properties: json!({ "Source": { "Owner": OWNER_AWS } }),
            }],
            unusable: Some("identifierless-rule"),
        },
        Row {
            case: "a Custom Lambda rule naming no function",
            declared: vec![Declared {
                name: "evaluatorless-rule",
                properties: json!({
                    "Source": { "Owner": OWNER_CUSTOM_LAMBDA, "SourceIdentifier": "   " },
                }),
            }],
            unusable: Some("evaluatorless-rule"),
        },
        Row {
            case: "a Custom Policy rule declaring no policy",
            declared: vec![Declared {
                name: "policyless-rule",
                properties: json!({ "Source": { "Owner": OWNER_CUSTOM_POLICY } }),
            }],
            unusable: Some("policyless-rule"),
        },
        Row {
            case: "a rule scoped by both a resource and a tag",
            declared: vec![Declared {
                name: "double-scoped-rule",
                properties: json!({
                    "Source": { "Owner": OWNER_AWS, "SourceIdentifier": MANAGED_IDENTIFIER },
                    "Scope": {
                        "ComplianceResourceTypes": ["AWS::S3::Bucket"],
                        "TagKey": "owner",
                    },
                }),
            }],
            unusable: Some("double-scoped-rule"),
        },
        Row {
            case: "two rules, the second of which Config would not create",
            declared: vec![
                well_formed("first-rule"),
                Declared {
                    name: "second-rule",
                    properties: json!({ "Source": { "Owner": OWNER_AWS } }),
                },
            ],
            unusable: Some("second-rule"),
        },
        Row {
            case: "two rules, the first of which Config would not create",
            declared: vec![
                Declared {
                    name: "leading-rule",
                    properties: json!({ "Source": { "Owner": "custom_lambda" } }),
                },
                well_formed("trailing-rule"),
            ],
            unusable: Some("leading-rule"),
        },
        Row {
            case: "two rules Config creates",
            declared: vec![well_formed("one-rule"), well_formed("other-rule")],
            unusable: None,
        },
    ]
}

#[tokio::test]
async fn a_pack_declaring_a_rule_config_would_not_create_settles_in_the_failed_state() {
    for row in rows() {
        let emulator = Emulator::new();
        let pack = "declared-rule-pack";
        emulator
            .ok(
                "PutConformancePack",
                &json!({
                    "ConformancePackName": pack,
                    "TemplateBody": template(&row.declared),
                }),
            )
            .await;
        let detail = settled(row.case, &emulator, pack).await;
        let pack_id = detail["ConformancePackId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: expected the pack id, got {detail}", row.case))
            .to_string();
        let mut reported = rule_names(row.case, &emulator).await;
        reported.sort();

        match row.unusable {
            None => {
                assert_eq!(
                    detail["ConformancePackState"].as_str(),
                    Some(CONFORMANCE_PACK_STATE_CREATE_COMPLETE),
                    "case {:?}: a deployment Config can perform completes, got {detail}",
                    row.case
                );
                assert!(
                    detail["ConformancePackStatusReason"].is_null(),
                    "case {:?}: a deployment that succeeded carries no failure reason, got \
                     {detail}",
                    row.case
                );
                assert!(
                    detail["StackArn"].as_str().is_some(),
                    "case {:?}: a deployment that was performed created a stack, got {detail}",
                    row.case
                );
                let mut expected: Vec<String> = row
                    .declared
                    .iter()
                    .map(|rule| conformance_pack_rule_name(rule.name, &pack_id))
                    .collect();
                expected.sort();
                assert_eq!(
                    reported, expected,
                    "case {:?}: expected the declared rules under the names Config gives a \
                     pack's rules, got {reported:?}",
                    row.case
                );
            }
            Some(unusable) => {
                assert_eq!(
                    detail["ConformancePackState"].as_str(),
                    Some(CONFORMANCE_PACK_STATE_CREATE_FAILED),
                    "case {:?}: a deployment Config cannot perform is \
                     {CONFORMANCE_PACK_STATE_CREATE_FAILED}, got {detail}",
                    row.case
                );
                let reason = detail["ConformancePackStatusReason"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {:?}: expected a failure reason, got {detail}", row.case)
                    });
                assert!(
                    reason.contains(unusable),
                    "case {:?}: the reason names the declared rule that cannot be created, got \
                     {reason:?}",
                    row.case
                );
                assert!(
                    detail.get("StackArn").is_none(),
                    "case {:?}: a deployment that created no stack reports no StackArn member \
                     at all, got {detail}",
                    row.case
                );
                // Nothing of the template was created — not even the rules beside the one
                // that could not be.
                assert!(
                    reported.is_empty(),
                    "case {:?}: a deployment that failed creates no Config rule, got \
                     {reported:?}",
                    row.case
                );

                // And the same pack redeployed from a template Config CAN perform completes,
                // which is what shows the failure was decided by the declaration rather than
                // by the pack.
                emulator
                    .ok(
                        "PutConformancePack",
                        &json!({
                            "ConformancePackName": pack,
                            "TemplateBody": template(&[well_formed("repaired-rule")]),
                        }),
                    )
                    .await;
                let redeployed = settled(row.case, &emulator, pack).await;
                assert_eq!(
                    redeployed["ConformancePackState"].as_str(),
                    Some(CONFORMANCE_PACK_STATE_CREATE_COMPLETE),
                    "case {:?}: the repaired redeploy completes, got {redeployed}",
                    row.case
                );
                assert!(
                    redeployed["ConformancePackStatusReason"].is_null()
                        && redeployed["StackArn"].as_str().is_some(),
                    "case {:?}: the performed deployment drops the reason and creates the \
                     stack, got {redeployed}",
                    row.case
                );
                let after = rule_names(row.case, &emulator).await;
                assert_eq!(
                    after,
                    vec![conformance_pack_rule_name("repaired-rule", &pack_id)],
                    "case {:?}: the redeploy created the rule its template declared, got \
                     {after:?}",
                    row.case
                );
            }
        }
    }
}
