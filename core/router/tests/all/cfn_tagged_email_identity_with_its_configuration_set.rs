// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::SES::EmailIdentity` carrying TAGS creates the
//! identity with those tags, rather than failing the resource and rolling the stack back.
//!
//! The rule under test: **a property a declaration states that the owning service's create
//! takes is SENT on that create, so the stack reports the resource created and the owning
//! service holds it configured as declared** — and for a tag set that means the resource
//! carries the tags its declaration asks for beside the ones CloudFormation propagates to
//! every resource it creates (the stack's own tags and the three `aws:cloudformation:*`
//! records), which that service's own `ListTagsForResource` then reports. A declared property
//! the arm can send is never a reason to fail a resource.
//!
//! Two crates have to agree for that to hold — CloudFormation makes the call, the SES v2 API
//! stores the tags and reports them back — so the suite lives here: a crate-local test can only
//! ever see one side of it.
//! `core/router/tests/all/cloudformation_provisions_ses_email_identities.rs` drives the
//! identity's other properties; what only this suite reaches is the tag set.
//!
//! The rows differ along what the rule generalises over: how the declaration spells its tags
//! (the `[{Key, Value}]` list the type publishes and the tag MAP CloudFormation also reads), how
//! many it states, whether a declared key COLLIDES with one the stack propagates, a declaration
//! stating no tags at all, and whether the identity is a domain or an address. Every expected
//! value is computed from what the row declares, never read back out of the answer being
//! checked.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::cloudformation_lambda_function_log_destination::{
    cloudformation, dispatch, emulator, trust_policy, wait_until_active, Answered,
    CREATE_COMPLETE, FUNCTION_TIMEOUT, REGION,
};
use crate::query_wire::{form_encode, outputs_of};

/// The logical ids the templates here declare.
const CONFIGURATION_SET_ID: &str = "ConfigSet";
const IDENTITY_ID: &str = "Identity";
const ROLE_ID: &str = "ExecRole";
const FUNCTION_ID: &str = "SenderFn";

/// The stack-level tag every stack here is created with, which CloudFormation propagates to
/// each resource it creates.
const STACK_TAG: (&str, &str) = ("sim-suite", "ses-identity-tags");

/// The three tags CloudFormation records itself on every resource it provisions, which no
/// declaration displaces.
const PROVENANCE_KEYS: [&str; 3] = [
    "aws:cloudformation:stack-name",
    "aws:cloudformation:stack-id",
    "aws:cloudformation:logical-id",
];

/// How a row spells the tags its declaration asks for. CloudFormation reads a type's `Tags`
/// property as the `[{Key, Value}]` list most types publish or as a MAP of key to value, so
/// both spellings are rows of the same rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// No `Tags` property at all.
    None,
    /// The `[{Key, Value}]` list.
    List,
    /// The tag map.
    Map,
}

/// One row: the identity a stack declares, how it spells its tags, and which tags it asks for.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The identity's own text, which is this resource's physical id ("Ref returns the email
    /// identity").
    identity: &'static str,
    /// The `IdentityType` the owning service must report for it, which its text decides.
    identity_type: &'static str,
    /// Whether the declaration associates the configuration set the same stack declares,
    /// resolved through `Ref`.
    associates_configuration_set: bool,
    spelling: Spelling,
    /// The tags the declaration asks for, in declaration order.
    declared: &'static [(&'static str, &'static str)],
}

const ROWS: &[Row] = &[
    Row {
        case: "a domain identity tagged through the published list, with a configuration set",
        stack: "ses-identity-tags-domain",
        identity: "notices.example.com",
        identity_type: "DOMAIN",
        associates_configuration_set: true,
        spelling: Spelling::List,
        declared: &[("owner", "platform"), ("tier", "transactional")],
    },
    Row {
        case: "an address identity tagged through the map spelling",
        stack: "ses-identity-tags-address",
        identity: "sender@mail.example.net",
        identity_type: "EMAIL_ADDRESS",
        associates_configuration_set: false,
        spelling: Spelling::Map,
        declared: &[("owner", "billing")],
    },
    Row {
        // A declared key the stack also propagates: the declaration is the more specific
        // statement about this one resource, so its value is the one the resource carries.
        case: "a declared key that collides with the stack's own tag",
        stack: "ses-identity-tags-collision",
        identity: "alerts.example.org",
        identity_type: "DOMAIN",
        associates_configuration_set: true,
        spelling: Spelling::List,
        declared: &[(STACK_TAG.0, "declared-wins"), ("owner", "ops")],
    },
    Row {
        // Nothing declared: the resource still carries what CloudFormation propagates to it.
        case: "a declaration stating no tags at all",
        stack: "ses-identity-tags-none",
        identity: "plain.example.com",
        identity_type: "DOMAIN",
        associates_configuration_set: false,
        spelling: Spelling::None,
        declared: &[],
    },
];

/// The configuration set each template declares beside the identity.
const CONFIGURATION_SET: &str = "ses-identity-tags-set";

/// The tags the identity a row declares must end up carrying: the declared ones in declaration
/// order, then the stack's own under every key the declaration does not state.
fn expected_tags(row: &Row) -> BTreeMap<String, String> {
    let mut wanted: BTreeMap<String, String> = row
        .declared
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    wanted
        .entry(STACK_TAG.0.to_string())
        .or_insert_with(|| STACK_TAG.1.to_string());
    wanted
}

/// The `Tags` property a row declares, or `None` for the row that declares none.
fn declared_tags(row: &Row) -> Option<Value> {
    match row.spelling {
        Spelling::None => None,
        Spelling::List => Some(Value::Array(
            row.declared
                .iter()
                .map(|(key, value)| json!({ "Key": key, "Value": value }))
                .collect(),
        )),
        Spelling::Map => {
            let mut map = serde_json::Map::new();
            for (key, value) in row.declared {
                map.insert((*key).to_string(), json!(value));
            }
            Some(Value::Object(map))
        }
    }
}

/// The identity's declared properties for a row: its own text, the tags it asks for, and the
/// configuration set the same stack declares where the row associates one.
fn identity_properties(row: &Row) -> Value {
    let mut properties = json!({ "EmailIdentity": row.identity });
    if row.associates_configuration_set {
        properties["ConfigurationSetAttributes"] =
            json!({ "ConfigurationSetName": { "Ref": CONFIGURATION_SET_ID } });
    }
    if let Some(tags) = declared_tags(row) {
        properties["Tags"] = tags;
    }
    properties
}

/// The template a row deploys: the configuration set and the tagged email identity.
fn template(row: &Row) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            CONFIGURATION_SET_ID: {
                "Type": "AWS::SES::ConfigurationSet",
                "Properties": { "Name": CONFIGURATION_SET }
            },
            IDENTITY_ID: {
                "Type": "AWS::SES::EmailIdentity",
                "Properties": identity_properties(row)
            }
        },
        "Outputs": { "IdentityName": { "Value": { "Ref": IDENTITY_ID } } }
    })
    .to_string()
}

/// One SES v2 call over its `restJson1` wire, made by the account's own credential.
async fn sesv2(router: &MultiServiceRouter, method: &str, path: &str) -> Answered {
    dispatch(
        router,
        "ses",
        method,
        path,
        &[("content-type", "application/json")],
        bytes::Bytes::new(),
    )
    .await
}

/// `GetEmailIdentity` on `identity`. The texts here are domain names and addresses, whose
/// characters a URI path segment carries as they are.
async fn get_identity(router: &MultiServiceRouter, identity: &str) -> Answered {
    sesv2(router, "GET", &format!("/v2/email/identities/{identity}")).await
}

/// The tags the owning service reports for the identity `identity`, keyed by tag key.
async fn reported_tags(
    router: &MultiServiceRouter,
    case: &str,
    identity: &str,
) -> BTreeMap<String, String> {
    reported_tags_of(router, case, &format!("identity/{identity}")).await
}

/// The tags the owning service reports for the SES resource `resource` addresses within the
/// account (`identity/<identity>`, `configuration-set/<name>`), keyed by tag key.
async fn reported_tags_of(
    router: &MultiServiceRouter,
    case: &str,
    resource: &str,
) -> BTreeMap<String, String> {
    let arn = format!("arn:aws:ses:{REGION}:000000000000:{resource}");
    let answered = sesv2(
        router,
        "GET",
        &format!("/v2/email/tags?ResourceArn={}", form_encode(&arn)),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected the owning service to report {resource}'s tags, got {} with \
         {:?}",
        answered.status,
        answered.text()
    );
    answered
        .json()
        .get("Tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|tag| {
                    Some((
                        tag.get("Key").and_then(Value::as_str)?.to_string(),
                        tag.get("Value")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What the stack reported about each resource whose provisioning FAILED, for a failure message
/// that names the resource and the reason its provider gave rather than the whole event log.
async fn failed_events(router: &MultiServiceRouter, stack: &str) -> String {
    let reported = cloudformation(router, "DescribeStackEvents", &[("StackName", stack)])
        .await
        .text();
    reported
        .split("<member>")
        .filter(|event| event.contains("FAILED"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Create the row's stack with the suite's own stack tag and wait for it to settle, answering
/// the `DescribeStacks` body.
async fn deploy(router: &MultiServiceRouter, case: &str, stack: &str, body: &str) -> String {
    let members: Vec<(&str, &str)> = vec![
        ("StackName", stack),
        ("TemplateBody", body),
        ("Tags.member.1.Key", STACK_TAG.0),
        ("Tags.member.1.Value", STACK_TAG.1),
        ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
    ];
    let created = cloudformation(router, "CreateStack", &members).await;
    assert_eq!(
        created.status,
        200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {} with {:?}",
        created.status,
        created.text()
    );
    let (reached, described) = wait_for_stack_status(router, stack, CREATE_COMPLETE).await;
    assert_eq!(
        reached,
        CREATE_COMPLETE,
        "case {case:?}: expected the stack to reach {CREATE_COMPLETE}, got {reached} with \
         {described} and failed events {}",
        failed_events(router, stack).await
    );
    described
}

#[tokio::test]
async fn a_declared_tag_set_reaches_the_email_identity_the_stack_creates() {
    for row in ROWS {
        let case = row.case;
        let router = emulator();
        let body = template(row);
        let described = deploy(&router, case, row.stack, &body).await;

        // The handle the stack publishes for the identity is the identity's own text.
        let outputs = outputs_of(&described);
        let published = outputs.get("IdentityName").cloned().unwrap_or_else(|| {
            panic!("case {case:?}: the stack publishes IdentityName, got {outputs:?}")
        });
        assert_eq!(
            published, row.identity,
            "case {case:?}: expected the declared identity as the published handle, got \
             {published:?}"
        );

        // The service that OWNS the type holds it, under exactly that text, configured as the
        // declaration asked.
        let held = get_identity(&router, &published).await;
        assert_eq!(
            held.status,
            200,
            "case {case:?}: the email API must hold the identity the stack published, got {} \
             with {:?}",
            held.status,
            held.text()
        );
        let reported = held.json();
        assert_eq!(
            reported.get("IdentityType").and_then(Value::as_str),
            Some(row.identity_type),
            "case {case:?}: expected the identity kind its text makes it, got {reported}"
        );
        let expected_set = row.associates_configuration_set.then_some(CONFIGURATION_SET);
        assert_eq!(
            reported.get("ConfigurationSetName").and_then(Value::as_str),
            expected_set,
            "case {case:?}: expected the configuration set the template declared, got {reported}"
        );

        // And the tags the declaration asked for are on the identity the owning service holds,
        // beside the ones CloudFormation propagates to every resource it creates.
        let held_tags = reported_tags(&router, case, row.identity).await;
        for (key, value) in expected_tags(row) {
            assert_eq!(
                held_tags.get(&key),
                Some(&value),
                "case {case:?}: expected the tag {key:?}={value:?} on the created identity, got \
                 {held_tags:?}"
            );
        }
        for key in PROVENANCE_KEYS {
            assert!(
                held_tags.contains_key(key),
                "case {case:?}: expected CloudFormation's own {key:?} record on the created \
                 identity, got {held_tags:?}"
            );
        }
    }
}

/// The handler the four-resource stack deploys. It reports the identity its environment names,
/// so the deployment's own handle is what the function runs with.
const HANDLER_SOURCE: &str = r#"
import os


def handler(event, context):
    return {"identity": os.environ["IDENTITY_NAME"]}
"#;

/// The ordinary SES + Lambda deployment shape: a configuration set, a TAGGED email identity
/// associated with it through `Ref`, an execution role and a function whose environment
/// resolves the identity's handle. Every resource type the template declares is provisioned, so
/// the stack reaches `CREATE_COMPLETE`.
#[tokio::test]
async fn the_ordinary_ses_and_lambda_stack_shape_reaches_create_complete() {
    let case = "a tagged identity beside its tagged configuration set, a role and a function";
    let stack = "ses-identity-tags-full";
    let function = "ses-identity-tags-fn";
    let identity = "deploy.example.com";
    let set = "ses-identity-tags-full-set";
    let declared_tag = ("scenario", "ses-lambda");
    let router = emulator();
    let body = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            CONFIGURATION_SET_ID: {
                "Type": "AWS::SES::ConfigurationSet",
                "Properties": {
                    "Name": set,
                    "Tags": [{ "Key": declared_tag.0, "Value": declared_tag.1 }]
                }
            },
            IDENTITY_ID: {
                "Type": "AWS::SES::EmailIdentity",
                "Properties": {
                    "EmailIdentity": identity,
                    "ConfigurationSetAttributes": {
                        "ConfigurationSetName": { "Ref": CONFIGURATION_SET_ID }
                    },
                    "Tags": [{ "Key": declared_tag.0, "Value": declared_tag.1 }]
                }
            },
            ROLE_ID: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": format!("{function}-exec"),
                    "AssumeRolePolicyDocument": trust_policy()
                }
            },
            FUNCTION_ID: {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": function,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": { "Fn::GetAtt": [ROLE_ID, "Arn"] },
                    "Timeout": FUNCTION_TIMEOUT,
                    "Environment": { "Variables": { "IDENTITY_NAME": { "Ref": IDENTITY_ID } } },
                    "Code": { "ZipFile": HANDLER_SOURCE }
                }
            }
        },
        "Outputs": {
            "IdentityName": { "Value": { "Ref": IDENTITY_ID } },
            "FunctionName": { "Value": { "Ref": FUNCTION_ID } }
        }
    })
    .to_string();

    let described = deploy(&router, case, stack, &body).await;
    let outputs = outputs_of(&described);
    assert_eq!(
        outputs.get("IdentityName").map(String::as_str),
        Some(identity),
        "case {case:?}: expected the identity's own text as the published handle, got {outputs:?}"
    );

    // The identity the stack created is the one the owning service holds, associated with the
    // set the same stack declared.
    let held = get_identity(&router, identity).await.json();
    assert_eq!(
        held.get("ConfigurationSetName").and_then(Value::as_str),
        Some(set),
        "case {case:?}: expected the declared configuration set on the identity, got {held}"
    );

    // Each resource of the stack carries the tags its own declaration asked for, read back
    // through the owning service's tag surface: the identity's on the identity, and the
    // configuration set's on the set, which the classic create that made it takes no tag member
    // for at all.
    for (resource, what) in [
        (format!("identity/{identity}"), "the identity"),
        (format!("configuration-set/{set}"), "the configuration set"),
    ] {
        let held_tags = reported_tags_of(&router, case, &resource).await;
        assert_eq!(
            held_tags.get(declared_tag.0).map(String::as_str),
            Some(declared_tag.1),
            "case {case:?}: expected the declared tag on {what}, got {held_tags:?}"
        );
        assert_eq!(
            held_tags.get(STACK_TAG.0).map(String::as_str),
            Some(STACK_TAG.1),
            "case {case:?}: expected the stack's own tag on {what}, got {held_tags:?}"
        );
    }

    // And the function the stack deployed carries that same handle in its environment, which is
    // what a client's own deployment consumes it as.
    let configuration = wait_until_active(&router, case, function).await;
    let variables = configuration
        .get("Environment")
        .and_then(|environment| environment.get("Variables"))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(
        variables.get("IDENTITY_NAME").and_then(Value::as_str),
        Some(identity),
        "case {case:?}: expected the environment to resolve the declared identity, got {variables}"
    );
}
