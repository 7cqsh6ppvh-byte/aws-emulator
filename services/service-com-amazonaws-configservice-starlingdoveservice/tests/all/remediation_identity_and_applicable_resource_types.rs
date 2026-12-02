// SPDX-License-Identifier: CC0-1.0

//! The identity of a remediation configuration, and the resource types it applies to.
//!
//! The rules pinned here:
//!
//! 1. the id Config assigns a remediation configuration — the last segment of the ARN
//!    `DescribeRemediationConfigurations` reports — is a uuid in the canonical
//!    hyphenated form (8-4-4-4-12 lowercase hexadecimal groups), so a client that
//!    parses the ARN's resource id as a uuid can;
//! 2. `Parameters` is a member of every configuration a read reports: the parameters
//!    the write stored, and an EMPTY MAP for a configuration stored with none, rather
//!    than a member left out of the body;
//! 3. `StartRemediationExecution` runs a configuration only against the resource types
//!    that configuration applies to — the one type it names, or the types the
//!    remediated rule's scope admits when it names none — and refuses the WHOLE request
//!    with `NoSuchRemediationConfigurationException` when it names any other type,
//!    listing the resource types the request asked about.
//!
//! Every case drives the emulator the way a client does, through the same
//! `MultiServiceRouter` the production router builds, over a TABLE of inputs: the rows
//! differ along the member set a configuration carries, how many parameters it stores,
//! which type (if any) it names, whether the remediated rule narrows the types, and
//! which types — and how many of them — one request carries.

use serde_json::{json, Value};

use crate::config_setup_and_rule_loop::{
    managed_rule, with_recorder_and_channel, with_verdicts, Emulator,
};

/// The only published `RemediationTargetType` value, from
/// `smithy_query(query="shape", shape="RemediationTargetType")`: `SSM_DOCUMENT`.
const SSM_DOCUMENT: &str = "SSM_DOCUMENT";

/// An SSM automation document a remediation configuration targets; its name is only
/// ever read back.
const TARGET_ID: &str = "AWS-PublishSNSNotification";

/// The `Parameters` key carrying the role a remediation runs as
/// (`PutRemediationConfigurations`: "you need to provide a value for
/// automationAssumeRole or use a value in the assumeRole field").
const AUTOMATION_ASSUME_ROLE: &str = "AutomationAssumeRole";

/// A role ARN a remediation hands to SSM; its value is only ever read back.
const AUTOMATION_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/config-remediation";

/// Resource types a key names, from `smithy_query(query="shape", shape="ResourceType")`;
/// `AWS::::Account` is the account-level type Config uses for the account itself
/// (`ExternalEvaluation$ComplianceResourceType`), which that value set does not list.
const S3_BUCKET: &str = "AWS::S3::Bucket";
/// See [`S3_BUCKET`].
const SQS_QUEUE: &str = "AWS::SQS::Queue";
/// See [`S3_BUCKET`].
const EC2_VOLUME: &str = "AWS::EC2::Volume";
/// See [`S3_BUCKET`].
const DYNAMODB_TABLE: &str = "AWS::DynamoDB::Table";
/// See [`S3_BUCKET`].
const ACCOUNT: &str = "AWS::::Account";

/// The verdict a rule has to hold about a resource before there is anything to
/// remediate, from `smithy_query(query="shape", shape="ComplianceType")`.
const NON_COMPLIANT: &str = "NON_COMPLIANT";

/// The widths of the five hyphen-separated groups a uuid's canonical form is written
/// in: `8-4-4-4-12` lowercase hexadecimal digits, 36 characters in all.
const UUID_GROUPS: [usize; 5] = [8, 4, 4, 4, 12];

/// A static remediation parameter carrying `values`.
fn static_parameter(values: &[&str]) -> Value {
    json!({ "StaticValue": { "Values": values } })
}

/// The `PutRemediationConfigurations` body for `configuration`.
fn put_body(configuration: Value) -> Value {
    json!({ "RemediationConfigurations": [configuration] })
}

/// A remediation configuration for `rule` carrying `parameters` and, when `resource_type`
/// names one, the type it remediates.
fn configuration(rule: &str, parameters: Value, resource_type: Option<&str>) -> Value {
    let mut configuration = json!({
        "ConfigRuleName": rule,
        "TargetType": SSM_DOCUMENT,
        "TargetId": TARGET_ID,
        "Parameters": parameters,
    });
    if parameters_count(&configuration) == 0 {
        configuration
            .as_object_mut()
            .expect("a configuration is an object")
            .remove("Parameters");
    }
    if let Some(resource_type) = resource_type {
        configuration["ResourceType"] = json!(resource_type);
    }
    configuration
}

/// How many parameters `configuration` carries, so a row asking for none sends no
/// `Parameters` member at all.
fn parameters_count(configuration: &Value) -> usize {
    configuration["Parameters"]
        .as_object()
        .map(serde_json::Map::len)
        .unwrap_or_default()
}

/// An emulator holding a recorder, a delivery channel and the rule `rule`, scoped to
/// `scoped_types` when the row narrows the rule's scope.
async fn emulator_with_rule(rule: &str, scoped_types: Option<&[&str]>) -> Emulator {
    let emulator = Emulator::in_region("eu-west-1");
    with_recorder_and_channel(&emulator).await;
    let mut body = managed_rule(rule);
    if let Some(scoped_types) = scoped_types {
        body["ConfigRule"]["Scope"] = json!({ "ComplianceResourceTypes": scoped_types });
    }
    emulator.ok("PutConfigRule", &body).await;
    emulator
}

/// The one remediation configuration `rule` holds, read back through
/// `DescribeRemediationConfigurations`.
async fn described(case: &str, emulator: &Emulator, rule: &str) -> Value {
    let response = emulator
        .ok(
            "DescribeRemediationConfigurations",
            &json!({ "ConfigRuleNames": [rule] }),
        )
        .await;
    let reported = response["RemediationConfigurations"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list, got {response}"));
    assert_eq!(
        reported.len(),
        1,
        "case {case:?}: a rule holds exactly one remediation configuration, got {response}"
    );
    reported[0].clone()
}

/// The last segment of `reported`'s ARN, checked against the form Config mints —
/// `arn:aws:config:<region>:<account>:remediation-configuration/<rule>/<id>` — and
/// returned so the id itself can be judged.
fn arn_resource_id(case: &str, region: &str, rule: &str, reported: &Value) -> String {
    let arn = reported["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an Arn, got {reported}"))
        .to_string();
    let prefix = emulator_server::emulator_arn(
        "config",
        region,
        &format!("remediation-configuration/{rule}/"),
    );
    let Some(id) = arn.strip_prefix(&prefix) else {
        panic!("case {case:?}: expected the ARN to start {prefix:?}, got {arn:?}");
    };
    id.to_string()
}

/// Assert `id` is a uuid written the one way AWS publishes one: five hyphen-separated
/// groups of lowercase hexadecimal digits, of the widths [`UUID_GROUPS`].
fn assert_uuid(case: &str, id: &str) {
    let widths: Vec<usize> = id.split('-').map(|group| group.chars().count()).collect();
    assert_eq!(
        widths.as_slice(),
        UUID_GROUPS.as_slice(),
        "case {case:?}: expected a uuid in the groups {UUID_GROUPS:?}, got {id:?}"
    );
    assert!(
        id.chars()
            .all(|digit| digit == '-' || (digit.is_ascii_hexdigit() && !digit.is_ascii_uppercase())),
        "case {case:?}: expected lowercase hex and hyphens, got {id:?}"
    );
}

/// One row of the identity table: the configuration written, and the parameter names a
/// read of it must report.
struct IdentityCase {
    case: &'static str,
    rule: &'static str,
    parameters: Value,
    resource_type: Option<&'static str>,
    reported_parameters: &'static [&'static str],
}

#[tokio::test]
async fn a_configuration_arn_carries_a_uuid_and_a_read_always_reports_parameters() {
    // Rows differ along how many parameters the configuration stores (none at all, one,
    // several), and along whether it names the type it remediates: the id's form and
    // the presence of `Parameters` hold for every one of them.
    let cases: [IdentityCase; 4] = [
        IdentityCase {
            case: "no parameters at all",
            rule: "remediation-no-parameters",
            parameters: json!({}),
            resource_type: None,
            reported_parameters: &[],
        },
        IdentityCase {
            case: "no parameters, and the type it remediates",
            rule: "remediation-no-parameters-typed",
            parameters: json!({}),
            resource_type: Some(S3_BUCKET),
            reported_parameters: &[],
        },
        IdentityCase {
            case: "one parameter",
            rule: "remediation-one-parameter",
            parameters: json!({ AUTOMATION_ASSUME_ROLE: static_parameter(&[AUTOMATION_ROLE_ARN]) }),
            resource_type: None,
            reported_parameters: &[AUTOMATION_ASSUME_ROLE],
        },
        IdentityCase {
            case: "several parameters, one of them dynamic",
            rule: "remediation-several-parameters",
            parameters: json!({
                AUTOMATION_ASSUME_ROLE: static_parameter(&[AUTOMATION_ROLE_ARN]),
                // `ResourceValue$Value` is the published `ResourceValueType` enum,
                // whose single value is RESOURCE_ID.
                "BucketName": { "ResourceValue": { "Value": "RESOURCE_ID" } },
                "TargetPrefix": static_parameter(&["logs/"]),
            }),
            resource_type: Some(DYNAMODB_TABLE),
            reported_parameters: &[AUTOMATION_ASSUME_ROLE, "BucketName", "TargetPrefix"],
        },
    ];

    let mut ids: Vec<String> = Vec::new();
    for IdentityCase {
        case,
        rule,
        parameters,
        resource_type,
        reported_parameters,
    } in cases
    {
        let emulator = emulator_with_rule(rule, None).await;
        emulator
            .ok(
                "PutRemediationConfigurations",
                &put_body(configuration(rule, parameters, resource_type)),
            )
            .await;

        let reported = described(case, &emulator, rule).await;
        let id = arn_resource_id(case, &emulator.region, rule, &reported);
        assert_uuid(case, &id);
        ids.push(id.clone());

        // `Parameters` is reported whatever the write stored: the names it stored, and
        // an empty map where it stored none.
        let held = reported["Parameters"].as_object().unwrap_or_else(|| {
            panic!("case {case:?}: expected Parameters to be reported as a map, got {reported}")
        });
        let mut names: Vec<&str> = held.keys().map(String::as_str).collect();
        names.sort_unstable();
        let mut expected: Vec<&str> = reported_parameters.to_vec();
        expected.sort_unstable();
        assert_eq!(
            names, expected,
            "case {case:?}: expected the parameters {expected:?}, got {reported}"
        );

        // The id a later update reports is the one minted at creation, and it is still
        // a uuid: the configuration is revised, not re-identified.
        emulator
            .ok(
                "PutRemediationConfigurations",
                &put_body(configuration(rule, json!({}), None)),
            )
            .await;
        let revised = described(case, &emulator, rule).await;
        let revised_id = arn_resource_id(case, &emulator.region, rule, &revised);
        assert_eq!(
            revised_id, id,
            "case {case:?}: an update keeps the id minted at creation, got {revised_id:?}"
        );
        // The update stored no parameters, so the read reports the empty map.
        assert_eq!(
            revised["Parameters"],
            json!({}),
            "case {case:?}: a configuration stored with no parameters reports an empty map, \
             got {revised}"
        );
    }

    let distinct = {
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        sorted.len()
    };
    assert_eq!(
        distinct,
        ids.len(),
        "every remediation configuration gets its own id, got {ids:?}"
    );
}

/// One row of the applicability table: what narrows the configuration's reach, which
/// types the request names, and whether the request is refused for them.
struct ApplicabilityCase {
    case: &'static str,
    /// The type the configuration itself remediates (`RemediationConfiguration$ResourceType`).
    configured_type: Option<&'static str>,
    /// The types the remediated rule's own scope admits (`Scope$ComplianceResourceTypes`).
    scoped_types: Option<&'static [&'static str]>,
    /// The `(resourceType, resourceId)` pairs the request carries.
    keys: &'static [(&'static str, &'static str)],
    /// Whether the configuration fails to apply to one of those types, which refuses
    /// the whole request.
    refused: bool,
}

/// The resource types `keys` names, in the order they are named and each one once:
/// the list the refusal brackets.
fn requested_types<'a>(keys: &[(&'a str, &str)]) -> Vec<&'a str> {
    let mut types: Vec<&str> = Vec::new();
    for (resource_type, _) in keys {
        if !types.contains(resource_type) {
            types.push(resource_type);
        }
    }
    types
}

/// The `StartRemediationExecution` body for `rule` over `keys`.
fn start(rule: &str, keys: &[(&str, &str)]) -> Value {
    json!({
        "ConfigRuleName": rule,
        "ResourceKeys": keys
            .iter()
            .map(|(resource_type, resource_id)| json!({
                "resourceType": resource_type,
                "resourceId": resource_id,
            }))
            .collect::<Vec<Value>>(),
    })
}

#[tokio::test]
async fn an_execution_is_refused_for_a_resource_type_no_configuration_applies_to() {
    // Rows differ along what states the configuration's reach (its own type, the
    // remediated rule's scope, both, neither), along which types the request names
    // (one, several, a repeated one, a mix of applicable and not) and along how many of
    // them are refused.
    let cases: [ApplicabilityCase; 11] = [
        ApplicabilityCase {
            case: "the configuration remediates another type",
            configured_type: Some(S3_BUCKET),
            scoped_types: None,
            keys: &[(SQS_QUEUE, "probe-queue")],
            refused: true,
        },
        ApplicabilityCase {
            case: "the configuration remediates the type the request names",
            configured_type: Some(S3_BUCKET),
            scoped_types: None,
            keys: &[(S3_BUCKET, "probe-bucket")],
            refused: false,
        },
        ApplicabilityCase {
            case: "a type the issue did not cite, remediated by the configuration",
            configured_type: Some(EC2_VOLUME),
            scoped_types: None,
            keys: &[(EC2_VOLUME, "vol-0001")],
            refused: false,
        },
        ApplicabilityCase {
            case: "one applicable key beside one that is not refuses the whole request",
            configured_type: Some(S3_BUCKET),
            scoped_types: None,
            keys: &[(S3_BUCKET, "probe-bucket"), (SQS_QUEUE, "probe-queue")],
            refused: true,
        },
        ApplicabilityCase {
            case: "two inapplicable types, listed in the order the request named them",
            configured_type: Some(S3_BUCKET),
            scoped_types: None,
            keys: &[(SQS_QUEUE, "probe-queue"), (EC2_VOLUME, "vol-0001")],
            refused: true,
        },
        ApplicabilityCase {
            case: "one inapplicable type carried by several keys is listed once",
            configured_type: Some(S3_BUCKET),
            scoped_types: None,
            keys: &[(SQS_QUEUE, "probe-queue"), (SQS_QUEUE, "other-queue")],
            refused: true,
        },
        ApplicabilityCase {
            case: "the rule's scope is what narrows the types",
            configured_type: None,
            scoped_types: Some(&[S3_BUCKET]),
            keys: &[(SQS_QUEUE, "probe-queue")],
            refused: true,
        },
        ApplicabilityCase {
            case: "a type within the rule's scope",
            configured_type: None,
            scoped_types: Some(&[DYNAMODB_TABLE, S3_BUCKET]),
            keys: &[(S3_BUCKET, "probe-bucket")],
            refused: false,
        },
        ApplicabilityCase {
            case: "the configuration's own type decides, not the rule's scope",
            configured_type: Some(S3_BUCKET),
            scoped_types: Some(&[SQS_QUEUE]),
            keys: &[(S3_BUCKET, "probe-bucket")],
            refused: false,
        },
        ApplicabilityCase {
            case: "nothing narrows the reach, so every type is remediated",
            configured_type: None,
            scoped_types: None,
            keys: &[(SQS_QUEUE, "probe-queue")],
            refused: false,
        },
        ApplicabilityCase {
            case: "the account-level type, remediated by a configuration that names it",
            configured_type: Some(ACCOUNT),
            scoped_types: None,
            keys: &[(ACCOUNT, "000000000000")],
            refused: false,
        },
    ];

    for ApplicabilityCase {
        case,
        configured_type,
        scoped_types,
        keys,
        refused,
    } in cases
    {
        let rule = "remediated-rule";
        let emulator = emulator_with_rule(rule, scoped_types).await;
        emulator
            .ok(
                "PutRemediationConfigurations",
                &put_body(configuration(
                    rule,
                    json!({ AUTOMATION_ASSUME_ROLE: static_parameter(&[AUTOMATION_ROLE_ARN]) }),
                    configured_type,
                )),
            )
            .await;
        // A remediation acts on a FINDING, so every key the request names is one the
        // rule finds non-compliant: an execution a row expects to start then has
        // everything it needs, and a row that is refused is refused for the type alone.
        let found: Vec<(String, String)> = keys
            .iter()
            .map(|(resource_type, resource_id)| {
                ((*resource_type).to_string(), (*resource_id).to_string())
            })
            .collect();
        with_verdicts(&emulator, rule, NON_COMPLIANT, &found);

        let (status, parsed) = emulator
            .call("StartRemediationExecution", &start(rule, keys))
            .await;

        if !refused {
            assert_eq!(
                status, 200,
                "case {case:?}: the configuration applies to every type named, so the request \
                 is served, got {status} {parsed}"
            );
            assert_eq!(
                parsed["FailedItems"].as_array().map(Vec::len),
                Some(0),
                "case {case:?}: every key started, so FailedItems is empty, got {parsed}"
            );
            let statuses = emulator
                .ok(
                    "DescribeRemediationExecutionStatus",
                    &json!({ "ConfigRuleName": rule }),
                )
                .await;
            assert_eq!(
                statuses["RemediationExecutionStatuses"]
                    .as_array()
                    .map(Vec::len),
                Some(keys.len()),
                "case {case:?}: expected one execution per key, got {statuses}"
            );
            continue;
        }

        let code = parsed["__type"]
            .as_str()
            .map(|wire| wire.rsplit('#').next().unwrap_or(wire))
            .unwrap_or("<none>");
        // The refusal names the resource types the REQUEST asked about — every one of
        // them, in the order it named them — rather than only those nothing applies to.
        let expected_message = format!(
            "There is no applicable RemediationConfiguration for resource type(s) [{}]",
            requested_types(keys).join(", ")
        );
        assert_eq!(
            (status, code, parsed["message"].as_str()),
            (
                400,
                "NoSuchRemediationConfigurationException",
                Some(expected_message.as_str()),
            ),
            "case {case:?}: expected 400 NoSuchRemediationConfigurationException \
             {expected_message:?}, got {status} {parsed}"
        );

        // A refused request starts NOTHING: the read path reports no execution at all.
        let statuses = emulator
            .ok(
                "DescribeRemediationExecutionStatus",
                &json!({ "ConfigRuleName": rule }),
            )
            .await;
        assert_eq!(
            statuses["RemediationExecutionStatuses"]
                .as_array()
                .map(Vec::len),
            Some(0),
            "case {case:?}: a refused request leaves no execution behind, got {statuses}"
        );
    }
}
