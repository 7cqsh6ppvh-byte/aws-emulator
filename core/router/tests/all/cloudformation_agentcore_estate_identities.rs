// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack PUBLISHES for the rest of the Amazon Bedrock AgentCore estate,
//! and that the estate deploys at all.
//!
//! The rule under test: **the identity a stack publishes for a resource is the one the owning
//! service MINTED for it — for every one of these types the ARN its create answers — and each
//! `Fn::GetAtt` attribute is the member of the same name that service reports, read off the
//! resource once it is up.** So `Ref` names something the control plane resolves: a client that
//! wires `{"Ref": "<resource>"}` into another resource, an IAM policy or a call of that service
//! hands over the ARN that service itself answers, and `Fn::GetAtt` of the type's own id
//! attribute hands over the identifier its calls bind.
//!
//! Two crates have to agree for that to hold — CloudFormation makes the call and the AgentCore
//! control plane serves it — so the suite lives here: a crate-local test can only ever see one
//! side of it. The sibling suite
//! `cloudformation_provisions_agentcore_resources.rs` pins the same rule for the runtime, the
//! memory, the gateway and its targets.
//!
//! What the rows span: the resource FAMILY (a dataset, an OAuth2 credential provider, an agent
//! runtime's endpoint), whether the ARN nests the resource under another resource of the same
//! stack or stands alone, whether the declaration NAMES the resource or leaves CloudFormation
//! to, both template spellings, and `Ref` beside each attribute the type publishes. The two
//! tests after the table are the other half of the same rule: an estate a template declares
//! reaches `CREATE_COMPLETE` and reads back through that service, rather than failing its
//! resource and rolling the stack back; and every output such a stack declares is reported as a
//! complete pair, a key AND its value.
//!
//! Nothing here waits a fixed time: a deployment's transition and the control plane's are both
//! clock-owed, so every wait polls the condition until it holds or a generous deadline passes
//! ([`settled_stack`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery percent-encoder and the XML readers every awsQuery suite in this crate shares,
// written once in `all/query_wire.rs`.
use crate::query_wire::{block_of, elements, form_encode, opt_element, outputs_of};

/// The ARN path segment one ENDPOINT of an agent runtime is addressed under
/// (`AgentRuntimeEndpointArn`: `…:runtime/<runtime>/runtime-endpoint/<endpoint>`).
const RUNTIME_ENDPOINT_SEGMENT: &str = "runtime-endpoint";

/// The region every request here is signed for, and so the Region the stack and its AgentCore
/// resources belong to.
const REGION: &str = "us-east-1";

/// How long a clock-owed transition is waited for before the wait is a failure: generously more
/// than the spans the stack and the control plane owe, so a loaded host still reaches the
/// condition.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);

/// How often a wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The signing name the AgentCore control plane shares with the AgentCore data plane
/// (`sigv4Name: bedrock-agentcore`): the route decides which of the two serves a request.
const AGENTCORE: &str = "bedrock-agentcore";

/// The service principal an execution role this control plane assumes has to admit.
const AGENTCORE_PRINCIPAL: &str = "bedrock-agentcore.amazonaws.com";

/// The status the dataset, consent-portal, online-evaluation-config, gateway rate-limit and
/// gateway rule families report a resource ready in (`DatasetStatus$ACTIVE` and its siblings).
const ACTIVE: &str = "ACTIVE";

/// The status the credential-provider and the runtime-endpoint families report one ready in
/// (`Status$READY`, `AgentRuntimeEndpointStatus$READY`).
const READY: &str = "READY";

/// The emulator with the services these rows exercise, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them: CloudFormation, the AgentCore control plane the stack
/// calls, IAM — because that control plane resolves an execution role against this account's
/// IAM before it stores the resource that runs as it — AWS Secrets Manager, which holds the
/// client secret a credential provider is created with, and Amazon CloudWatch Logs, for the log
/// group an online evaluation reads agent traces from.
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
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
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
    members: &[(&str, &str)],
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

/// Call one AgentCore control-plane operation over its own restJson1 wire, on the method and
/// URI its `@http` binding names, under the signing name both AgentCore planes share.
async fn agentcore(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|document| document.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header(
            "host",
            format!("bedrock-agentcore-control.{REGION}.amazonaws.com"),
        )
        .header("content-type", "application/json")
        .header("authorization", authorization(AGENTCORE))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Whether a stack status is one a deployment STOPS in, rather than one it is passing through:
/// CloudFormation's own statuses end in `_IN_PROGRESS` while work is outstanding.
fn is_terminal(stack_status: &str) -> bool {
    stack_status.ends_with("_COMPLETE") || stack_status.ends_with("_FAILED")
}

/// Poll `DescribeStacks` until the stack rests in a terminal status, and answer that body.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks must answer 200 while waiting for the stack, got \
             {status} {body}"
        );
        if opt_element(&body, "StackStatus").is_some_and(|held| is_terminal(&held)) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never rested in a terminal status; last saw {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create a stack, acknowledging the IAM resources a template may declare, then wait for it to
/// settle and answer the `DescribeStacks` body.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", template),
            // "If you have IAM resources with custom names, you must specify
            // CAPABILITY_NAMED_IAM", which acknowledges both forms.
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    settled_stack(router, case, stack_name).await
}

/// Assert the stack reached `CREATE_COMPLETE`, quoting what its own events reported when it did
/// not — the per-resource `ResourceStatusReason` is the only account a client gets of why a
/// deployment was rolled back.
async fn assert_create_complete(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    body: &str,
) {
    let reached = opt_element(body, "StackStatus");
    if reached.as_deref() == Some("CREATE_COMPLETE") {
        return;
    }
    let (_, events) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
    let reasons = elements(&events, "ResourceStatusReason").join(" | ");
    panic!(
        "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {reached:?}; the \
         deployment reported {reasons}"
    );
}

/// Delete the stack and wait until the deletion rests: the body of the settled read, or the
/// empty string once this service no longer reports the stack at all.
///
/// The TOMBSTONE half of a deployment: deleting the stack deletes the resources it created, and
/// a resource whose owning service reports the removal still under way holds the operation open
/// — so a deletion that never rests is one of those waits that is never released.
async fn delete_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
) -> String {
    let (status, body) =
        cloudformation(router, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        if status != 200 {
            return String::new();
        }
        if opt_element(&body, "StackStatus").is_some_and(|held| is_terminal(&held)) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deletion never rested in a terminal status; last saw {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One output the stack must report, as the text it carries.
fn published(case: &str, body: &str, key: &str) -> String {
    outputs_of(body)
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: no {key} output in {body}"))
        .clone()
}

/// Every `OutputKey` a `DescribeStacks` answer carries, read WITHOUT the values — so a key
/// reported with no `OutputValue` is told apart from one that is not reported at all, which is
/// what a client indexing an output by key meets as a missing member.
fn output_keys(body: &str) -> Vec<String> {
    block_of(body, "Outputs")
        .map(|outputs| elements(outputs, "OutputKey"))
        .unwrap_or_default()
}

/// The IAM role an AgentCore resource's declaration names, as the resources a template declares:
/// the control plane resolves the role before it stores the resource that runs as it, so the
/// role has to be one this account's IAM really holds with a trust policy admitting this
/// service.
fn agent_role(logical_id: &str, role_name: &str) -> String {
    [
        format!("  {logical_id}:\n"),
        "    Type: AWS::IAM::Role\n".to_string(),
        "    Properties:\n".to_string(),
        format!("      RoleName: {role_name}\n"),
        "      AssumeRolePolicyDocument:\n".to_string(),
        "        Version: '2012-10-17'\n".to_string(),
        "        Statement:\n".to_string(),
        "          - Effect: Allow\n".to_string(),
        "            Principal:\n".to_string(),
        format!("              Service: {AGENTCORE_PRINCIPAL}\n"),
        "            Action: sts:AssumeRole\n".to_string(),
    ]
    .concat()
}

/// `GetDataset` on one id (`GET /datasets/{datasetId}`).
async fn get_dataset(router: &MultiServiceRouter, dataset_id: &str) -> (u16, Value) {
    agentcore(router, "GET", &format!("/datasets/{dataset_id}"), None).await
}

/// `GetOauth2CredentialProvider` on one name — the provider's own call takes the name in the
/// BODY (`POST /identities/GetOauth2CredentialProvider`).
async fn get_oauth2_provider(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    agentcore(
        router,
        "POST",
        "/identities/GetOauth2CredentialProvider",
        Some(serde_json::json!({"name": name})),
    )
    .await
}

/// `GetAgentRuntimeEndpoint` on one runtime-and-endpoint pair
/// (`GET /runtimes/{agentRuntimeId}/runtime-endpoints/{endpointName}/`).
async fn get_runtime_endpoint(
    router: &MultiServiceRouter,
    runtime_id: &str,
    endpoint_name: &str,
) -> (u16, Value) {
    agentcore(
        router,
        "GET",
        &format!("/runtimes/{runtime_id}/runtime-endpoints/{endpoint_name}/"),
        None,
    )
    .await
}

/// The last path segment of an ARN, which is the label this family's own calls bind.
fn last_segment(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

/// How one row reads its resource back through the control plane's own wire.
#[derive(Debug, Clone, Copy)]
enum Readback {
    /// A dataset, addressed by the `datasetId` its ARN carries; `ListDatasets` reports the same
    /// `(datasetId, datasetArn)` pair.
    Dataset,
    /// An OAuth2 credential provider, addressed by the name its ARN carries.
    Oauth2Provider,
    /// An agent runtime's endpoint, addressed by the runtime and the endpoint name its ARN
    /// nests it under.
    RuntimeEndpoint,
}

/// One row: a template whose outputs publish `Ref` beside every attribute the type has, and
/// what the control plane must report for the resource it created.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    /// The read that resolves what `Ref` published.
    readback: Readback,
    /// The member that read reports the resource's own ARN under, and the output key carrying
    /// it: `Ref` must answer that same ARN.
    arn: (&'static str, &'static str),
    /// The member that read reports the identifier its own calls bind under, and the output key
    /// carrying the attribute that publishes it.
    identifier: (&'static str, &'static str),
    /// The status the control plane reports a resource of this family READY in, which is what
    /// the type's `Status` attribute publishes for a stack that waited for it.
    ready: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // A dataset named by the template, in the YAML spelling a CFN-driven integration
            // writes. `CreateDataset` takes a `@required` `source` and `schemaType`, and an
            // example of either AgentCore evaluation schema is a scenario, so each carries the
            // `scenario_id` that schema requires.
            case: "a named dataset: Ref is the dataset ARN",
            stack_name: "agentcore-dataset-stack",
            template: concat!(
                "Resources:\n",
                "  Dataset:\n",
                "    Type: AWS::BedrockAgentCore::Dataset\n",
                "    Properties:\n",
                "      DatasetName: stackDatasetOne\n",
                "      Description: deployed by a CloudFormation stack\n",
                "      SchemaType: AGENTCORE_EVALUATION_PREDEFINED_V1\n",
                "      Source:\n",
                "        InlineExamples:\n",
                "          Examples:\n",
                "            - scenario_id: firstScenario\n",
                "              turns:\n",
                "                - role: user\n",
                "                  content: what is the weather\n",
                "Outputs:\n",
                "  ResourceRef:\n",
                "    Value: !Ref Dataset\n",
                "  ResourceArn:\n",
                "    Value: !GetAtt Dataset.DatasetArn\n",
                "  ResourceId:\n",
                "    Value: !GetAtt Dataset.DatasetId\n",
                "  ResourceStatus:\n",
                "    Value: !GetAtt Dataset.Status\n",
            )
            .to_string(),
            readback: Readback::Dataset,
            arn: ("datasetArn", "ResourceArn"),
            identifier: ("datasetId", "ResourceId"),
            ready: ACTIVE,
        },
        Row {
            // A credential provider named by the template: every call on one takes that name,
            // and the identity the type publishes is the ARN nesting it under its token vault.
            case: "a named OAuth2 credential provider: Ref is the provider ARN",
            stack_name: "agentcore-oauth2-stack",
            template: concat!(
                "Resources:\n",
                "  Provider:\n",
                "    Type: AWS::BedrockAgentCore::OAuth2CredentialProvider\n",
                "    Properties:\n",
                "      Name: stackOauthProvider\n",
                "      CredentialProviderVendor: CustomOauth2\n",
                "      Oauth2ProviderConfigInput:\n",
                "        CustomOauth2ProviderConfig:\n",
                "          OauthDiscovery:\n",
                "            DiscoveryUrl: https://idp.example.com/.well-known/openid-configuration\n",
                "          ClientId: stack-client-id\n",
                "          ClientSecret: stack-client-secret\n",
                "Outputs:\n",
                "  ResourceRef:\n",
                "    Value: !Ref Provider\n",
                "  ResourceArn:\n",
                "    Value: !GetAtt Provider.CredentialProviderArn\n",
                "  ResourceId:\n",
                "    Value: !GetAtt Provider.Name\n",
                "  ResourceStatus:\n",
                "    Value: !GetAtt Provider.Status\n",
            )
            .to_string(),
            readback: Readback::Oauth2Provider,
            arn: ("credentialProviderArn", "ResourceArn"),
            identifier: ("name", "ResourceId"),
            ready: READY,
        },
        Row {
            // The same type UNNAMED, in the JSON spelling with long-form intrinsics:
            // CloudFormation creates it under the generated
            // `<stack>-<logical id>-<unique id>` name, which the name member's alphabet
            // (`^[a-zA-Z0-9\-_]+$`) admits, and the ARN it publishes carries that name.
            case: "an unnamed OAuth2 credential provider: Ref is still the provider ARN",
            stack_name: "agentcore-oauth2-unnamed",
            template: r#"{"Resources":{
                 "Provider":{"Type":"AWS::BedrockAgentCore::OAuth2CredentialProvider",
                   "Properties":{"CredentialProviderVendor":"GithubOauth2",
                     "Oauth2ProviderConfigInput":{"GithubOauth2ProviderConfig":{
                       "ClientId":"json-client-id","ClientSecret":"json-client-secret"}}}}},
               "Outputs":{
                 "ResourceRef":{"Value":{"Ref":"Provider"}},
                 "ResourceArn":{"Value":{"Fn::GetAtt":["Provider","CredentialProviderArn"]}},
                 "ResourceId":{"Value":{"Fn::GetAtt":["Provider","Name"]}},
                 "ResourceStatus":{"Value":{"Fn::GetAtt":["Provider","Status"]}}}}"#
                .to_string(),
            readback: Readback::Oauth2Provider,
            arn: ("credentialProviderArn", "ResourceArn"),
            identifier: ("name", "ResourceId"),
            ready: READY,
        },
        Row {
            // An endpoint of a runtime the same stack declares: its ARN nests it under that
            // runtime, so the one value publishes both labels its calls bind, and the `id` the
            // control plane mints for it is reported by the READ rather than by the create.
            case: "a runtime endpoint: Ref is the endpoint ARN and Id the minted id",
            stack_name: "agentcore-endpoint-stack",
            template: format!(
                "Resources:\n{}{}",
                agent_role("AgentRole", "stack-endpoint-runtime-role"),
                concat!(
                    "  Runtime:\n",
                    "    Type: AWS::BedrockAgentCore::Runtime\n",
                    "    Properties:\n",
                    "      AgentRuntimeName: stackEndpointRuntime\n",
                    "      RoleArn: !GetAtt AgentRole.Arn\n",
                    "      AgentRuntimeArtifact:\n",
                    "        ContainerConfiguration:\n",
                    "          ContainerUri: public.ecr.aws/stack-deployed/agent:1\n",
                    "      NetworkConfiguration:\n",
                    "        NetworkMode: PUBLIC\n",
                    "  Endpoint:\n",
                    "    Type: AWS::BedrockAgentCore::RuntimeEndpoint\n",
                    "    Properties:\n",
                    "      AgentRuntimeId: !GetAtt Runtime.AgentRuntimeId\n",
                    "      Name: stackEndpoint\n",
                    "      Description: the endpoint the runtime serves\n",
                    "Outputs:\n",
                    "  ResourceRef:\n",
                    "    Value: !Ref Endpoint\n",
                    "  ResourceArn:\n",
                    "    Value: !GetAtt Endpoint.AgentRuntimeEndpointArn\n",
                    "  ResourceId:\n",
                    "    Value: !GetAtt Endpoint.Id\n",
                    "  ResourceStatus:\n",
                    "    Value: !GetAtt Endpoint.Status\n",
                    "  RuntimeArn:\n",
                    "    Value: !GetAtt Endpoint.AgentRuntimeArn\n",
                )
            ),
            readback: Readback::RuntimeEndpoint,
            arn: ("agentRuntimeEndpointArn", "ResourceArn"),
            identifier: ("id", "ResourceId"),
            ready: READY,
        },
    ]
}

#[tokio::test]
async fn an_agentcore_estate_publishes_the_identity_the_control_plane_minted() {
    for row in rows() {
        let router = build_router();
        let case = row.case;
        let body = create_and_settle(&router, case, row.stack_name, &row.template).await;
        assert_create_complete(&router, case, row.stack_name, &body).await;

        let published_ref = published(case, &body, "ResourceRef");
        let published_arn = published(case, &body, row.arn.1);
        let published_id = published(case, &body, row.identifier.1);
        assert_eq!(
            published_ref, published_arn,
            "case {case:?}: this type's primary identifier is the ARN the control plane minted, \
             so `Ref` must answer it, got {published_ref:?} against {published_arn:?}"
        );

        // The control plane itself resolves what the stack published, and the values it reports
        // are the ones the outputs carry.
        let (status, reported) = match row.readback {
            Readback::Dataset => get_dataset(&router, last_segment(&published_ref)).await,
            Readback::Oauth2Provider => {
                get_oauth2_provider(&router, last_segment(&published_ref)).await
            }
            Readback::RuntimeEndpoint => {
                // The endpoint's ARN nests it under its runtime, so the runtime is the
                // segment before the one the endpoint is addressed under.
                let runtime = published_ref
                    .split(&format!("/{RUNTIME_ENDPOINT_SEGMENT}/"))
                    .next()
                    .map(last_segment)
                    .unwrap_or_else(|| panic!("case {case:?}: no runtime in {published_ref:?}"));
                get_runtime_endpoint(&router, runtime, last_segment(&published_ref)).await
            }
        };
        assert_eq!(
            status, 200,
            "case {case:?}: expected the control plane to resolve the identity the stack \
             published ({published_ref}), got {status} with {reported}"
        );
        assert_eq!(
            reported[row.arn.0].as_str(),
            Some(published_ref.as_str()),
            "case {case:?}: expected the resource's own {} to be what `Ref` published, got \
             {reported}",
            row.arn.0
        );
        assert_eq!(
            reported[row.identifier.0].as_str(),
            Some(published_id.as_str()),
            "case {case:?}: expected the {} the control plane reports to be what the type's \
             attribute published, got {reported}",
            row.identifier.0
        );
        assert_eq!(
            reported["status"].as_str(),
            Some(row.ready),
            "case {case:?}: expected a completed stack to have waited for the resource to be \
             ready, got {reported}"
        );
        assert_eq!(
            published(case, &body, "ResourceStatus"),
            row.ready,
            "case {case:?}: expected the published status to be the one the control plane \
             reports, got {body}"
        );

        if matches!(row.readback, Readback::Dataset) {
            // `ListDatasets` reports the same pair, which is what a client that deployed the
            // stack reads the dataset back by.
            let (status, listed) = agentcore(
                &router,
                "POST",
                "/datasets/list",
                Some(serde_json::json!({})),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected ListDatasets to be served, got {status} with {listed}"
            );
            let pairs: Vec<(String, String)> = listed["datasets"]
                .as_array()
                .map(|datasets| {
                    datasets
                        .iter()
                        .map(|dataset| {
                            (
                                dataset["datasetId"].as_str().unwrap_or_default().to_string(),
                                dataset["datasetArn"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                pairs,
                vec![(published_id.clone(), published_ref.clone())],
                "case {case:?}: expected the listing to report the pair the stack published, \
                 got {listed}"
            );
        }
    }
}

#[tokio::test]
async fn a_declared_consent_portal_estate_deploys_and_reads_back() {
    let case = "a consent portal over a gateway and a credential provider of the same stack";
    let stack_name = "agentcore-consent-portal-stack";
    let router = build_router();
    // The portal's `idpConfig.credentialProviderArn` is the provider's own identity, which is
    // what `Ref` publishes; its one source names the gateway by the identifier that type
    // publishes (`ConsentPortalSourceIdentifierType` admits the gateway id or its ARN). A
    // gateway's own `roleArn` is not resolved against IAM by that service, so it is stated.
    let template = format!(
        "Resources:\n{}{}",
        agent_role("PortalRole", "stack-consent-portal-role"),
        concat!(
            "  Gateway:\n",
            "    Type: AWS::BedrockAgentCore::Gateway\n",
            "    Properties:\n",
            "      Name: Stack-Consent-Gateway\n",
            "      RoleArn: arn:aws:iam::000000000000:role/GatewayRole\n",
            "      AuthorizerType: AWS_IAM\n",
            "  Oauth2Provider:\n",
            "    Type: AWS::BedrockAgentCore::OAuth2CredentialProvider\n",
            "    Properties:\n",
            "      Name: stackPortalProvider\n",
            "      CredentialProviderVendor: CustomOauth2\n",
            "      Oauth2ProviderConfigInput:\n",
            "        CustomOauth2ProviderConfig:\n",
            "          OauthDiscovery:\n",
            "            DiscoveryUrl: https://idp.example.com/.well-known/openid-configuration\n",
            "          ClientId: portal-client-id\n",
            "          ClientSecret: portal-client-secret\n",
            "  ConsentPortal:\n",
            "    Type: AWS::BedrockAgentCore::ConsentPortal\n",
            "    Properties:\n",
            "      Name: stack-consent-portal\n",
            "      ExecutionRoleArn: !GetAtt PortalRole.Arn\n",
            "      IdpConfig:\n",
            "        CredentialProviderArn: !Ref Oauth2Provider\n",
            "        Scopes:\n",
            "          - openid\n",
            "      Sources:\n",
            "        - Type: agentcore-gateway\n",
            "          Identifier: !Ref Gateway\n",
            "Outputs:\n",
            "  PortalRef:\n",
            "    Value: !Ref ConsentPortal\n",
            "  PortalArn:\n",
            "    Value: !GetAtt ConsentPortal.ConsentPortalArn\n",
            "  PortalId:\n",
            "    Value: !GetAtt ConsentPortal.ConsentPortalId\n",
            "  PortalStatus:\n",
            "    Value: !GetAtt ConsentPortal.Status\n",
            "  ProviderArn:\n",
            "    Value: !Ref Oauth2Provider\n",
        )
    );

    let body = create_and_settle(&router, case, stack_name, &template).await;
    assert_create_complete(&router, case, stack_name, &body).await;

    let portal_id = published(case, &body, "PortalId");
    assert_eq!(
        published(case, &body, "PortalRef"),
        published(case, &body, "PortalArn"),
        "case {case:?}: this type's primary identifier is the ARN the control plane minted, so \
         `Ref` must answer it, got {body}"
    );
    let (status, reported) = agentcore(
        &router,
        "POST",
        "/identities/GetConsentPortal",
        Some(serde_json::json!({"consentPortalIdentifier": portal_id})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to resolve the portal the stack published \
         ({portal_id}), got {status} with {reported}"
    );
    assert_eq!(
        reported["name"].as_str(),
        Some("stack-consent-portal"),
        "case {case:?}: expected the portal to carry the declared name, got {reported}"
    );
    assert_eq!(
        reported["status"].as_str(),
        Some(ACTIVE),
        "case {case:?}: expected a completed stack to have waited for the portal, got {reported}"
    );
    assert_eq!(
        reported["idpConfig"]["credentialProviderArn"].as_str(),
        Some(published(case, &body, "ProviderArn").as_str()),
        "case {case:?}: expected the portal to authenticate through the provider the same \
         stack created, got {reported}"
    );
    assert_eq!(
        reported["consentPortalArn"].as_str(),
        Some(published(case, &body, "PortalArn").as_str()),
        "case {case:?}: expected the published ARN to be the one the control plane minted, got \
         {reported}"
    );
}

#[tokio::test]
async fn a_declared_online_evaluation_config_deploys_and_reads_back() {
    // Two declarations of the one type, differing in whether they state the flag the create
    // REQUIRES and the resource type does not make the author state: the one that states none is
    // deployed with the evaluation not started, and the one that states it is deployed as it
    // asked. Both are the same rule — the create is sent the flag either way, so the
    // configuration is created rather than refused for a null member.
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "an online evaluation config stating no EnableOnCreate",
            "agentcore-online-evaluation-stack",
            "",
            "DISABLED",
        ),
        (
            "an online evaluation config that asks to be enabled on create",
            "agentcore-online-evaluation-enabled",
            "      EnableOnCreate: true\n",
            "ENABLED",
        ),
    ];
    for (case, stack_name, enable_on_create, execution_status) in rows {
        let case = *case;
        let stack_name = *stack_name;
        let router = build_router();
        // `CreateOnlineEvaluationConfig` takes a `@required` `rule`, `dataSourceConfig` and
        // `evaluationExecutionRoleArn`, and exactly one of `evaluators`/`insights`; the role is
        // resolved against this account's IAM before the configuration is stored, so the stack
        // creates it.
        let template = format!(
            "Resources:\n{}{}{}{}",
            agent_role("ExecRole", "stack-online-evaluation-role"),
            concat!(
                "  LogGroup:\n",
                "    Type: AWS::Logs::LogGroup\n",
                "    Properties:\n",
                "      LogGroupName: /aws/bedrock-agentcore/stack-traces\n",
                "  Config:\n",
                "    Type: AWS::BedrockAgentCore::OnlineEvaluationConfig\n",
                "    Properties:\n",
                "      OnlineEvaluationConfigName: stackEvaluationConfig\n",
                "      Rule:\n",
                "        SamplingConfig:\n",
                "          SamplingPercentage: 100\n",
                "      DataSourceConfig:\n",
                "        CloudWatchLogs:\n",
                "          LogGroupNames:\n",
                "            - !Ref LogGroup\n",
                "          ServiceNames:\n",
                "            - stackAgentService\n",
                "      Evaluators:\n",
                "        - EvaluatorId: Builtin.Helpfulness\n",
            ),
            enable_on_create,
            concat!(
                "      EvaluationExecutionRoleArn: !GetAtt ExecRole.Arn\n",
                "Outputs:\n",
                "  ConfigRef:\n",
                "    Value: !Ref Config\n",
                "  ConfigArn:\n",
                "    Value: !GetAtt Config.OnlineEvaluationConfigArn\n",
                "  ConfigId:\n",
                "    Value: !GetAtt Config.OnlineEvaluationConfigId\n",
                "  ConfigStatus:\n",
                "    Value: !GetAtt Config.Status\n",
                "  RoleArn:\n",
                "    Value: !GetAtt ExecRole.Arn\n",
            )
        );

        let body = create_and_settle(&router, case, stack_name, &template).await;
        assert_create_complete(&router, case, stack_name, &body).await;

        let config_id = published(case, &body, "ConfigId");
        let (status, reported) = agentcore(
            &router,
            "GET",
            &format!("/online-evaluation-configs/{config_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the control plane to resolve the configuration the stack \
             published ({config_id}), got {status} with {reported}"
        );
        assert_eq!(
            reported["executionStatus"].as_str(),
            Some(*execution_status),
            "case {case:?}: expected the evaluation the declaration asked for, got {reported}"
        );
        assert_eq!(
            reported["status"].as_str(),
            Some(ACTIVE),
            "case {case:?}: expected a completed stack to have waited for the configuration, \
             got {reported}"
        );
        assert_eq!(
            reported["onlineEvaluationConfigName"].as_str(),
            Some("stackEvaluationConfig"),
            "case {case:?}: expected the configuration to carry the declared name, got \
             {reported}"
        );
        assert_eq!(
            reported["evaluationExecutionRoleArn"].as_str(),
            Some(published(case, &body, "RoleArn").as_str()),
            "case {case:?}: expected the configuration to run as the role the stack created, \
             got {reported}"
        );
        assert_eq!(
            reported["onlineEvaluationConfigArn"].as_str(),
            Some(published(case, &body, "ConfigArn").as_str()),
            "case {case:?}: expected the published ARN to be the one the control plane minted, \
             got {reported}"
        );
        assert_eq!(
            published(case, &body, "ConfigRef"),
            published(case, &body, "ConfigArn"),
            "case {case:?}: this type's primary identifier is the ARN the control plane minted, \
             so `Ref` must answer it, got {body}"
        );

        // The account's own listing reports the configuration the stack created, under the pair
        // the stack published for it (`ListOnlineEvaluationConfigs` is bound `POST
        // /online-evaluation-configs`).
        let (status, listed) =
            agentcore(&router, "POST", "/online-evaluation-configs", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListOnlineEvaluationConfigs to be served, got {status} \
             with {listed}"
        );
        let summaries = listed["onlineEvaluationConfigs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            summaries
                .iter()
                .map(|summary| (
                    summary["onlineEvaluationConfigId"].as_str(),
                    summary["onlineEvaluationConfigArn"].as_str(),
                    summary["status"].as_str(),
                    summary["executionStatus"].as_str(),
                ))
                .collect::<Vec<_>>(),
            vec![(
                Some(config_id.as_str()),
                Some(published(case, &body, "ConfigArn").as_str()),
                Some(ACTIVE),
                Some(*execution_status),
            )],
            "case {case:?}: expected the listing to report the configuration the stack \
             published, got {listed}"
        );
    }
}

#[tokio::test]
async fn every_output_a_gateway_rate_limit_estate_declares_carries_its_value() {
    let case = "a gateway, its rate limit, its rule and a policy on it";
    let stack_name = "agentcore-gateway-rules-stack";
    let router = build_router();
    // A rate limit's `dimensionKeys` and `entries` are `@required`, and a dimension key is one
    // of the names that member's own pattern admits (`targetName` among them); a rule's
    // `priority` and `actions` are `@required`. The policy is a DOCUMENT on the gateway, which
    // the declaration addresses by that gateway's ARN.
    let template = concat!(
        "Resources:\n",
        "  Gateway:\n",
        "    Type: AWS::BedrockAgentCore::Gateway\n",
        "    Properties:\n",
        "      Name: Stack-Limited-Gateway\n",
        "      RoleArn: arn:aws:iam::000000000000:role/GatewayRole\n",
        "      AuthorizerType: AWS_IAM\n",
        "  Target:\n",
        "    Type: AWS::BedrockAgentCore::GatewayTarget\n",
        "    Properties:\n",
        "      GatewayIdentifier: !Ref Gateway\n",
        "      Name: stackLimitedTarget\n",
        "      TargetConfiguration:\n",
        "        Mcp:\n",
        "          OpenApiSchema:\n",
        "            InlinePayload: '{\"openapi\":\"3.0.0\"}'\n",
        "      CredentialProviderConfigurations:\n",
        "        - CredentialProviderType: GATEWAY_IAM_ROLE\n",
        "  RateLimit:\n",
        "    Type: AWS::BedrockAgentCore::GatewayRateLimit\n",
        "    Properties:\n",
        "      GatewayIdentifier: !Ref Gateway\n",
        "      Description: the limit the gateway applies\n",
        "      DimensionKeys:\n",
        "        - targetName\n",
        "      Entries:\n",
        "        - Dimensions:\n",
        "            targetName: stackLimitedTarget\n",
        "          Requests:\n",
        "            - Rate: 10\n",
        "              Period: second\n",
        "  Rule:\n",
        "    Type: AWS::BedrockAgentCore::GatewayRule\n",
        "    Properties:\n",
        "      GatewayIdentifier: !Ref Gateway\n",
        "      Priority: 10\n",
        "      Description: the rule the gateway evaluates\n",
        "      Actions:\n",
        "        - RouteToTarget:\n",
        "            StaticRoute:\n",
        "              TargetName: stackLimitedTarget\n",
        "  Policy:\n",
        "    Type: AWS::BedrockAgentCore::ResourcePolicy\n",
        "    Properties:\n",
        "      ResourceArn: !GetAtt Gateway.GatewayArn\n",
        // `PutResourcePolicy` takes a document whose statement block names the resource the
        // policy is attached to, so its one `Resource` is that gateway's ARN — written with
        // `Fn::Sub`, which is an `Fn::GetAtt` by another spelling.
        "      Policy: !Sub '{\"Version\":\"2012-10-17\",\"Statement\":[{\"Effect\":\"Allow\",\"Principal\":{\"AWS\":\"arn:aws:iam::000000000000:root\"},\"Action\":\"bedrock-agentcore:InvokeGateway\",\"Resource\":\"${Gateway.GatewayArn}\"}]}'\n",
        "Outputs:\n",
        "  RateLimitRef:\n",
        "    Value: !Ref RateLimit\n",
        "  RateLimitId:\n",
        "    Value: !GetAtt RateLimit.RateLimitId\n",
        "  RateLimitStatus:\n",
        "    Value: !GetAtt RateLimit.Status\n",
        "  RuleRef:\n",
        "    Value: !Ref Rule\n",
        "  RuleId:\n",
        "    Value: !GetAtt Rule.RuleId\n",
        "  RuleGatewayArn:\n",
        "    Value: !GetAtt Rule.GatewayArn\n",
        "  RuleStatus:\n",
        "    Value: !GetAtt Rule.Status\n",
        "  PolicyRef:\n",
        "    Value: !Ref Policy\n",
        "  GatewayArn:\n",
        "    Value: !GetAtt Gateway.GatewayArn\n",
    );

    let body = create_and_settle(&router, case, stack_name, template).await;
    assert_create_complete(&router, case, stack_name, &body).await;

    // Every declared output is reported as a COMPLETE pair: a client reads an output by its key
    // and takes the value, so a key reported with no value is an identifier the stack withheld.
    let keys = output_keys(&body);
    let values = outputs_of(&body);
    assert_eq!(
        keys.len(),
        9,
        "case {case:?}: expected every declared output to be reported, got {keys:?}"
    );
    for key in &keys {
        assert!(
            values.contains_key(key),
            "case {case:?}: output {key:?} must carry its resolved value, got {body}"
        );
    }

    let gateway_arn = published(case, &body, "GatewayArn");
    assert_eq!(
        published(case, &body, "PolicyRef"),
        gateway_arn,
        "case {case:?}: a resource policy is addressed by the ARN it is attached to, so `Ref` \
         must answer it, got {body}"
    );
    assert_eq!(
        published(case, &body, "RuleGatewayArn"),
        gateway_arn,
        "case {case:?}: expected the rule to publish the ARN of the gateway it governs, got \
         {body}"
    );

    // The limit and the rule the stack published are the ones the control plane holds, in the
    // status the stack published for them.
    let gateway_id = last_segment(&gateway_arn).to_string();
    let rate_limit_id = published(case, &body, "RateLimitId");
    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/gateways/{gateway_id}/rate-limits/{rate_limit_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to resolve the rate limit the stack \
         published ({rate_limit_id}), got {status} with {reported}"
    );
    assert_eq!(
        reported["status"].as_str(),
        Some(published(case, &body, "RateLimitStatus").as_str()),
        "case {case:?}: expected the published status to be the one the control plane reports, \
         got {reported}"
    );

    let rule_id = published(case, &body, "RuleId");
    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/gateways/{gateway_id}/rules/{rule_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to resolve the rule the stack published \
         ({rule_id}), got {status} with {reported}"
    );
    assert_eq!(
        reported["status"].as_str(),
        Some(published(case, &body, "RuleStatus").as_str()),
        "case {case:?}: expected the published status to be the one the control plane reports, \
         got {reported}"
    );

    // The policy the stack put on the gateway is the document that service reports for it.
    let (status, reported) = agentcore(
        &router,
        "GET",
        // The policy's own calls bind the ARN as ONE path segment, so every byte a URI does
        // not convey literally is escaped, the `/` of the ARN's resource path among them.
        &format!("/resourcepolicy/{}", form_encode(&gateway_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the control plane to resolve the policy the stack put on \
         {gateway_arn}, got {status} with {reported}"
    );
    assert_eq!(
        reported["policy"].as_str().map(|policy| policy.contains(&gateway_arn)),
        Some(true),
        "case {case:?}: expected the document the declaration states, naming the gateway it is \
         attached to, got {reported}"
    );

    // ...and deleting the stack deletes what it created: the document on the gateway is a
    // resource whose read goes on answering for the gateway it was attached to, so a deletion
    // that waited for THAT read to stop answering would never rest.
    let settled = delete_and_settle(&router, case, stack_name).await;
    assert!(
        settled.is_empty()
            || opt_element(&settled, "StackStatus").as_deref() == Some("DELETE_COMPLETE"),
        "case {case:?}: expected the deletion to complete, got {settled}"
    );
    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/gateways/{gateway_id}/rate-limits/{rate_limit_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the control plane to hold no rate limit once the stack that \
         created it is deleted, got {status} with {reported}"
    );
    let (status, reported) = agentcore(
        &router,
        "GET",
        &format!("/resourcepolicy/{}", form_encode(&gateway_arn)),
        None,
    )
    .await;
    assert_eq!(
        reported["policy"].as_str(),
        None,
        "case {case:?}: expected the document to be gone with the stack, got {status} with \
         {reported}"
    );
}
