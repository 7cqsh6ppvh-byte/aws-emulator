// SPDX-License-Identifier: CC0-1.0

//! The IoT SiteWise asset model a stack declares, end to end: the type is one a template may
//! DECLARE, the declaration is deployed by calling the service that owns it, the handles the
//! stack publishes resolve there, a changed declaration reaches the model in place, a definition
//! that service refuses rolls the stack back with its own words, and deleting the stack takes
//! the model away.
//!
//! RULE: a resource type AWS publishes is one a template may declare, and a declaration of it is
//! DEPLOYED by calling the service that owns the type — so `CreateStack` never answers
//! `Template format error: Unrecognized resource types`, the handle the stack publishes (`Ref`)
//! resolves in that service, every value the type publishes is the one that service reported,
//! and a value that service refuses fails the RESOURCE rather than the submission.
//!
//! The rows differ along what the rule generalises over: which KINDS of property the definition
//! states (measurement, metric, transform, attribute), how many of them, whether the model
//! carries hierarchies pointing at another model the same stack declares, which kind of model it
//! is, whether the declaration carries a description, an external id, units or the type's own
//! `Tags`, and the template spelling (JSON with long-form intrinsics, YAML with the short-form
//! tags).
//!
//! A second table covers the one translation CloudFormation owns rather than the owning model: a
//! formula variable names the property it stands for by a template-local `PropertyLogicalId`, by
//! an identifier outright or by an external id, and all three must reach the owning call as the
//! ONE member that shape carries — so the stored formula points at the property the declaration
//! named whichever spelling it used.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs` builds —
//! the CloudFormation calls over its awsQuery wire, the IoT SiteWise calls over that service's
//! own `restJson1` wire — so what is asserted is what a client that deploys the template and then
//! calls that service observes.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};
use service_com_amazonaws_cloudformation_cloudformation::state::template::{
    identity_is_service_assigned, published_attribute_names, IOTSITEWISE_ASSET_MODEL,
};

use crate::harness::{
    call, create_stack, failed_resource_reason, member, quoted_and_class, router,
    settled_stack_status, stack_event_reasons, REGION, SETTLE_DEADLINE, SETTLE_POLL_INTERVAL,
};
use crate::stack_lifecycle::{describe_stack, output_value};

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which no row of this suite may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The key a stack of this suite carries its own tag under, which CloudFormation propagates to
/// every resource it creates.
const STACK_TAG_KEY: &str = "sim2real";

/// The error code IoT SiteWise answers for an asset model it does not hold, and the status its
/// model binds to that shape (`ResourceNotFoundException`, `@httpError 404`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The `AssetModelState` a written model rests in, from that enum.
const ACTIVE: &str = "ACTIVE";

/// One IoT SiteWise call over the `restJson1` wire its model declares, on the method and URI that
/// operation's own `@http` binding names, signed for `iotsitewise` — that model's own `sigv4Name`
/// — in the Region the stack's resources live in.
async fn sitewise(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://api.iotsitewise.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("api.iotsitewise.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/iotsitewise/\
                 aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed AWS IoT SiteWise request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// That service's own read of ONE asset model, by the id it minted.
async fn describe_asset_model(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    sitewise(router, "GET", &format!("/asset-models/{id}"), None).await
}

/// The tags that service holds on one resource, by the ARN its tagging calls address it by.
async fn resource_tags(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let (status, answered) =
        sitewise(router, "GET", &format!("/tags?resourceArn={}", encoded(arn)), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the tags of {arn:?}, got {status} with {answered}"
    );
    answered.get("tags").cloned().unwrap_or(Value::Null)
}

/// Every asset model id that service lists for the account.
async fn listed_asset_model_ids(router: &MultiServiceRouter) -> Vec<String> {
    let (_, page) = sitewise(router, "GET", "/asset-models", None).await;
    page.get("assetModelSummaries")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// A value as ONE query-parameter value, so its own `:` and `/` are data rather than URI
/// structure: everything outside RFC 3986's unreserved set (`A-Z a-z 0-9 - _ . ~`) escaped, by
/// the same maintained encoder the emulator's own in-process calls use
/// (`state::provisioning::percent_encoded`) rather than a copy written here.
fn encoded(value: &str) -> String {
    const UNRESERVED: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(value, UNRESERVED).to_string()
}

/// The property IoT SiteWise reports under `name`, out of a described model's property list.
fn reported_property(described: &Value, name: &str) -> Option<Value> {
    described
        .get("assetModelProperties")
        .and_then(Value::as_array)?
        .iter()
        .find(|property| property.get("name").and_then(Value::as_str) == Some(name))
        .cloned()
}

/// The id that service minted for the property reported under `name`.
fn reported_property_id(described: &Value, name: &str) -> Option<String> {
    reported_property(described, name)?
        .get("id")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// One property a row expects the owning service to report: its name, the member of
/// `PropertyType` its declared `TypeName` selects, and its unit where the declaration states one.
struct ExpectedProperty {
    name: &'static str,
    kind: &'static str,
    unit: Option<&'static str>,
}

/// One declared asset model a row expects.
struct DeclaredModel {
    /// The output key whose value is the model's `Ref` — the id that service minted.
    ref_output: &'static str,
    /// The output keys carrying its `AssetModelArn` and `AssetModelId`, where the row reads
    /// them back.
    arn_output: Option<&'static str>,
    id_output: Option<&'static str>,
    name: &'static str,
    description: Option<&'static str>,
    external_id: Option<&'static str>,
    model_type: &'static str,
    properties: &'static [ExpectedProperty],
    /// How many hierarchies the declaration states, and the name of the first of them.
    hierarchies: &'static [&'static str],
    /// The tags its own declaration asks for, beside the stack's.
    declared_tags: &'static [(&'static str, &'static str)],
}

/// One row: a template body, and the models it declares.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    models: Vec<DeclaredModel>,
}

fn rows() -> Vec<Row> {
    vec![
        // The smallest definition the type admits: one measurement, with every published
        // return value read back through `Outputs`.
        Row {
            case: "one measurement, every return value read back",
            stack_name: "sitewise-round-trip",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "TurbineModel": {
                        "Type": IOTSITEWISE_ASSET_MODEL,
                        "Properties": {
                            "AssetModelName": "Turbine Round Trip",
                            "AssetModelProperties": [{
                                "LogicalId": "ActivePower",
                                "Name": "ActivePower",
                                "DataType": "DOUBLE",
                                "Type": {"TypeName": "Measurement"}
                            }]
                        }
                    }
                },
                "Outputs": {
                    "ModelRef": {"Value": {"Ref": "TurbineModel"}},
                    "ModelId": {"Value": {"Fn::GetAtt": ["TurbineModel", "AssetModelId"]}},
                    "ModelArn": {"Value": {"Fn::GetAtt": ["TurbineModel", "AssetModelArn"]}}
                }
            })
            .to_string(),
            models: vec![DeclaredModel {
                ref_output: "ModelRef",
                arn_output: Some("ModelArn"),
                id_output: Some("ModelId"),
                name: "Turbine Round Trip",
                description: None,
                external_id: None,
                model_type: "ASSET_MODEL",
                properties: &[ExpectedProperty {
                    name: "ActivePower",
                    kind: "measurement",
                    unit: None,
                }],
                hierarchies: &[],
                declared_tags: &[],
            }],
        },
        // A measurement with a METRIC rolled up over it — the metric naming the measurement by
        // the template-local handle the type publishes — beside a description and the type's own
        // `Tags`.
        Row {
            case: "a measurement and a metric over it, with a description and Tags",
            stack_name: "sitewise-rollup",
            template: json!({
                "Resources": {
                    "TurbineModel": {
                        "Type": IOTSITEWISE_ASSET_MODEL,
                        "Properties": {
                            "AssetModelName": "Turbine Rollup",
                            "AssetModelDescription": "A wind turbine with a power rollup",
                            "AssetModelProperties": [
                                {
                                    "LogicalId": "ActivePower",
                                    "Name": "ActivePower",
                                    "DataType": "DOUBLE",
                                    "Unit": "W",
                                    "Type": {"TypeName": "Measurement"}
                                },
                                {
                                    "LogicalId": "ActivePowerAvg",
                                    "Name": "ActivePowerAvg",
                                    "DataType": "DOUBLE",
                                    "Type": {
                                        "TypeName": "Metric",
                                        "Metric": {
                                            "Expression": "avg(ap)",
                                            "Variables": [{
                                                "Name": "ap",
                                                "Value": {"PropertyLogicalId": "ActivePower"}
                                            }],
                                            "Window": {"Tumbling": {"Interval": "5m"}}
                                        }
                                    }
                                }
                            ],
                            "Tags": [{"Key": "team", "Value": "wind"}]
                        }
                    }
                },
                "Outputs": {
                    "ModelRef": {"Value": {"Ref": "TurbineModel"}},
                    "ModelName": {"Value": "Turbine Rollup"}
                }
            })
            .to_string(),
            models: vec![DeclaredModel {
                ref_output: "ModelRef",
                arn_output: None,
                id_output: None,
                name: "Turbine Rollup",
                description: Some("A wind turbine with a power rollup"),
                external_id: None,
                model_type: "ASSET_MODEL",
                properties: &[
                    ExpectedProperty {
                        name: "ActivePower",
                        kind: "measurement",
                        unit: Some("W"),
                    },
                    ExpectedProperty {
                        name: "ActivePowerAvg",
                        kind: "metric",
                        unit: None,
                    },
                ],
                hierarchies: &[],
                declared_tags: &[("team", "wind")],
            }],
        },
        // The other two property kinds — a TRANSFORM over a measurement and an ATTRIBUTE with a
        // default value — beside the model's own external id.
        Row {
            case: "a transform and an attribute, with units and an external id",
            stack_name: "sitewise-transform",
            template: json!({
                "Resources": {
                    "BoilerModel": {
                        "Type": IOTSITEWISE_ASSET_MODEL,
                        "Properties": {
                            "AssetModelName": "Boiler",
                            "AssetModelExternalId": "boiler_model",
                            "AssetModelProperties": [
                                {
                                    "LogicalId": "Celsius",
                                    "Name": "Celsius",
                                    "DataType": "DOUBLE",
                                    "Unit": "Celsius",
                                    "Type": {"TypeName": "Measurement"}
                                },
                                {
                                    "LogicalId": "Fahrenheit",
                                    "Name": "Fahrenheit",
                                    "DataType": "DOUBLE",
                                    "Unit": "Fahrenheit",
                                    "Type": {
                                        "TypeName": "Transform",
                                        "Transform": {
                                            "Expression": "celsius * 9 / 5 + 32",
                                            "Variables": [{
                                                "Name": "celsius",
                                                "Value": {"PropertyLogicalId": "Celsius"}
                                            }]
                                        }
                                    }
                                },
                                {
                                    "LogicalId": "SerialNumber",
                                    "Name": "SerialNumber",
                                    "DataType": "STRING",
                                    "Type": {
                                        "TypeName": "Attribute",
                                        "Attribute": {"DefaultValue": "unknown"}
                                    }
                                }
                            ]
                        }
                    }
                },
                "Outputs": {
                    "ModelRef": {"Value": {"Ref": "BoilerModel"}}
                }
            })
            .to_string(),
            models: vec![DeclaredModel {
                ref_output: "ModelRef",
                arn_output: None,
                id_output: None,
                name: "Boiler",
                description: None,
                external_id: Some("boiler_model"),
                model_type: "ASSET_MODEL",
                properties: &[
                    ExpectedProperty {
                        name: "Celsius",
                        kind: "measurement",
                        unit: Some("Celsius"),
                    },
                    ExpectedProperty {
                        name: "Fahrenheit",
                        kind: "transform",
                        unit: Some("Fahrenheit"),
                    },
                    ExpectedProperty {
                        name: "SerialNumber",
                        kind: "attribute",
                        unit: None,
                    },
                ],
                hierarchies: &[],
                declared_tags: &[],
            }],
        },
        // Two models in one stack, the second a HIERARCHY over the first — the child named by
        // the `Ref` of the resource that declares it, which is the id that service minted.
        Row {
            case: "a farm model with a hierarchy over a turbine model in the same stack",
            stack_name: "sitewise-hierarchy",
            template: json!({
                "Resources": {
                    "TurbineModel": {
                        "Type": IOTSITEWISE_ASSET_MODEL,
                        "Properties": {
                            "AssetModelName": "Hierarchy Turbine",
                            "AssetModelProperties": [{
                                "LogicalId": "ActivePower",
                                "Name": "ActivePower",
                                "DataType": "DOUBLE",
                                "Type": {"TypeName": "Measurement"}
                            }]
                        }
                    },
                    "FarmModel": {
                        "Type": IOTSITEWISE_ASSET_MODEL,
                        "Properties": {
                            "AssetModelName": "Hierarchy Farm",
                            "AssetModelHierarchies": [{
                                "LogicalId": "Turbines",
                                "Name": "Turbines",
                                "ChildAssetModelId": {"Ref": "TurbineModel"}
                            }]
                        }
                    }
                },
                "Outputs": {
                    "TurbineRef": {"Value": {"Ref": "TurbineModel"}},
                    "FarmRef": {"Value": {"Ref": "FarmModel"}}
                }
            })
            .to_string(),
            models: vec![
                DeclaredModel {
                    ref_output: "TurbineRef",
                    arn_output: None,
                    id_output: None,
                    name: "Hierarchy Turbine",
                    description: None,
                    external_id: None,
                    model_type: "ASSET_MODEL",
                    properties: &[ExpectedProperty {
                        name: "ActivePower",
                        kind: "measurement",
                        unit: None,
                    }],
                    hierarchies: &[],
                    declared_tags: &[],
                },
                DeclaredModel {
                    ref_output: "FarmRef",
                    arn_output: None,
                    id_output: None,
                    name: "Hierarchy Farm",
                    description: None,
                    external_id: None,
                    model_type: "ASSET_MODEL",
                    properties: &[],
                    hierarchies: &["Turbines"],
                    declared_tags: &[],
                },
            ],
        },
        // The YAML spelling with the short-form intrinsics, and the other KIND of model a
        // declaration may ask for (`COMPONENT_MODEL`).
        Row {
            case: "the YAML spelling of a component model",
            stack_name: "sitewise-yaml",
            template: format!(
                "\
Resources:
  ComponentModel:
    Type: {IOTSITEWISE_ASSET_MODEL}
    Properties:
      AssetModelName: Yaml Component
      AssetModelType: COMPONENT_MODEL
      AssetModelDescription: A reusable component
      AssetModelProperties:
        - LogicalId: Setpoint
          Name: Setpoint
          DataType: INTEGER
          Type:
            TypeName: Measurement
Outputs:
  ModelRef:
    Value: !Ref ComponentModel
  ModelArn:
    Value: !GetAtt ComponentModel.AssetModelArn
"
            ),
            models: vec![DeclaredModel {
                ref_output: "ModelRef",
                arn_output: Some("ModelArn"),
                id_output: None,
                name: "Yaml Component",
                description: Some("A reusable component"),
                external_id: None,
                model_type: "COMPONENT_MODEL",
                properties: &[ExpectedProperty {
                    name: "Setpoint",
                    kind: "measurement",
                    unit: None,
                }],
                hierarchies: &[],
                declared_tags: &[],
            }],
        },
    ]
}

/// The stack-level tag every stack of this suite carries, which CloudFormation propagates to the
/// resources it creates.
fn stack_tag(stack_name: &str) -> Vec<(String, String)> {
    vec![
        member("Tags.member.1.Key", STACK_TAG_KEY),
        member("Tags.member.1.Value", stack_name),
    ]
}

/// Submit `template` as `stack_name` under the stack's own tag: a type AWS publishes is ADMITTED,
/// so this never sees the template-format refusal.
async fn submitted(router: &MultiServiceRouter, case: &str, stack_name: &str, template: &str) {
    let (status, body) = create_stack(router, stack_name, template, &stack_tag(stack_name)).await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected {IOTSITEWISE_ASSET_MODEL} to be a type a template may declare, \
         got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — {IOTSITEWISE_ASSET_MODEL} is a type \
         a template may declare — got {status} with body {body}"
    );
}

/// Deploy `template` as `stack_name` and answer the `DescribeStacks` body of the COMPLETED stack,
/// quoting the stack's own failure reasons when the create did not complete.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    submitted(router, case, stack_name, template).await;
    let reached = settled_stack_status(case, router, REGION, stack_name).await;
    assert_eq!(
        reached, "CREATE_COMPLETE",
        "case {case:?}: expected the create to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(router, REGION, stack_name).await
    );
    let (status, described) = describe_stack(router, stack_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with {described}"
    );
    described
}

/// One output of a settled stack, or an explanation naming the body it is missing from.
fn published(case: &str, described: &str, key: &str) -> String {
    output_value(described, key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {described}"))
}

/// Whether `id` is spelled as the `ID` IoT SiteWise draws for an asset model: the canonical
/// `8-4-4-4-12` hexadecimal form that member's own pattern fixes.
fn is_minted_uuid(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.len() == 5
        && groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.chars().all(|c| c.is_ascii_hexdigit()))
}

/// THE RULE, the positive direction: every asset model the stack reports as created is a record
/// that service holds, under the id the stack published, defined as the template declared — and
/// every value the type publishes is the one that service reported.
#[tokio::test]
async fn a_deployed_stack_publishes_the_asset_model_the_owning_service_created() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let described = deployed(&router, case, row.stack_name, &row.template).await;

        for declared in &row.models {
            let id = published(case, &described, declared.ref_output);
            assert!(
                is_minted_uuid(&id),
                "case {case:?}: expected the published handle to be an asset model id that \
                 service draws, got {id:?}"
            );

            let (status, reported) = describe_asset_model(&router, &id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the owning service to report the asset model the stack \
                 created under {id:?}, got {status} with {reported}"
            );
            assert_eq!(
                reported.get("assetModelId").and_then(Value::as_str),
                Some(id.as_str()),
                "case {case:?}: expected the model to carry the published id, got {reported}"
            );
            assert_eq!(
                reported.get("assetModelName").and_then(Value::as_str),
                Some(declared.name),
                "case {case:?}: expected the declared asset model name, got {reported}"
            );
            assert_eq!(
                reported.get("assetModelType").and_then(Value::as_str),
                Some(declared.model_type),
                "case {case:?}: expected the declared kind of asset model, got {reported}"
            );
            // The resource is reported created only once that service has APPLIED the
            // definition: a model still `CREATING` takes no asset at all.
            assert_eq!(
                reported.pointer("/assetModelStatus/state").and_then(Value::as_str),
                Some(ACTIVE),
                "case {case:?}: expected the stack to hold the resource open until the model is \
                 written, got {reported}"
            );
            if let Some(description) = declared.description {
                assert_eq!(
                    reported.get("assetModelDescription").and_then(Value::as_str),
                    Some(description),
                    "case {case:?}: expected the declared description, got {reported}"
                );
            }
            if let Some(external_id) = declared.external_id {
                assert_eq!(
                    reported.get("assetModelExternalId").and_then(Value::as_str),
                    Some(external_id),
                    "case {case:?}: expected the declared external id, got {reported}"
                );
            }

            // Every declared property is one that service holds, under the KIND the
            // declaration's own `TypeName` selected.
            let held_properties = reported
                .get("assetModelProperties")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or_default();
            assert_eq!(
                held_properties,
                declared.properties.len(),
                "case {case:?}: expected {} declared properties, got {reported}",
                declared.properties.len()
            );
            for expected in declared.properties {
                let held = reported_property(&reported, expected.name).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: no property {:?} in {reported}",
                        expected.name
                    )
                });
                assert!(
                    held.pointer(&format!("/type/{}", expected.kind)).is_some(),
                    "case {case:?}: expected property {:?} to be a {}, got {held}",
                    expected.name,
                    expected.kind
                );
                assert_eq!(
                    held.get("unit").and_then(Value::as_str),
                    expected.unit,
                    "case {case:?}: expected the declared unit of {:?}, got {held}",
                    expected.name
                );
            }

            // A declared hierarchy is one that service holds, pointing at the model the
            // declaration's own reference named.
            let held_hierarchies = reported
                .get("assetModelHierarchies")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                held_hierarchies.len(),
                declared.hierarchies.len(),
                "case {case:?}: expected {} declared hierarchies, got {reported}",
                declared.hierarchies.len()
            );
            for name in declared.hierarchies {
                let held = held_hierarchies
                    .iter()
                    .find(|hierarchy| {
                        hierarchy.get("name").and_then(Value::as_str) == Some(*name)
                    })
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: no hierarchy {name:?} in {reported}")
                    });
                let child = held
                    .get("childAssetModelId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert!(
                    is_minted_uuid(child),
                    "case {case:?}: expected the hierarchy to point at an asset model id that \
                     service minted, got {held}"
                );
                assert_eq!(
                    describe_asset_model(&router, child).await.0,
                    200,
                    "case {case:?}: expected the hierarchy's child model to exist in the owning \
                     service, got {held}"
                );
            }

            // ...and the values the type publishes are that service's own rather than
            // stand-ins: each is the one its own read reports for this model.
            let reported_arn = reported
                .get("assetModelArn")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(key) = declared.arn_output {
                assert_eq!(
                    published(case, &described, key),
                    reported_arn,
                    "case {case:?}: expected the published AssetModelArn to be the ARN that \
                     service reports for the model, got {reported}"
                );
            }
            if let Some(key) = declared.id_output {
                assert_eq!(
                    published(case, &described, key),
                    id,
                    "case {case:?}: expected the published AssetModelId to be the id the Ref \
                     resolves to"
                );
            }

            // The tags the model carries are the declaration's own beside the stack's.
            let held = resource_tags(&router, case, reported_arn).await;
            assert_eq!(
                held.get(STACK_TAG_KEY).and_then(Value::as_str),
                Some(row.stack_name),
                "case {case:?}: expected the stack's own tag on the model, got {held}"
            );
            for (key, value) in declared.declared_tags {
                assert_eq!(
                    held.get(*key).and_then(Value::as_str),
                    Some(*value),
                    "case {case:?}: expected the declared tag {key:?}, got {held}"
                );
            }
        }
    }
}

/// One reference row: how a formula variable names the property it stands for, and the
/// declaration that spells it that way.
struct ReferenceRow {
    case: &'static str,
    stack_name: &'static str,
    /// The `VariableValue` the metric's one variable carries.
    value: Value,
    /// Whether the referenced measurement declares an external id, which the `PropertyExternalId`
    /// spelling needs.
    external_id: Option<&'static str>,
}

/// The rows differ along the SPELLING of the reference, which is the whole of what this rule
/// generalises over: the template-local handle CloudFormation owns, the identifier the owning
/// member takes as written (a property NAME of the same model, which `VariableValue$propertyId`
/// documents as a value it accepts), and the external id, which that member takes in the
/// `externalId:` form it documents.
fn reference_rows() -> Vec<ReferenceRow> {
    vec![
        ReferenceRow {
            case: "the template-local PropertyLogicalId",
            stack_name: "sitewise-ref-logical",
            value: json!({"PropertyLogicalId": "ActivePower"}),
            external_id: None,
        },
        ReferenceRow {
            case: "a PropertyId the owning member takes as written",
            stack_name: "sitewise-ref-id",
            value: json!({"PropertyId": "ActivePower"}),
            external_id: None,
        },
        ReferenceRow {
            case: "a PropertyExternalId, in the externalId: form that member documents",
            stack_name: "sitewise-ref-external",
            value: json!({"PropertyExternalId": "active_power"}),
            external_id: Some("active_power"),
        },
    ]
}

/// THE RULE for the one translation CloudFormation owns: however a declaration spells the
/// property a formula variable stands for, the stored formula points at THAT property — the id
/// IoT SiteWise minted for the measurement the declaration named.
#[tokio::test]
async fn a_formula_variable_resolves_to_the_declared_property_however_it_is_spelled() {
    for row in reference_rows() {
        let router = router();
        let case = row.case;
        let mut measurement = json!({
            "LogicalId": "ActivePower",
            "Name": "ActivePower",
            "DataType": "DOUBLE",
            "Type": {"TypeName": "Measurement"}
        });
        if let Some(external_id) = row.external_id {
            measurement["ExternalId"] = json!(external_id);
        }
        let template = json!({
            "Resources": {
                "TurbineModel": {
                    "Type": IOTSITEWISE_ASSET_MODEL,
                    "Properties": {
                        "AssetModelName": "Reference Turbine",
                        "AssetModelProperties": [
                            measurement,
                            {
                                "LogicalId": "ActivePowerAvg",
                                "Name": "ActivePowerAvg",
                                "DataType": "DOUBLE",
                                "Type": {
                                    "TypeName": "Metric",
                                    "Metric": {
                                        "Expression": "avg(ap)",
                                        "Variables": [{"Name": "ap", "Value": row.value}],
                                        "Window": {"Tumbling": {"Interval": "1h"}}
                                    }
                                }
                            }
                        ]
                    }
                }
            },
            "Outputs": {"ModelRef": {"Value": {"Ref": "TurbineModel"}}}
        })
        .to_string();

        let described = deployed(&router, case, row.stack_name, &template).await;
        let id = published(case, &described, "ModelRef");
        let (status, reported) = describe_asset_model(&router, &id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the owning service to report the model, got {reported}"
        );
        let measurement_id = reported_property_id(&reported, "ActivePower")
            .unwrap_or_else(|| panic!("case {case:?}: no ActivePower property in {reported}"));
        let metric = reported_property(&reported, "ActivePowerAvg")
            .unwrap_or_else(|| panic!("case {case:?}: no ActivePowerAvg property in {reported}"));
        assert_eq!(
            metric.pointer("/type/metric/variables/0/value/propertyId"),
            Some(&Value::String(measurement_id.clone())),
            "case {case:?}: expected the stored variable to point at the measurement \
             {measurement_id:?}, got {metric}"
        );
        assert_eq!(
            metric.pointer("/type/metric/expression").and_then(Value::as_str),
            Some("avg(ap)"),
            "case {case:?}: expected the declared expression, got {metric}"
        );
        assert_eq!(
            metric
                .pointer("/type/metric/window/tumbling/interval")
                .and_then(Value::as_str),
            Some("1h"),
            "case {case:?}: expected the declared tumbling interval, got {metric}"
        );
    }
}

/// A changed declaration reaches the model IN PLACE: the id the stack publishes does not move,
/// the owning service reports what the new template declares, and a property the declaration
/// keeps keeps the id that service minted for it.
#[tokio::test]
async fn a_changed_declaration_reaches_the_asset_model_in_place() {
    let router = router();
    let case = "a renamed model with a widened metric and an added attribute";
    let stack_name = "sitewise-updated";
    let before = json!({
        "Resources": {
            "TurbineModel": {
                "Type": IOTSITEWISE_ASSET_MODEL,
                "Properties": {
                    "AssetModelName": "Before Turbine",
                    "AssetModelProperties": [
                        {
                            "LogicalId": "ActivePower",
                            "Name": "ActivePower",
                            "DataType": "DOUBLE",
                            "Type": {"TypeName": "Measurement"}
                        },
                        {
                            "LogicalId": "ActivePowerAvg",
                            "Name": "ActivePowerAvg",
                            "DataType": "DOUBLE",
                            "Type": {
                                "TypeName": "Metric",
                                "Metric": {
                                    "Expression": "avg(ap)",
                                    "Variables": [{
                                        "Name": "ap",
                                        "Value": {"PropertyLogicalId": "ActivePower"}
                                    }],
                                    "Window": {"Tumbling": {"Interval": "5m"}}
                                }
                            }
                        }
                    ],
                    "Tags": [{"Key": "stage", "Value": "before"}]
                }
            }
        },
        "Outputs": {"ModelRef": {"Value": {"Ref": "TurbineModel"}}}
    })
    .to_string();

    let described = deployed(&router, case, stack_name, &before).await;
    let id = published(case, &described, "ModelRef");
    let first = describe_asset_model(&router, &id).await.1;
    let measurement_id = reported_property_id(&first, "ActivePower")
        .unwrap_or_else(|| panic!("case {case:?}: no ActivePower property in {first}"));

    let after = json!({
        "Resources": {
            "TurbineModel": {
                "Type": IOTSITEWISE_ASSET_MODEL,
                "Properties": {
                    "AssetModelName": "After Turbine",
                    "AssetModelDescription": "The changed definition",
                    "AssetModelProperties": [
                        {
                            "LogicalId": "ActivePower",
                            "Name": "ActivePower",
                            "DataType": "DOUBLE",
                            "Type": {"TypeName": "Measurement"}
                        },
                        {
                            "LogicalId": "ActivePowerAvg",
                            "Name": "ActivePowerAvg",
                            "DataType": "DOUBLE",
                            "Type": {
                                "TypeName": "Metric",
                                "Metric": {
                                    "Expression": "avg(ap)",
                                    "Variables": [{
                                        "Name": "ap",
                                        "Value": {"PropertyLogicalId": "ActivePower"}
                                    }],
                                    "Window": {"Tumbling": {"Interval": "1d"}}
                                }
                            }
                        },
                        {
                            "LogicalId": "SerialNumber",
                            "Name": "SerialNumber",
                            "DataType": "STRING",
                            "Type": {
                                "TypeName": "Attribute",
                                "Attribute": {"DefaultValue": "unknown"}
                            }
                        }
                    ],
                    "Tags": [{"Key": "stage", "Value": "after"}]
                }
            }
        },
        "Outputs": {"ModelRef": {"Value": {"Ref": "TurbineModel"}}}
    })
    .to_string();

    let (status, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack_name),
            member("TemplateBody", &after),
            member("Tags.member.1.Key", STACK_TAG_KEY),
            member("Tags.member.1.Value", stack_name),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with {body}"
    );
    let reached = settled_stack_status(case, &router, REGION, stack_name).await;
    assert_eq!(
        reached, "UPDATE_COMPLETE",
        "case {case:?}: expected the update to complete, got {reached} with failure reasons {:?}",
        stack_event_reasons(&router, REGION, stack_name).await
    );
    let described = describe_stack(&router, stack_name).await.1;

    // The handle did not move: the model was changed, not replaced.
    assert_eq!(
        published(case, &described, "ModelRef"),
        id,
        "case {case:?}: expected the same asset model id after the update"
    );

    let (status, reported) = describe_asset_model(&router, &id).await;
    assert_eq!(
        (
            status,
            reported.get("assetModelName").and_then(Value::as_str),
            reported.get("assetModelDescription").and_then(Value::as_str),
        ),
        (200, Some("After Turbine"), Some("The changed definition")),
        "case {case:?}: expected the changed declaration on the model, got {reported}"
    );
    assert_eq!(
        reported.pointer("/assetModelStatus/state").and_then(Value::as_str),
        Some(ACTIVE),
        "case {case:?}: expected the update to be held open until the model is written, got \
         {reported}"
    );
    // The property the declaration KEPT keeps the identity that service minted for it, so the
    // formula and anything else that references it still points at the same property.
    assert_eq!(
        reported_property_id(&reported, "ActivePower"),
        Some(measurement_id.clone()),
        "case {case:?}: expected the kept property to keep its id {measurement_id:?}, got \
         {reported}"
    );
    let metric = reported_property(&reported, "ActivePowerAvg")
        .unwrap_or_else(|| panic!("case {case:?}: no ActivePowerAvg property in {reported}"));
    assert_eq!(
        metric
            .pointer("/type/metric/window/tumbling/interval")
            .and_then(Value::as_str),
        Some("1d"),
        "case {case:?}: expected the widened tumbling window, got {metric}"
    );
    assert_eq!(
        metric.pointer("/type/metric/variables/0/value/propertyId"),
        Some(&Value::String(measurement_id)),
        "case {case:?}: expected the formula to still point at the kept measurement, got {metric}"
    );
    // ...and the property the new declaration ADDED is one that service now holds.
    assert!(
        reported_property(&reported, "SerialNumber").is_some(),
        "case {case:?}: expected the added attribute on the model, got {reported}"
    );

    let arn = reported
        .get("assetModelArn")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let held = resource_tags(&router, case, arn).await;
    assert_eq!(
        held.get("stage").and_then(Value::as_str),
        Some("after"),
        "case {case:?}: expected the re-valued declared tag, got {held}"
    );
}

/// Deleting the stack takes the asset model away from the owning service, which is what makes a
/// stack's resources the stack's own rather than leftovers — and that service then answers its
/// own not-found for the id the stack published.
#[tokio::test]
async fn deleting_the_stack_takes_the_asset_model_away() {
    let router = router();
    let case = "an asset model removed with the stack";
    let stack_name = "sitewise-deleted";
    let template = json!({
        "Resources": {
            "TurbineModel": {
                "Type": IOTSITEWISE_ASSET_MODEL,
                "Properties": {
                    "AssetModelName": "Deleted Turbine",
                    "AssetModelProperties": [{
                        "LogicalId": "ActivePower",
                        "Name": "ActivePower",
                        "DataType": "DOUBLE",
                        "Type": {"TypeName": "Measurement"}
                    }]
                }
            }
        },
        "Outputs": {"ModelRef": {"Value": {"Ref": "TurbineModel"}}}
    })
    .to_string();

    let described = deployed(&router, case, stack_name, &template).await;
    let id = published(case, &described, "ModelRef");
    assert_eq!(
        describe_asset_model(&router, &id).await.0,
        200,
        "case {case:?}: expected the asset model {id:?} to exist before the delete"
    );

    let (status, deleted) = call(&router, "DeleteStack", &[member("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
    );

    // Wait for the CONDITION — the record released — under the harness's own generous deadline,
    // so a loaded host cannot decide the outcome.
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let status = describe_asset_model(&router, &id).await.0;
        if status != 200 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the asset model to be released, that service still answers \
             {status}"
        );
        tokio::time::sleep(SETTLE_POLL_INTERVAL).await;
    }

    let (status, answered) = describe_asset_model(&router, &id).await;
    assert_eq!(
        status, NOT_FOUND_STATUS,
        "case {case:?}: expected the model to be gone with the stack, got {status} with {answered}"
    );
    let code = answered
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        code.ends_with(RESOURCE_NOT_FOUND),
        "case {case:?}: expected {RESOURCE_NOT_FOUND} for the removed model, got {answered}"
    );
    assert!(
        listed_asset_model_ids(&router).await.is_empty(),
        "case {case:?}: expected no asset model the stack created left in the account, got {:?}",
        listed_asset_model_ids(&router).await
    );
}

/// One refusal row: a definition the owning service refuses, and text its own refusal carries.
struct Refused {
    case: &'static str,
    stack_name: &'static str,
    properties: Value,
    /// Text the owning service's own refusal must carry, which is what says the diagnostic is
    /// that service's rather than a template-format error.
    names: &'static str,
}

/// The rows differ along WHICH rule of an asset model definition the declaration breaks — the
/// uniqueness of a property name within the model, the requirement that every token of a formula
/// be a variable the definition declares, and the published limits a tumbling window lies inside
/// — so the refusal is the owning service's whatever the fault is.
fn refused_definitions() -> Vec<Refused> {
    vec![
        Refused {
            case: "two properties sharing one name",
            stack_name: "sitewise-duplicate-name",
            properties: json!([
                {
                    "LogicalId": "First",
                    "Name": "ActivePower",
                    "DataType": "DOUBLE",
                    "Type": {"TypeName": "Measurement"}
                },
                {
                    "LogicalId": "Second",
                    "Name": "ActivePower",
                    "DataType": "DOUBLE",
                    "Type": {"TypeName": "Measurement"}
                }
            ]),
            names: "name is not unique",
        },
        Refused {
            case: "an expression naming a token the definition does not declare",
            stack_name: "sitewise-unknown-token",
            properties: json!([
                {
                    "LogicalId": "ActivePower",
                    "Name": "ActivePower",
                    "DataType": "DOUBLE",
                    "Type": {"TypeName": "Measurement"}
                },
                {
                    "LogicalId": "ActivePowerAvg",
                    "Name": "ActivePowerAvg",
                    "DataType": "DOUBLE",
                    "Type": {
                        "TypeName": "Metric",
                        "Metric": {
                            "Expression": "avg(nope)",
                            "Variables": [{
                                "Name": "ap",
                                "Value": {"PropertyLogicalId": "ActivePower"}
                            }],
                            "Window": {"Tumbling": {"Interval": "1h"}}
                        }
                    }
                }
            ]),
            names: "Unknown function or variable",
        },
        Refused {
            case: "a tumbling interval below the published floor",
            stack_name: "sitewise-short-window",
            properties: json!([
                {
                    "LogicalId": "ActivePower",
                    "Name": "ActivePower",
                    "DataType": "DOUBLE",
                    "Type": {"TypeName": "Measurement"}
                },
                {
                    "LogicalId": "ActivePowerAvg",
                    "Name": "ActivePowerAvg",
                    "DataType": "DOUBLE",
                    "Type": {
                        "TypeName": "Metric",
                        "Metric": {
                            "Expression": "avg(ap)",
                            "Variables": [{
                                "Name": "ap",
                                "Value": {"PropertyLogicalId": "ActivePower"}
                            }],
                            "Window": {"Tumbling": {"Interval": "30s"}}
                        }
                    }
                }
            ]),
            names: "is not within limits",
        },
    ]
}

/// THE RULE, the refusal direction: a declaration the owning service refuses fails the RESOURCE
/// and rolls the stack back with that service's own words — it is never a template-format error,
/// and nothing is left behind in that service.
#[tokio::test]
async fn a_definition_the_owning_service_refuses_rolls_the_stack_back() {
    for row in refused_definitions() {
        let router = router();
        let case = row.case;
        let template = json!({
            "Resources": {
                "TurbineModel": {
                    "Type": IOTSITEWISE_ASSET_MODEL,
                    "Properties": {
                        "AssetModelName": "Refused Turbine",
                        "AssetModelProperties": row.properties
                    }
                }
            }
        })
        .to_string();

        // The body is ADMITTED: the type is one a template may declare, so the fault is the
        // declared VALUE and not the resource type.
        submitted(&router, case, row.stack_name, &template).await;
        let reached = settled_stack_status(case, &router, REGION, row.stack_name).await;
        assert_eq!(
            reached, "ROLLBACK_COMPLETE",
            "case {case:?}: expected the refused create to roll back, got {reached} with reasons \
             {:?}",
            stack_event_reasons(&router, REGION, row.stack_name).await
        );

        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack_name,
            "TurbineModel",
            "CREATE_FAILED",
        )
        .await;
        let (quoted, _) = quoted_and_class(case, &reason);
        assert!(
            !quoted.contains(UNRECOGNIZED_TYPES),
            "case {case:?}: expected the owning service's refusal, got {reason:?}"
        );
        assert!(
            quoted.contains(row.names),
            "case {case:?}: expected the refusal to carry {:?}, got {reason:?}",
            row.names
        );

        // Nothing was created: the account holds no asset model the stack could have made.
        let listed = listed_asset_model_ids(&router).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected the refused create to leave no asset model, got {listed:?}"
        );
    }
}

/// The catalogue entries the rule rests on: the type is published and recognised, a near-miss
/// spelling of it is not, it is identified by the id its owning service mints, and it reports the
/// return values its own section publishes.
#[test]
fn the_catalogue_publishes_the_type_and_what_it_returns() {
    assert!(
        AWS_RESOURCE_TYPES.contains(&IOTSITEWISE_ASSET_MODEL),
        "expected {IOTSITEWISE_ASSET_MODEL:?} in the published catalogue, it is absent"
    );
    assert!(
        is_published(IOTSITEWISE_ASSET_MODEL) && is_recognized(IOTSITEWISE_ASSET_MODEL),
        "expected {IOTSITEWISE_ASSET_MODEL:?} to be a type a template may declare, it is not"
    );
    for near_miss in [
        "AWS::IotSiteWise::AssetModel",
        "AWS::IoTSiteWise::AssetModels",
        "AWS::IoTSiteWise::Model",
    ] {
        assert!(
            !is_recognized(near_miss),
            "expected {near_miss:?} to be unrecognized, it is recognized"
        );
    }
    assert!(
        identity_is_service_assigned(IOTSITEWISE_ASSET_MODEL),
        "expected {IOTSITEWISE_ASSET_MODEL:?} to take the identity its owning service assigns, \
         it does not"
    );
    assert_eq!(
        published_attribute_names(IOTSITEWISE_ASSET_MODEL),
        &["AssetModelArn", "AssetModelId"],
        "expected the two return values the type's own section publishes"
    );
}
