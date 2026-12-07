// SPDX-License-Identifier: CC0-1.0

//! The tag set every AWS AppConfig resource a stack owns carries once that stack has UPDATED
//! it, and the ARN each of those resources publishes.
//!
//! RULE 1: a stack UPDATE reconciles the tag set CloudFormation is the source of onto the LIVE
//! resource through the owning service's own tagging calls — every AppConfig `Tags` member is
//! on a create, and no call that changes one of these resources carries a tag
//! (`smithy_query(query="operation",operation="UpdateApplication,UpdateEnvironment,UpdateConfigurationProfile,UpdateDeploymentStrategy,UpdateExtension,UpdateExtensionAssociation")`)
//! — so the keys the template and the stack now state are in force on the resource's ARN
//! immediately (`appconfig:ListTagsForResource`), a key a previous deployment of the stack gave
//! the resource and no longer states is taken away, and a key written through that service's own
//! `appconfig:TagResource` is none of CloudFormation's and survives the update untouched.
//!
//! RULE 2: the ARN a stack publishes for one of these resources is the ARN the owning service
//! resolves for it — the one its create answered where that call answers one, and otherwise
//! AppConfig's own ARN for the identifiers it assigned, which is the resource portion its
//! tagging operations resolve. Nothing here is addressed by an ARN built from the name
//! CloudFormation decided, which addresses no resource that service holds.
//!
//! The rows differ along what the rules generalise over: which AppConfig type the resource is
//! (all six whose tags that surface addresses — the application, its environment, a
//! configuration profile, a deployment strategy, an extension and an association of one), how
//! the tag set moves (a value re-valued, a key added, a key dropped, a set left exactly as it
//! was while the stack's own tags change), where the change is stated (the resource's own `Tags`
//! or the stack's), and whether a key was put on the live resource out of band.
//!
//! `appconfig_estate_provisioning.rs` is the suite for the identifiers the estate's types
//! publish and `appconfig_extension_provisioning.rs` the suite for the extension and its
//! association; this one is the suite for what those resources' ARNs and tags are. No expected
//! value is read out of the answer being checked: each tag set is computed from what the row
//! states, and the ARNs the reads are taken by are the ones the stack publishes. Everything goes
//! over the wire each service speaks through the one router `harness.rs` builds.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appconfig_estate_provisioning::appconfig;
use crate::harness::{
    call, create_stack, member, router, settled_stack, xml_text, xml_texts, REGION,
};
use crate::lambda_function_stack_tags::{percent_encoded, tag_members};

/// The logical ids every template here declares its resources under.
const APPLICATION: &str = "App";
const ENVIRONMENT: &str = "Env";
const PROFILE: &str = "Profile";
const STRATEGY: &str = "Strategy";
const EXTENSION: &str = "Ext";
const ASSOCIATION: &str = "Assoc";

/// The one action every extension here declares, at one of AppConfig's action points: an action
/// carries a name and the URI of the target that service invokes, and `ActionsMap` takes one
/// list of exactly one action per point
/// (`smithy_query(query="shape",shape="ActionsMap,Action,ActionPoint")`).
fn actions() -> Value {
    json!({
        "ON_DEPLOYMENT_START": [{
            "Name": "a-notification",
            "Uri": format!("arn:aws:events:{REGION}:000000000000:event-bus/default")
        }]
    })
}

/// A declared `Tags` property as the `[{Key, Value}]` list a template writes it in.
fn declared_tags(tags: &[(&str, &str)]) -> Value {
    Value::Array(
        tags.iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect(),
    )
}

/// The stack's outputs, keyed by `OutputKey`.
///
/// The answer carries one `OutputValue` per `OutputKey`, so the two parallel lists zip: an
/// output row reported with a key and no value is one a client cannot read at all.
fn outputs_of(case: &str, described: &str) -> BTreeMap<String, String> {
    let keys = xml_texts(described, "OutputKey");
    let values = xml_texts(described, "OutputValue");
    assert_eq!(
        keys.len(),
        values.len(),
        "case {case:?}: expected one OutputValue per OutputKey {keys:?}, got {values:?} in \
         {described}"
    );
    keys.into_iter().zip(values).collect()
}

/// One output's value, or a panic naming the case and what was there.
fn output(outputs: &BTreeMap<String, String>, key: &str, case: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?}, got {outputs:?}"))
}

/// `appconfig:ListTagsForResource(ResourceArn)` as the map a client reads, beside the status
/// that read answered: the tags AppConfig holds on the resource right now.
async fn read_tags(
    router: &MultiServiceRouter,
    arn: &str,
) -> (u16, BTreeMap<String, String>) {
    let (status, read) = appconfig(
        router,
        "GET",
        &format!("/tags/{}", percent_encoded(arn)),
        None,
    )
    .await;
    let held = read
        .get("Tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default();
    (status, held)
}

/// Those tags, for a read that must resolve: an ARN that addresses nothing is exactly the defect
/// RULE 2 is about.
async fn held_tags(router: &MultiServiceRouter, case: &str, arn: &str) -> BTreeMap<String, String> {
    let (status, held) = read_tags(router, arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource({arn:?}) must answer 200, got {status}"
    );
    held
}

/// `appconfig:TagResource`: put `tags` on the resource `arn` names, outside the template.
async fn tag_out_of_band(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    tags: &[(&str, &str)],
) {
    if tags.is_empty() {
        return;
    }
    let body = json!({
        "Tags": tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
            .collect::<Map<String, Value>>()
    });
    let (status, answered) = appconfig(
        router,
        "POST",
        &format!("/tags/{}", percent_encoded(arn)),
        Some(&body),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: TagResource({arn:?}) must be accepted, got {status} {answered}"
    );
}

/// The tag set a resource must end up carrying: the keys its declaration states, the keys the
/// stack states that the declaration does not, and every key put on it out of band that neither
/// states.
///
/// The three `aws:cloudformation:*` records CloudFormation keeps are not among them: AppConfig's
/// own tag-key rule refuses the reserved namespace to a caller, so no provisioning call carries
/// one.
fn expected_tags(
    declared: &[(&str, &str)],
    stack_tags: &[(&str, &str)],
    out_of_band: &[(&str, &str)],
) -> BTreeMap<String, String> {
    let mut expected: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in out_of_band.iter().chain(stack_tags).chain(declared) {
        expected.insert((*key).to_string(), (*value).to_string());
    }
    expected
}

/// One row of the tag table: how the tag set the stack is the source of moves.
struct Tagging {
    case: &'static str,
    stack: &'static str,
    /// The tags each resource's own declaration asks for, before and after the update.
    declared_before: &'static [(&'static str, &'static str)],
    declared_after: &'static [(&'static str, &'static str)],
    /// The stack-level `Tags` the create supplies, and the ones the update supplies.
    stack_before: &'static [(&'static str, &'static str)],
    stack_after: &'static [(&'static str, &'static str)],
    /// What `appconfig:TagResource` put on each live resource between the create and the
    /// update, which is none of CloudFormation's to take away.
    out_of_band: &'static [(&'static str, &'static str)],
}

const TAGGINGS: &[Tagging] = &[
    Tagging {
        case: "a declared value re-valued on every resource",
        stack: "appconfig-tags-revalued",
        declared_before: &[("sim2real-stage", "beta")],
        declared_after: &[("sim2real-stage", "prod")],
        stack_before: &[("owner-team", "platform")],
        stack_after: &[("owner-team", "platform")],
        out_of_band: &[],
    },
    Tagging {
        case: "a declared value re-valued and a key added, with a key dropped",
        stack: "appconfig-tags-added-dropped",
        declared_before: &[("sim2real-stage", "beta"), ("retired", "yes")],
        declared_after: &[("sim2real-stage", "prod"), ("sim2real-owner", "payments")],
        stack_before: &[("owner-team", "platform")],
        stack_after: &[("owner-team", "platform")],
        out_of_band: &[],
    },
    Tagging {
        case: "the stack's own Tags alone changed, with a key set out of band on each resource",
        stack: "appconfig-tags-stack-only",
        declared_before: &[("sim2real-stage", "beta")],
        declared_after: &[("sim2real-stage", "beta")],
        stack_before: &[("environment", "test"), ("retired-key", "yes")],
        stack_after: &[("environment", "production")],
        out_of_band: &[("set-out-of-band", "kept")],
    },
];

/// The whole AppConfig estate a row declares: every one of the six types whose tags that
/// service's tagging operations address, each carrying the row's declared tag set, with the ARN
/// of each published as an output.
fn tagged_template(stack: &str, tags: &[(&str, &str)]) -> String {
    let declared = declared_tags(tags);
    json!({
        "Resources": {
            APPLICATION: {
                "Type": "AWS::AppConfig::Application",
                "Properties": {
                    "Name": format!("{stack}-application"),
                    "Tags": declared.clone()
                }
            },
            ENVIRONMENT: {
                "Type": "AWS::AppConfig::Environment",
                "Properties": {
                    "ApplicationId": { "Ref": APPLICATION },
                    "Name": format!("{stack}-environment"),
                    "Tags": declared.clone()
                }
            },
            PROFILE: {
                "Type": "AWS::AppConfig::ConfigurationProfile",
                "Properties": {
                    "ApplicationId": { "Ref": APPLICATION },
                    "Name": format!("{stack}-profile"),
                    "LocationUri": "hosted",
                    "Tags": declared.clone()
                }
            },
            STRATEGY: {
                "Type": "AWS::AppConfig::DeploymentStrategy",
                "Properties": {
                    "Name": format!("{stack}-strategy"),
                    // The two spellings a template gives a number, one each.
                    "DeploymentDurationInMinutes": 0,
                    "GrowthFactor": "100",
                    "ReplicateTo": "NONE",
                    "Tags": declared.clone()
                }
            },
            EXTENSION: {
                "Type": "AWS::AppConfig::Extension",
                "Properties": {
                    "Name": format!("{stack}-extension"),
                    "Actions": actions(),
                    "Tags": declared.clone()
                }
            },
            ASSOCIATION: {
                "Type": "AWS::AppConfig::ExtensionAssociation",
                "Properties": {
                    "ExtensionIdentifier": { "Ref": EXTENSION },
                    "ResourceIdentifier": { "Ref": APPLICATION },
                    "Tags": declared
                }
            }
        },
        "Outputs": {
            "AppId": { "Value": { "Ref": APPLICATION } },
            "AppArn": { "Value": { "Fn::GetAtt": [APPLICATION, "Arn"] } },
            "EnvArn": { "Value": { "Fn::GetAtt": [ENVIRONMENT, "Arn"] } },
            "ProfileArn": { "Value": { "Fn::GetAtt": [PROFILE, "Arn"] } },
            "StrategyArn": { "Value": { "Fn::GetAtt": [STRATEGY, "Arn"] } },
            "ExtArn": { "Value": { "Fn::GetAtt": [EXTENSION, "Arn"] } },
            "AssocArn": { "Value": { "Fn::GetAtt": [ASSOCIATION, "Arn"] } },
            "AssocResourceArn": { "Value": { "Fn::GetAtt": [ASSOCIATION, "ResourceArn"] } },
            "AssocExtensionArn": { "Value": { "Fn::GetAtt": [ASSOCIATION, "ExtensionArn"] } }
        }
    })
    .to_string()
}

/// The output every taggable resource of that template publishes its ARN under.
const TAGGED_ARNS: &[&str] = &[
    "AppArn",
    "EnvArn",
    "ProfileArn",
    "StrategyArn",
    "ExtArn",
    "AssocArn",
];

#[tokio::test]
async fn a_stack_update_reconciles_every_appconfig_resources_tag_set() {
    for row in TAGGINGS {
        let case = row.case;
        let router = router();

        let created = tagged_template(row.stack, row.declared_before);
        let (status, body) =
            create_stack(&router, row.stack, &created, &tag_members(row.stack_before)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateStack must be accepted, got {status} {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: the stack must deploy, got {described}"
        );
        let outputs = outputs_of(case, &described);

        // What the CREATE left on each resource, which is the set the update has to move.
        let expected = expected_tags(row.declared_before, row.stack_before, &[]);
        for key in TAGGED_ARNS {
            let arn = output(&outputs, key, case);
            let held = held_tags(&router, case, &arn).await;
            assert_eq!(
                held, expected,
                "case {case:?}: the created {key:?} ({arn:?}) must carry {expected:?}, got \
                 {held:?}"
            );
            // ...and the keys something OTHER than the template puts on them.
            tag_out_of_band(&router, case, &arn, row.out_of_band).await;
        }

        let revised = tagged_template(row.stack, row.declared_after);
        let mut members = vec![
            member("StackName", row.stack),
            member("TemplateBody", &revised),
        ];
        members.extend(tag_members(row.stack_after));
        let (status, body) = call(&router, "UpdateStack", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateStack must be accepted, got {status} {body}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: the update must complete, got {described}"
        );

        // The update was IN PLACE: every identity the stack publishes is the one it published
        // before, so the tags below were reconciled onto the resources the create made.
        let updated = outputs_of(case, &described);
        for key in TAGGED_ARNS {
            assert_eq!(
                output(&updated, key, case),
                output(&outputs, key, case),
                "case {case:?}: an in-place update keeps the output {key:?}, got {updated:?}"
            );
        }

        // THE RULE: the tag set each live resource carries is the one the updated template and
        // the update's own stack tags state, plus the keys CloudFormation never applied.
        let expected = expected_tags(row.declared_after, row.stack_after, row.out_of_band);
        for key in TAGGED_ARNS {
            let arn = output(&updated, key, case);
            let held = held_tags(&router, case, &arn).await;
            assert_eq!(
                held, expected,
                "case {case:?}: after the update {key:?} ({arn:?}) must carry {expected:?}, got \
                 {held:?}"
            );
        }
    }
}

/// RULE 2: every ARN the stack publishes for one of these resources is one AppConfig itself
/// resolves — its own tag read answers for each — and the ARN the association reports for the
/// resource it binds is the very ARN that resource publishes.
#[tokio::test]
async fn every_published_appconfig_arn_is_one_that_service_resolves() {
    let case = "the estate's published ARNs";
    let stack = "appconfig-published-arns";
    let router = router();
    let template = tagged_template(stack, &[("sim2real-stage", "beta")]);
    let (status, body) = create_stack(&router, stack, &template, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack must be accepted, got {status} {body}"
    );
    let described = settled_stack(case, &router, REGION, stack).await;
    assert_eq!(
        xml_text(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: the stack must deploy, got {described}"
    );
    let outputs = outputs_of(case, &described);

    // Every published value is there and carries a value: an output row with a key and no value
    // is one a client cannot use at all.
    for key in TAGGED_ARNS
        .iter()
        .chain(&["AppId", "AssocResourceArn", "AssocExtensionArn"])
    {
        let value = output(&outputs, key, case);
        assert!(
            !value.is_empty(),
            "case {case:?}: expected the output {key:?} to carry a value, got {value:?}"
        );
    }

    // ...and every ARN among them addresses a resource AppConfig HOLDS, which its own tagging
    // read is what says: an ARN built from the name CloudFormation decided resolves to nothing.
    for key in TAGGED_ARNS.iter().chain(&["AssocExtensionArn"]) {
        let arn = output(&outputs, key, case);
        let (status, _) = read_tags(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected AppConfig to resolve the published {key:?} {arn:?}, got \
             {status}"
        );
    }

    // The association reports the resource it binds by the ARN that resource itself publishes,
    // and that ARN names the application the stack created.
    let application_arn = output(&outputs, "AppArn", case);
    assert_eq!(
        output(&outputs, "AssocResourceArn", case),
        application_arn,
        "case {case:?}: the ARN the association reports for the resource it binds and the one \
         the application publishes are one ARN, got {outputs:?}"
    );
    let application_id = output(&outputs, "AppId", case);
    assert!(
        application_arn.ends_with(&format!("application/{application_id}")),
        "case {case:?}: expected the application's ARN to name the id AppConfig minted \
         ({application_id:?}), got {application_arn:?}"
    );
}
