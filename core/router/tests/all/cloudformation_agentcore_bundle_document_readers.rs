// SPDX-License-Identifier: CC0-1.0

//! What EVERY reader of a configuration bundle an `AWS::BedrockAgentCore::ConfigurationBundle`
//! deployed reports for the component documents the template declared, and what is left of
//! that bundle once the stack that declared it is gone.
//!
//! The rule under test: **a scalar a template states inside a property whose resource-type
//! schema types its values as strings reaches the resource provider as that scalar's own
//! textual spelling — whatever depth it sits at, whether it was written literally or produced
//! by an intrinsic — while the keys of the data-keyed document around it (the component
//! identifiers and the configuration's own member names) and the document's nesting are
//! carried through untouched; the control plane then stores exactly what it was handed, so
//! every reader of that stored document (`GetConfigurationBundle` on the default branch, on
//! the branch named explicitly, and `GetConfigurationBundleVersion` on the version the stack
//! published) reports the same document, and the version listing reports that one version.**
//!
//! Two crates have to agree for the rule to hold — CloudFormation marshals the declaration
//! and makes the create, the Amazon Bedrock AgentCore control plane answers the reads — so
//! the suite lives here: a crate-local test can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: how many components the bundle
//! declares and which of the characters `ComponentIdentifier`'s pattern admits their keys use
//! (`smithy_query(query="shape",shape="ComponentConfigurationMap")`), the KIND of leaf
//! (boolean, whole number, fractional number, negative number, string, null) and where it
//! sits (directly under the configuration, inside a nested object, inside an array, inside an
//! object inside an array), the CASE of the configuration's own member names, the shape of
//! the configuration document itself (an object, an empty object, an array), and whether the
//! leaf was written literally or reached the property through a `Ref` of a template
//! parameter.
//!
//! The expected documents are written out by hand from the rule rather than computed from
//! either crate, so a walk that re-cases or re-types a leaf on both sides cannot agree with
//! itself.
//!
//! Beside them, [`a_stack_delete_leaves_the_bundle_it_declared_nowhere`] pins the other end
//! of the round trip: once the stack is deleted the bundle it published is no longer there to
//! read, which the control plane answers with its modelled refusal.
//!
//! Nothing here waits a fixed time: a deployment's own transitions are clock-owed, so every
//! wait polls the condition it is waiting for until it holds or a generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// How long a clock-owed transition is waited for before the wait is a failure.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The signing name both AgentCore planes share (`sigv4Name: bedrock-agentcore`).
const AGENTCORE: &str = "bedrock-agentcore";

/// The branch a configuration bundle's versions are committed on when nothing names one,
/// which the model documents on `CreateConfigurationBundleRequest$branchName` ("Defaults to
/// mainline if not specified").
const DEFAULT_BRANCH: &str = "mainline";

/// The error shape `GetConfigurationBundle` models for a bundle this service does not hold
/// (`smithy_query(query="operation",operation="GetConfigurationBundle")`, HTTP 404).
const NOT_FOUND_SHAPE: &str = "ResourceNotFoundException";

/// The sentence this family's not-found refusal carries, which names the resource class and
/// nothing of the request.
const BUNDLE_NOT_FOUND: &str = "Configuration bundle not found";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// What one AgentCore control-plane call answered: its status, the error shape its
/// `x-amzn-errortype` header names (empty for a success) and its body.
struct Answer {
    status: u16,
    error_type: String,
    body: Value,
}

impl Answer {
    /// The shape the body itself names, which `restJson1` writes under `__type`.
    fn body_type(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The `message` the refusal carries.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }
}

/// Call one AgentCore control-plane operation over its own restJson1 wire.
async fn agentcore(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|document| document.to_string()).unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header(
            "host",
            format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        )
        .header("authorization", authorization(AGENTCORE));
    if !payload.is_empty() {
        request = request.header("content-type", "application/json");
    }
    let request = request
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    Answer {
        status,
        error_type,
        body,
    }
}

/// Whether a stack status is one a deployment STOPS in.
fn is_terminal(stack_status: &str) -> bool {
    stack_status.ends_with("_COMPLETE") || stack_status.ends_with("_FAILED")
}

/// Poll `DescribeStacks` until the stack rests in a terminal status, and answer that body.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) = cloudformation(
            router,
            "DescribeStacks",
            &[("StackName".to_string(), stack_name.to_string())],
        )
        .await;
        if status == 200 && opt_element(&body, "StackStatus").is_some_and(|it| is_terminal(&it)) {
            return body;
        }
        if Instant::now() >= deadline {
            panic!(
                "case {case:?}: timed out waiting for the stack to rest in a terminal status; \
                 last saw HTTP {status} with {body}"
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Deploy `template` as `stack_name` and answer the stack's outputs once it has settled,
/// failing with the stack's events when it did not reach `CREATE_COMPLETE`.
async fn deployed_outputs(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: Value,
) -> std::collections::BTreeMap<String, String> {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName".to_string(), stack_name.to_string()),
            ("TemplateBody".to_string(), template.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );

    let settled = settled_stack(router, case, stack_name).await;
    if opt_element(&settled, "StackStatus").as_deref() != Some("CREATE_COMPLETE") {
        let (_, events) = cloudformation(
            router,
            "DescribeStackEvents",
            &[("StackName".to_string(), stack_name.to_string())],
        )
        .await;
        panic!("case {case:?}: expected the stack to complete, got {settled} with {events}");
    }
    outputs_of(&settled)
}

/// One output the stack published, which every row of this suite needs.
fn published<'a>(
    outputs: &'a std::collections::BTreeMap<String, String>,
    case: &str,
    key: &str,
) -> &'a str {
    outputs
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output among {outputs:?}"))
        .as_str()
}

/// The template one row deploys: one bundle resource carrying `components` as its
/// `Components` property, publishing the three identities the type reports.
fn bundle_template(bundle_name: &str, parameters: Option<Value>, components: Value) -> Value {
    let mut template = json!({
        "Resources": {"Bundle": {
            "Type": "AWS::BedrockAgentCore::ConfigurationBundle",
            "Properties": {
                "BundleName": bundle_name,
                "Description": "deployed by a CloudFormation stack",
                "Components": components
            }
        }},
        "Outputs": {
            "BundleId": {"Value": {"Fn::GetAtt": ["Bundle", "BundleId"]}},
            "BundleArn": {"Value": {"Fn::GetAtt": ["Bundle", "BundleArn"]}},
            "VersionId": {"Value": {"Fn::GetAtt": ["Bundle", "VersionId"]}}
        }
    });
    if let Some(parameters) = parameters {
        template["Parameters"] = parameters;
    }
    template
}

/// One row: a bundle declared by a stack, and the `components` map every reader of it must
/// report.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    bundle_name: &'static str,
    /// The template's `Parameters`, for a row whose leaves reach the property through a
    /// `Ref`.
    parameters: Option<Value>,
    /// The `Components` property as the template states it.
    declared: Value,
    /// The `components` map the control plane must report, written out from the rule.
    expected: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row::new(
            "one component, a leaf of every kind at every depth, member names kept as written",
            "agentcore-bundle-readers-one",
            "bundleReadersOne",
            json!({"sim2real_component": {"Configuration": {
                "Enabled": true,
                "Threshold": 7,
                "Ratio": 0.25,
                "Offset": -3,
                "Model": "a-model",
                "Fallback": null,
                "limits": {"Depth": 2, "Strict": false},
                "stages": [1, false, "two", {"Weight": 0.5}]
            }}}),
            json!({"sim2real_component": {"configuration": {
                "Enabled": "true",
                "Threshold": "7",
                "Ratio": "0.25",
                "Offset": "-3",
                "Model": "a-model",
                "Fallback": null,
                "limits": {"Depth": "2", "Strict": "false"},
                "stages": ["1", "false", "two", {"Weight": "0.5"}]
            }}}),
        ),
        Row::new(
            "three components whose identifiers use the characters the key pattern admits, and \
             three shapes of configuration document",
            "agentcore-bundle-readers-many",
            "bundleReadersMany",
            json!({
                "agent-runtime/config.v1": {"Configuration": {"maxTokens": 4096}},
                "arn:aws:bedrock-agentcore:us-east-1:123456789012:memory/abc": {
                    "Configuration": {"strategies": [{"semantic": true, "window": 10}]}
                },
                "gateway_defaults": {"Configuration": {}}
            }),
            json!({
                "agent-runtime/config.v1": {"configuration": {"maxTokens": "4096"}},
                "arn:aws:bedrock-agentcore:us-east-1:123456789012:memory/abc": {
                    "configuration": {"strategies": [{"semantic": "true", "window": "10"}]}
                },
                "gateway_defaults": {"configuration": {}}
            }),
        ),
        Row {
            case: "leaves that reach the property through a Ref of a template parameter, \
                   beside a literal one",
            stack_name: "agentcore-bundle-readers-refs",
            bundle_name: "bundleReadersRefs",
            parameters: Some(json!({
                "Threshold": {"Type": "Number", "Default": 7},
                "Variant": {"Type": "String", "Default": "fast"}
            })),
            declared: json!({"sim2real_component": {"Configuration": {
                "threshold": {"Ref": "Threshold"},
                "variant": {"Ref": "Variant"},
                "literal": 11
            }}}),
            expected: json!({"sim2real_component": {"configuration": {
                "threshold": "7",
                "variant": "fast",
                "literal": "11"
            }}}),
        },
    ]
}

impl Row {
    /// A row whose leaves are all written literally in the template.
    fn new(
        case: &'static str,
        stack_name: &'static str,
        bundle_name: &'static str,
        declared: Value,
        expected: Value,
    ) -> Self {
        Self {
            case,
            stack_name,
            bundle_name,
            parameters: None,
            declared,
            expected,
        }
    }
}

#[tokio::test]
async fn every_reader_reports_the_document_the_stack_handed_the_control_plane() {
    for row in rows() {
        let case = row.case;
        let router = build_router();
        let outputs = deployed_outputs(
            &router,
            case,
            row.stack_name,
            bundle_template(row.bundle_name, row.parameters.clone(), row.declared.clone()),
        )
        .await;
        let bundle_id = published(&outputs, case, "BundleId");
        let bundle_arn = published(&outputs, case, "BundleArn");
        let version_id = published(&outputs, case, "VersionId");

        // Every reader of the stored document, each addressed the way its own `@http`
        // binding spells it.
        let readers = [
            (
                "GetConfigurationBundle on the default branch",
                format!("/configuration-bundles/{bundle_id}"),
            ),
            (
                "GetConfigurationBundle on the default branch named explicitly",
                format!("/configuration-bundles/{bundle_id}?branchName={DEFAULT_BRANCH}"),
            ),
            (
                "GetConfigurationBundleVersion on the version the stack published",
                format!("/configuration-bundles/{bundle_id}/versions/{version_id}"),
            ),
        ];
        for (reader, uri) in readers {
            let read = agentcore(&router, "GET", &uri, None).await;
            assert_eq!(
                read.status, 200,
                "case {case:?} ({reader}): expected HTTP 200, got {} ({})",
                read.status, read.body
            );
            assert_eq!(
                read.body["components"], row.expected,
                "case {case:?} ({reader}): expected the marshalled document {}, got {}",
                row.expected, read.body["components"]
            );
            assert_eq!(
                read.body["bundleArn"].as_str().unwrap_or_default(),
                bundle_arn,
                "case {case:?} ({reader}): expected the ARN the stack published, got {}",
                read.body["bundleArn"]
            );
            assert_eq!(
                read.body["bundleName"].as_str().unwrap_or_default(),
                row.bundle_name,
                "case {case:?} ({reader}): expected the declared bundle name, got {}",
                read.body["bundleName"]
            );
        }

        // The version listing holds exactly the version the stack's create minted, under the
        // same identities.
        let listed = agentcore(
            &router,
            "POST",
            &format!("/configuration-bundles/{bundle_id}/versions"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected HTTP 200 from ListConfigurationBundleVersions, got {} ({})",
            listed.status, listed.body
        );
        let versions = listed.body["versions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let reported: Vec<&str> = versions
            .iter()
            .map(|version| version["versionId"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            reported,
            vec![version_id],
            "case {case:?}: expected the one version the stack published, got {}",
            listed.body["versions"]
        );
        assert_eq!(
            versions[0]["bundleArn"].as_str().unwrap_or_default(),
            bundle_arn,
            "case {case:?}: expected the listed version to carry the published ARN, got {}",
            versions[0]["bundleArn"]
        );
    }
}

/// RULE (the other end of the round trip): the bundle a stack declared is the stack's, so
/// once the stack is deleted there is no bundle at that identifier to read, and the control
/// plane answers the modelled refusal rather than an empty envelope.
#[tokio::test]
async fn a_stack_delete_leaves_the_bundle_it_declared_nowhere() {
    let router = build_router();
    let row = Row::new(
        "a bundle deleted with the stack that declared it",
        "agentcore-bundle-readers-teardown",
        "bundleReadersTeardown",
        json!({"sim2real_component": {"Configuration": {"enabled": true, "threshold": 7}}}),
        json!({"sim2real_component": {"configuration": {"enabled": "true", "threshold": "7"}}}),
    );
    let case = row.case;
    let outputs = deployed_outputs(
        &router,
        case,
        row.stack_name,
        bundle_template(row.bundle_name, None, row.declared.clone()),
    )
    .await;
    let bundle_id = published(&outputs, case, "BundleId").to_string();

    let read = agentcore(
        &router,
        "GET",
        &format!("/configuration-bundles/{bundle_id}"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the deployed bundle must be readable before the delete, got {} ({})",
        read.status, read.body
    );
    assert_eq!(
        read.body["components"], row.expected,
        "case {case:?}: expected the marshalled document {}, got {}",
        row.expected, read.body["components"]
    );

    let (status, body) = cloudformation(
        &router,
        "DeleteStack",
        &[("StackName".to_string(), row.stack_name.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
    );

    // The teardown is clock-owed too, so the wait looks again until the bundle is gone.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let gone = loop {
        let read = agentcore(
            &router,
            "GET",
            &format!("/configuration-bundles/{bundle_id}"),
            None,
        )
        .await;
        if read.status != 200 {
            break read;
        }
        if Instant::now() >= deadline {
            panic!(
                "case {case:?}: timed out waiting for the deleted stack's bundle to be gone; \
                 last saw HTTP {} with {}",
                read.status, read.body
            );
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    assert_eq!(
        (gone.status, gone.error_type.as_str(), gone.body_type()),
        (404, NOT_FOUND_SHAPE, NOT_FOUND_SHAPE),
        "case {case:?}: expected HTTP 404 naming {NOT_FOUND_SHAPE}, got {} {:?} ({})",
        gone.status,
        gone.error_type,
        gone.body
    );
    assert_eq!(
        gone.message(),
        BUNDLE_NOT_FOUND,
        "case {case:?}: expected the family's sentence {BUNDLE_NOT_FOUND:?}, got {:?}",
        gone.message()
    );
    assert!(
        !gone.message().contains(&bundle_id),
        "case {case:?}: the sentence must echo no identifier, got {:?}",
        gone.message()
    );
}
