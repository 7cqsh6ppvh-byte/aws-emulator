// SPDX-License-Identifier: CC0-1.0

//! What the refreshed upstream model added, end to end over HTTP.
//!
//! The rule, one level above any one member: a member the model declares on a CREATE and on
//! the READS of the same resource is STORED by the create and reported by every read of it,
//! as the request supplied it — and reported as absent when the request supplied none. A
//! member the model declares optional is optional end to end: a request that omits it is
//! accepted and the resource it creates carries none, rather than one this service invented.
//!
//! The rows differ along what the rule generalises over: the resource family (agent
//! runtime, gateway, policy engine, dataset), whether the request supplied the member or
//! omitted it, and the kind of member (a scalar ARN, a structure, a list, and a map of
//! structures keyed by a name the caller chose).
//!
//! Two consequences of the same refresh are pinned beside it:
//!
//! * every timestamp of these responses targets `DateTimestamp`, which the model marks
//!   `@timestampFormat("date-time")`, so each one is an RFC 3339 STRING on this service's
//!   `restJson1` wire and never the protocol's default epoch number
//!   (`smithy_query(query="shape",shape="DateTimestamp")`);
//! * a guardrail provider registered on a policy engine is called at the URL the request
//!   named, or at the provider's own default when the request named none — and a provider
//!   the service publishes no default for is refused when the request names no URL
//!   (`smithy_query(query="doc",shape="CreatePolicyInformationProviderConfiguration",
//!   member="url")`).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the rows sign for, and the account the emulator mints ARNs under.
const REGION: &str = "us-east-1";

/// `CheckPoint`'s default provider URL, which the model states for it:
/// "`https://api.lakera.ai`, which is also the default".
const CHECK_POINT_DEFAULT_URL: &str = "https://api.lakera.ai";

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "bedrock-agentcore-control.amazonaws.com")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
                 aws4_request, SignedHeaders=host, Signature=deadbeef"
            ),
        );
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error code `restJson1` puts in `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .and_then(|value| value.rsplit('#').next())
        .unwrap_or_default()
        .to_string()
}

/// A container artifact whose URI satisfies `RuntimeContainerUri`'s ECR pattern.
fn container_artifact(tag: &str) -> Value {
    json!({"containerConfiguration": {
        "containerUri": format!("public.ecr.aws/agentcore/demo:{tag}")
    }})
}

/// A workload-identity template ARN inside `WorkloadIdentityTemplateArn`'s pattern.
fn template_arn(name: &str) -> String {
    format!("arn:aws:iam::000000000000:workload-identity-template/{name}")
}

/// RULE: a member the refreshed model added to a create and to the reads of the same
/// resource round-trips through them — reported as supplied, and absent when none was
/// supplied.
#[tokio::test]
async fn a_member_the_create_stores_round_trips_through_the_read() {
    let router = router();

    // (case, the members the create carries beyond the required ones, the members the read
    //  must report with that value — an absent member is asserted as JSON null)
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "a runtime carrying every configuration member the refresh added",
            json!({
                "workloadIdentityTemplateArn": template_arn("RuntimeTemplate"),
                "hooksConfiguration": {"build": {"warmup": {
                    "action": {"httpPost": {"path": "/warmup", "port": 8080}}
                }}},
                "allowedPorts": [{"portRange": {"from": 9000, "to": 9001}}],
                "cpuConfigurations": [{"architecture": "ARM64"}],
                "resourceConfigurations": [{"minimumMemoryInMiB": 2048}],
            }),
            json!({
                "workloadIdentityTemplateArn": template_arn("RuntimeTemplate"),
                "hooksConfiguration": {"build": {"warmup": {
                    "action": {"httpPost": {"path": "/warmup", "port": 8080}}
                }}},
                "allowedPorts": [{"portRange": {"from": 9000, "to": 9001}}],
                "cpuConfigurations": [{"architecture": "ARM64"}],
                "resourceConfigurations": [{"minimumMemoryInMiB": 2048}],
                // Nothing of this service quarantines a runtime, so a runtime it drives
                // reports no quarantine status at all.
                "quarantineStatus": null,
            }),
        ),
        (
            "a runtime carrying none of them",
            json!({}),
            json!({
                "workloadIdentityTemplateArn": null,
                "hooksConfiguration": null,
                "allowedPorts": null,
                "cpuConfigurations": null,
                "resourceConfigurations": null,
                "quarantineStatus": null,
            }),
        ),
    ];

    for (index, (case, extra, expected)) in rows.into_iter().enumerate() {
        let mut create = json!({
            "agentRuntimeName": format!("refreshed{index}"),
            "agentRuntimeArtifact": container_artifact("refreshed"),
            "roleArn": "arn:aws:iam::000000000000:role/RefreshedAgentRole",
        });
        for (member, value) in extra.as_object().expect("the extra members are an object") {
            create[member] = value.clone();
        }
        let (status, created) = send(&router, "PUT", "/runtimes/", Some(&create)).await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreateAgentRuntime, got {status} ({created})"
        );
        // The create's own response carries the template the request named, so the caller
        // never has to read the runtime back to learn it.
        assert_eq!(
            created["workloadIdentityTemplateArn"],
            expected["workloadIdentityTemplateArn"],
            "case {case:?}: the create reports the template it stored, got {created}"
        );
        let runtime_id = created["agentRuntimeId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reported no agentRuntimeId"))
            .to_string();

        let (status, read) =
            send(&router, "GET", &format!("/runtimes/{runtime_id}/"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetAgentRuntime, got {status} ({read})"
        );
        for (member, value) in expected.as_object().expect("the expected members are an object") {
            assert_eq!(
                &read[member], value,
                "case {case:?}: expected {member} to read back as {value}, got {}",
                read[member]
            );
        }
    }
}

/// RULE: the same round trip for a gateway, whose refresh added a STRUCTURE member
/// (`domainOverride`) beside the scalar one, and which a listing reports as well.
#[tokio::test]
async fn a_gateway_reports_the_domain_override_and_template_it_was_created_with() {
    let router = router();

    // (case, the members the create carries, what every read must report)
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "a gateway carrying both members the refresh added",
            json!({
                "domainOverride": {
                    "default": "gateway.example.test",
                    "alternateDomains": ["alt.example.test"],
                },
                "workloadIdentityTemplateArn": template_arn("GatewayTemplate"),
            }),
            json!({
                "domainOverride": {
                    "default": "gateway.example.test",
                    "alternateDomains": ["alt.example.test"],
                },
                "workloadIdentityTemplateArn": template_arn("GatewayTemplate"),
            }),
        ),
        (
            "a gateway carrying neither",
            json!({}),
            json!({"domainOverride": null, "workloadIdentityTemplateArn": null}),
        ),
    ];

    for (index, (case, extra, expected)) in rows.into_iter().enumerate() {
        let mut create = json!({
            "name": format!("refreshedgw{index}"),
            "roleArn": "arn:aws:iam::000000000000:role/GatewayRole",
            "authorizerType": "CUSTOM_JWT",
            "authorizerConfiguration": {"customJWTAuthorizer": {
                "discoveryUrl": "https://idp.example.test/.well-known/openid-configuration",
                "allowedClients": ["client-1"],
            }},
        });
        for (member, value) in extra.as_object().expect("the extra members are an object") {
            create[member] = value.clone();
        }
        let (status, created) = send(&router, "POST", "/gateways/", Some(&create)).await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreateGateway, got {status} ({created})"
        );
        let gateway_id = created["gatewayId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reported no gatewayId"))
            .to_string();

        let (status, read) =
            send(&router, "GET", &format!("/gateways/{gateway_id}/"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetGateway, got {status} ({read})"
        );
        for (member, value) in expected.as_object().expect("the expected members are an object") {
            assert_eq!(
                (&created[member], &read[member]),
                (value, value),
                "case {case:?}: the create and the read must both report {member} as {value}, \
                 got {} and {}",
                created[member],
                read[member]
            );
        }

        // A listing reports the gateway's template too: `GatewaySummary` declares it, so a
        // caller that lists gateways sees the same value a read of one reports.
        let (status, listed) = send(&router, "GET", "/gateways/", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListGateways, got {status} ({listed})"
        );
        let summary = listed["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["gatewayId"].as_str() == Some(gateway_id.as_str()))
            })
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            summary["workloadIdentityTemplateArn"], expected["workloadIdentityTemplateArn"],
            "case {case:?}: the listing reports the gateway's template, got {summary}"
        );
    }
}

/// RULE: `UpdateGateway` carries the whole configuration, so the two members the refresh
/// added are APPLIED by it — a later read reports what the update supplied, and reports
/// none when the update omitted them.
#[tokio::test]
async fn an_update_applies_the_domain_override_and_template_it_carries() {
    let router = router();

    let create = json!({
        "name": "updatedgw",
        "roleArn": "arn:aws:iam::000000000000:role/GatewayRole",
        "authorizerType": "CUSTOM_JWT",
        "authorizerConfiguration": {"customJWTAuthorizer": {
            "discoveryUrl": "https://idp.example.test/.well-known/openid-configuration",
            "allowedClients": ["client-1"],
        }},
        "domainOverride": {"default": "created.example.test"},
        "workloadIdentityTemplateArn": template_arn("CreatedTemplate"),
    });
    let (status, created) = send(&router, "POST", "/gateways/", Some(&create)).await;
    assert_eq!(
        status, 202,
        "setup: expected HTTP 202 from CreateGateway, got {status} ({created})"
    );
    let gateway_id = created["gatewayId"]
        .as_str()
        .expect("the create reported a gatewayId")
        .to_string();

    // "An updated gateway is not ready again at once": an update is refused while the
    // clock still owes the create its READY status, so the suite LOOKS AGAIN until that
    // status holds rather than waiting a fixed time.
    poll_until_gateway_ready(&router, &gateway_id).await;
    // (case, the members the update carries beyond the required ones, what the read reports)
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "an update that replaces both",
            json!({
                "domainOverride": {
                    "default": "updated.example.test",
                    "alternateDomains": ["second.example.test"],
                },
                "workloadIdentityTemplateArn": template_arn("UpdatedTemplate"),
            }),
            json!({
                "domainOverride": {
                    "default": "updated.example.test",
                    "alternateDomains": ["second.example.test"],
                },
                "workloadIdentityTemplateArn": template_arn("UpdatedTemplate"),
            }),
        ),
        (
            // "Every mutable member of the gateway is replaced by what this request
            // carries": an update that omits one clears it, because the request is the
            // whole configuration and not a patch of it.
            "an update that omits both",
            json!({}),
            json!({"domainOverride": null, "workloadIdentityTemplateArn": null}),
        ),
    ];

    for (case, extra, expected) in rows {
        let mut update = json!({
            "name": "updatedgw",
            "roleArn": "arn:aws:iam::000000000000:role/GatewayRole",
            "authorizerType": "CUSTOM_JWT",
            "authorizerConfiguration": {"customJWTAuthorizer": {
                "discoveryUrl": "https://idp.example.test/.well-known/openid-configuration",
                "allowedClients": ["client-1"],
            }},
        });
        for (member, value) in extra.as_object().expect("the extra members are an object") {
            update[member] = value.clone();
        }
        let (status, updated) = send(
            &router,
            "PUT",
            &format!("/gateways/{gateway_id}/"),
            Some(&update),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from UpdateGateway, got {status} ({updated})"
        );
        let (status, read) =
            send(&router, "GET", &format!("/gateways/{gateway_id}/"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetGateway, got {status} ({read})"
        );
        for (member, value) in expected.as_object().expect("the expected members are an object") {
            assert_eq!(
                (&updated[member], &read[member]),
                (value, value),
                "case {case:?}: the update and the read must both report {member} as {value}, \
                 got {} and {}",
                updated[member],
                read[member]
            );
        }
        // The next row updates the same gateway, which the clock owes READY again first.
        poll_until_gateway_ready(&router, &gateway_id).await;
    }
}

/// How long a poll waits for a clock-owed transition before it gives up, and how long it
/// waits between two looks. Generous: the loop waits for the CONDITION, so it finishes as
/// soon as the transition is due and nothing here depends on how fast the host runs.
const SETTLE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// Read the gateway until it reports `READY` — the transition the clock owes a create or an
/// update — or fail once the generous deadline passes.
async fn poll_until_gateway_ready(router: &MultiServiceRouter, gateway_id: &str) {
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) = send(router, "GET", &format!("/gateways/{gateway_id}/"), None).await;
        if status == 200 && read["status"] == json!("READY") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the gateway never reached READY, last answer {status} ({read})"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: every `DateTimestamp` member of this service goes onto the `restJson1` wire as an
/// RFC 3339 string, never as the protocol's default epoch number.
#[tokio::test]
async fn every_date_timestamp_member_is_a_string_on_the_wire() {
    let router = router();

    let (status, runtime) = send(
        &router,
        "PUT",
        "/runtimes/",
        Some(&json!({
            "agentRuntimeName": "wireform",
            "agentRuntimeArtifact": container_artifact("wire"),
            "roleArn": "arn:aws:iam::000000000000:role/WireFormRole",
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: expected HTTP 202 from CreateAgentRuntime, got {status} ({runtime})"
    );
    let runtime_id = runtime["agentRuntimeId"]
        .as_str()
        .expect("the create reported an agentRuntimeId")
        .to_string();
    let (_, runtime_read) = send(&router, "GET", &format!("/runtimes/{runtime_id}/"), None).await;

    let (status, gateway) = send(
        &router,
        "POST",
        "/gateways/",
        Some(&json!({
            "name": "wireformgw",
            "roleArn": "arn:aws:iam::000000000000:role/WireFormGatewayRole",
            "authorizerType": "CUSTOM_JWT",
            "authorizerConfiguration": {"customJWTAuthorizer": {
                "discoveryUrl": "https://idp.example.test/.well-known/openid-configuration",
                "allowedClients": ["client-1"],
            }},
        })),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: expected HTTP 202 from CreateGateway, got {status} ({gateway})"
    );
    let gateway_id = gateway["gatewayId"]
        .as_str()
        .expect("the create reported a gatewayId")
        .to_string();
    let (_, gateway_read) = send(&router, "GET", &format!("/gateways/{gateway_id}/"), None).await;
    let (_, gateways) = send(&router, "GET", "/gateways/", None).await;

    let (status, engine) = send(
        &router,
        "POST",
        "/policy-engines",
        Some(&json!({"name": "WireFormEngine"})),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: expected HTTP 202 from CreatePolicyEngine, got {status} ({engine})"
    );
    let engine_id = engine["policyEngineId"]
        .as_str()
        .expect("the create reported a policyEngineId")
        .to_string();
    let (_, engine_read) =
        send(&router, "GET", &format!("/policy-engines/{engine_id}"), None).await;
    let (_, engines) = send(&router, "GET", "/policy-engines", None).await;

    // (case, the member, the value it was read at)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("CreateAgentRuntime", "createdAt", runtime["createdAt"].clone()),
        (
            "GetAgentRuntime createdAt",
            "createdAt",
            runtime_read["createdAt"].clone(),
        ),
        (
            "GetAgentRuntime lastUpdatedAt",
            "lastUpdatedAt",
            runtime_read["lastUpdatedAt"].clone(),
        ),
        ("CreateGateway", "createdAt", gateway["createdAt"].clone()),
        ("GetGateway", "updatedAt", gateway_read["updatedAt"].clone()),
        (
            "ListGateways row",
            "createdAt",
            gateways["items"][0]["createdAt"].clone(),
        ),
        ("CreatePolicyEngine", "createdAt", engine["createdAt"].clone()),
        (
            "GetPolicyEngine",
            "updatedAt",
            engine_read["updatedAt"].clone(),
        ),
        (
            "ListPolicyEngines row",
            "createdAt",
            engines["policyEngines"][0]["createdAt"].clone(),
        ),
    ];

    for (case, member, value) in rows {
        let rendered = value.as_str().unwrap_or_default();
        assert!(
            value.is_string() && rendered.contains('T') && rendered.ends_with('Z'),
            "case {case:?}: {member} must be an RFC 3339 string, got {value}"
        );
    }
}

/// One row of the guardrail-provider table: the providers a create registers, and the URL
/// each of them must be registered at.
type ProviderRow = (&'static str, Value, Vec<(&'static str, &'static str)>);

/// RULE: a guardrail provider is registered at the URL the request named, or at the
/// provider's own documented default when the request named none; a provider with no
/// default and no URL names an endpoint the engine could never call and is refused.
#[tokio::test]
async fn a_guardrail_provider_is_registered_at_the_url_it_will_be_called_at() {
    let router = router();

    let api_key = json!({"apiKey": {
        "arn": "arn:aws:bedrock-agentcore:us-east-1:000000000000:token-vault/default/\
                apikeycredentialprovider/guardrails"
    }});

    // (case, the provider map the create carries, the URL each provider must report)
    let rows: Vec<ProviderRow> = vec![
        (
            "a provider with a documented default URL and none in the request",
            json!({"CheckPoint": {"credentialProvider": api_key}}),
            vec![("CheckPoint", CHECK_POINT_DEFAULT_URL)],
        ),
        (
            "a provider whose request names a URL of its own",
            json!({"CheckPoint": {
                "credentialProvider": api_key,
                "url": "https://eu.api.lakera.ai",
            }}),
            vec![("CheckPoint", "https://eu.api.lakera.ai")],
        ),
        (
            "a provider with no default, named with its own URL",
            json!({"Netskope": {
                "credentialProvider": api_key,
                "url": "https://tenant.goskope.com/api/v2",
            }}),
            vec![("Netskope", "https://tenant.goskope.com/api/v2")],
        ),
        (
            "two providers at once",
            json!({
                "CheckPoint": {"credentialProvider": api_key},
                "Zscaler": {"credentialProvider": api_key},
            }),
            vec![
                ("CheckPoint", CHECK_POINT_DEFAULT_URL),
                ("Zscaler", "https://api.zseclipse.net"),
            ],
        ),
    ];

    for (index, (case, providers, expected)) in rows.into_iter().enumerate() {
        let (status, created) = send(
            &router,
            "POST",
            "/policy-engines",
            Some(&json!({
                "name": format!("GuardrailEngine{index}"),
                "policyInformationProviderConfiguration": providers,
            })),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreatePolicyEngine, got {status} ({created})"
        );
        let engine_id = created["policyEngineId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reported no policyEngineId"))
            .to_string();
        let (status, read) =
            send(&router, "GET", &format!("/policy-engines/{engine_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetPolicyEngine, got {status} ({read})"
        );
        for (provider, url) in expected {
            let registered = &read["policyInformationProviderConfiguration"][provider];
            assert_eq!(
                registered["url"],
                json!(url),
                "case {case:?}: provider {provider} must be registered at {url}, got {registered}"
            );
            assert_eq!(
                registered["credentialProvider"], api_key,
                "case {case:?}: provider {provider} keeps the credential provider the request \
                 named, got {registered}"
            );
        }
    }

    // A provider the service publishes no default URL for, named without one: "Netskope and
    // Rubrik have no default URL, so you must specify it".
    for (case, provider) in [("Netskope", "Netskope"), ("Rubrik", "Rubrik")] {
        let (status, refused) = send(
            &router,
            "POST",
            "/policy-engines",
            Some(&json!({
                "name": format!("NoUrl{provider}"),
                "policyInformationProviderConfiguration": {
                    provider: {"credentialProvider": api_key}
                },
            })),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: a provider with no default URL and none in the request is refused, \
             got {status} ({refused})"
        );
    }
}

/// RULE: a member the model leaves optional is optional end to end — a `CreateDataset` that
/// names neither a source of initial examples nor a schema type is accepted, and the
/// dataset it creates holds no example and reports no schema type.
#[tokio::test]
async fn a_dataset_created_without_a_source_or_a_schema_type_holds_no_examples() {
    let router = router();

    // (case, the create body, the exampleCount the read reports, the schemaType it reports)
    let rows: Vec<(&str, Value, Value, Value)> = vec![
        (
            "neither a source nor a schema type",
            json!({"datasetName": "BareDataset"}),
            json!(0),
            Value::Null,
        ),
        (
            "a schema type and no source",
            json!({
                "datasetName": "SchemaOnlyDataset",
                "schemaType": "AGENTCORE_EVALUATION_PREDEFINED_V1",
            }),
            json!(0),
            json!("AGENTCORE_EVALUATION_PREDEFINED_V1"),
        ),
        (
            "a source and no schema type",
            json!({
                "datasetName": "SourceOnlyDataset",
                "source": {"inlineExamples": {"examples": [
                    {"scenario_id": "s1", "input": "hello"},
                ]}},
            }),
            json!(1),
            Value::Null,
        ),
    ];

    for (case, create, example_count, schema_type) in rows {
        let (status, created) = send(&router, "POST", "/datasets", Some(&create)).await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreateDataset, got {status} ({created})"
        );
        let dataset_id = created["datasetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reported no datasetId"))
            .to_string();
        let (status, read) =
            send(&router, "GET", &format!("/datasets/{dataset_id}"), None).await;
        assert_eq!(
            (
                status,
                read["exampleCount"].clone(),
                read["schemaType"].clone()
            ),
            (200, example_count.clone(), schema_type.clone()),
            "case {case:?}: expected exampleCount {example_count} and schemaType \
             {schema_type}, got {status} ({read})"
        );
        // The per-field counts are counted off the examples the dataset holds, so they
        // describe the same set `exampleCount` totals.
        let by_field = read["exampleCountByField"].clone();
        assert_eq!(
            by_field["input"], example_count,
            "case {case:?}: the per-field counts describe the examples the dataset holds, got \
             {by_field}"
        );
    }
}
