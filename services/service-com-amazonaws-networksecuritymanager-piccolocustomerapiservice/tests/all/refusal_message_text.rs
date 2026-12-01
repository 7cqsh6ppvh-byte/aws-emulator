// SPDX-License-Identifier: CC0-1.0

//! The TEXT of this service's refusals, asserted as literal sentences.
//!
//! RULES under test:
//!
//! 1. The `message` a `ResourceNotFoundException` states is a property of the ENTITY whose
//!    identifier was resolved, not one sentence for the whole service: a deployment
//!    identifier that names nothing is refused with the generic resource sentence, which
//!    interpolates nothing — neither the deployment id nor the identifier the caller sent
//!    appears in it — while the other entities name their `ServiceResourceType` and the id
//!    the identifier carries. The shape's optional `resourceId` / `resourceType` members
//!    carry the id and the type in every case ("the ID of the resource that could not be
//!    found", "the type of the resource that could not be found").
//! 2. The `message` a stale `updateToken` is refused with is ONE sentence for every entity
//!    and every superseded token — the error class's concurrent-modification wording,
//!    which states neither the resource nor either token.
//!
//! Both sentences are spelled as literals below rather than read from the crate's
//! constants, so a change to a constant cannot carry these assertions with it.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so what is asserted is what a client sees.

use std::sync::Arc;

use service_com_amazonaws_networksecuritymanager_piccolocustomerapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The generic resource sentence the deployment entity's miss states: entirely fixed text.
const GENERIC_NOT_FOUND_MESSAGE: &str = "The requested resource was not found.";

/// The sentence a write carrying a token the addressed resource has moved past is refused
/// with: entirely fixed text for the error class.
const STALE_TOKEN_MESSAGE: &str = "Invalid update token - entity was modified by another process";

/// One reply, reduced to what a caller branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// The restJson1 error code (`x-amzn-errortype`), absent on success.
    error_code: Option<String>,
    json: serde_json::Value,
}

impl Reply {
    /// The modelled error code, with any shape-id or version decoration the protocol
    /// allows around it stripped.
    fn code(&self) -> Option<String> {
        self.error_code.as_deref().map(|code| {
            code.split(['#', ':'])
                .next_back()
                .unwrap_or(code)
                .to_string()
        })
    }

    /// The refusal's `message` member.
    fn message(&self) -> Option<String> {
        self.json["message"].as_str().map(str::to_string)
    }

    fn string_at(&self, member: &str) -> String {
        self.json[member]
            .as_str()
            .unwrap_or_else(|| panic!("{member} is required, got {:?}", self.json))
            .to_string()
    }
}

/// The emulator under test: this one service mounted on the production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The wire behaviour under test is the operations', not SigV4's.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<serde_json::Value>) -> Reply {
        let payload = match &body {
            Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serialize body")),
            None => bytes::Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", "network-security-manager.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            // The credential scope is what routes the request to this service and names
            // the region its ARNs carry.
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/us-east-1/\
                 network-security-manager/aws4_request, SignedHeaders=host, Signature=0",
            )
            .body(payload)
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let raw = response.into_body();
        let json = if raw.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null)
        };
        Reply {
            status,
            error_code,
            json,
        }
    }

    /// Read one entity by `identifier`, percent-encoded the way a client's URI builder
    /// carries an ARN in a non-greedy `@httpLabel`.
    async fn read(&self, collection: &str, identifier: &str) -> Reply {
        self.call("GET", &format!("/{collection}/{}", label(identifier)), None)
            .await
    }

    /// A published SHIELD_ADVANCED policy — the firewall type whose policies carry no
    /// template or rule associations, so one create is all the setup a reference needs.
    async fn create_policy(&self, name: &str) -> Reply {
        let reply = self
            .call(
                "POST",
                "/policies",
                Some(serde_json::json!({
                    "policyName": name,
                    "priority": 1,
                    "firewallType": "SHIELD_ADVANCED",
                    "policyConfiguration": {
                        "remediationEnabled": true,
                        "resourcesCleanUp": true,
                    },
                })),
            )
            .await;
        assert_eq!(
            reply.status, 201,
            "setup: creating the policy {name:?} expected 201, got {} {:?}",
            reply.status, reply.json
        );
        reply
    }

    /// A published INSPECTION rule.
    async fn create_rule(&self, name: &str) -> Reply {
        let reply = self
            .call(
                "POST",
                "/rules",
                Some(serde_json::json!({
                    "ruleName": name,
                    "firewallType": "WAF",
                    "ruleType": "INSPECTION",
                    "isPublished": true,
                    "configuration": {"Name": name, "Capacity": 1},
                })),
            )
            .await;
        assert_eq!(
            reply.status, 201,
            "setup: creating the rule {name:?} expected 201, got {} {:?}",
            reply.status, reply.json
        );
        reply
    }
}

/// An identifier as a non-greedy `@httpLabel` carries it: both ARN separators are escaped,
/// exactly as an AWS SDK sends them.
fn label(identifier: &str) -> String {
    identifier.replace(':', "%3A").replace('/', "%2F")
}

/// An ARN of one of this service's resource types, built from the same helper the handlers
/// mint ARNs with rather than from a hardcoded literal.
fn resource_arn(resource_type: &str, id: &str) -> String {
    engine::emulator_arn(
        "network-security-manager",
        "us-east-1",
        &format!("{resource_type}/{id}"),
    )
}

/// The same ARN with its resource field spelled `<type>:<id>` — the other separator an ARN
/// resource field admits, and the one AWS itself spells this service's ARNs with.
fn colon_resource_arn(resource_type: &str, id: &str) -> String {
    engine::emulator_arn(
        "network-security-manager",
        "us-east-1",
        &format!("{resource_type}:{id}"),
    )
}

/// The sentence this service states for an absent `resource_type` whose id is
/// `resource_id`.
fn expected_not_found_message(resource_type: &str, resource_id: &str) -> String {
    if resource_type == "Deployment" {
        return GENERIC_NOT_FOUND_MESSAGE.to_string();
    }
    format!("{resource_type} not found: {resource_id}")
}

/// Assert `reply` is the modelled 404 for an absent `resource_type` whose id is
/// `resource_id`, worded as that entity's miss is worded.
fn assert_not_found(case: &str, resource_type: &str, resource_id: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 404,
        "case {case:?}: expected 404, got {} {:?}",
        reply.status, reply.json
    );
    assert_eq!(
        reply.code().as_deref(),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected the ResourceNotFoundException error code, got {:?}",
        reply.error_code
    );
    let expected = expected_not_found_message(resource_type, resource_id);
    assert_eq!(
        reply.message().as_deref(),
        Some(expected.as_str()),
        "case {case:?}: expected the message {expected:?}, got {:?}",
        reply.message()
    );
    assert_eq!(
        reply.json["resourceId"].as_str(),
        Some(resource_id),
        "case {case:?}: expected resourceId {resource_id:?}, got {:?}",
        reply.json["resourceId"]
    );
    assert_eq!(
        reply.json["resourceType"].as_str(),
        Some(resource_type),
        "case {case:?}: expected resourceType {resource_type:?}, got {:?}",
        reply.json["resourceType"]
    );
}

/// RULE 1: a deployment identifier that names nothing is refused with the generic resource
/// sentence, whatever form the identifier takes — and the sentence quotes no part of that
/// identifier — while the entities whose miss names what is absent state their own
/// sentence.
#[tokio::test]
async fn a_deployment_miss_states_the_generic_sentence_and_quotes_nothing() {
    let emulator = Emulator::new();
    let policy = emulator.create_policy("refusal-text-policy").await;
    let policy_arn = policy.string_at("policyArn");
    let policy_id = policy.string_at("policyId");

    // One real deployment exists, so every refusal below is about the identifier rather
    // than about an empty store.
    let live = emulator
        .call(
            "POST",
            "/deployments",
            Some(serde_json::json!({
                "deploymentName": "refusal-text-deployment",
                "deploymentConfiguration": { "enableCrossAccountVisibility": false },
                "associatedPolicyList": [{ "policyIdentifier": policy_arn }],
                "associatedScopeList": [{
                    "scopeIdentifier": resource_arn("scope", "refusaltextscope1"),
                }],
            })),
        )
        .await;
    assert_eq!(
        live.status, 201,
        "setup: creating the live deployment expected 201, got {} {:?}",
        live.status, live.json
    );
    let live_id = live.string_at("deploymentId");

    // The rows differ along the FORM of the identifier: either ARN spelling of an id
    // nothing minted, either spelling qualified with an `EntityVersion` suffix, a bare id,
    // the one-character minimum of `DeploymentIdentifier`'s `@length(1..1010)`, an ARN of
    // another resource type, and a live deployment's id with one character changed.
    let missing = "neverminteddeployment1";
    let deployment_rows: Vec<(String, String, String)> = vec![
        (
            "a slash-spelled ARN nothing minted".to_string(),
            resource_arn("deployment", missing),
            missing.to_string(),
        ),
        (
            "a colon-spelled ARN nothing minted".to_string(),
            colon_resource_arn("deployment", missing),
            missing.to_string(),
        ),
        (
            "a version-qualified slash-spelled ARN".to_string(),
            format!("{}:3", resource_arn("deployment", missing)),
            missing.to_string(),
        ),
        (
            "a version-qualified colon-spelled ARN".to_string(),
            format!("{}:3", colon_resource_arn("deployment", missing)),
            missing.to_string(),
        ),
        (
            "a bare id nothing minted".to_string(),
            missing.to_string(),
            missing.to_string(),
        ),
        (
            "the shortest identifier the model admits".to_string(),
            "x".to_string(),
            "x".to_string(),
        ),
        (
            "another entity's ARN".to_string(),
            resource_arn("policy", &policy_id),
            policy_id.clone(),
        ),
        (
            "a live deployment's id with one character changed".to_string(),
            format!("{}z", &live_id[..live_id.len() - 1]),
            format!("{}z", &live_id[..live_id.len() - 1]),
        ),
    ];

    for (case, identifier, resource_id) in &deployment_rows {
        let reply = emulator.read("deployments", identifier).await;
        assert_not_found(case, "Deployment", resource_id, &reply);
        let message = reply.message().unwrap_or_default();
        // The sentence is fixed text: nothing the caller sent is quoted in it.
        assert!(
            !message.contains(identifier.as_str()) && !message.contains(resource_id.as_str()),
            "case {case:?}: the sentence must quote no part of the identifier, got {message:?}"
        );
    }

    // The contrast rows: the entities whose miss names what is absent word it their own
    // way, so the sentence belongs to the entity and not to the service.
    for (case, collection, resource_type) in [
        ("a template nothing minted", "templates", "Template"),
        ("a policy nothing minted", "policies", "Policy"),
        ("a rule nothing minted", "rules", "Rule"),
        ("a scope nothing minted", "scopes", "Scope"),
    ] {
        let missing_id = format!("nevermint{}1", resource_type.to_lowercase());
        let reply = emulator
            .read(
                collection,
                &resource_arn(&resource_type.to_lowercase(), &missing_id),
            )
            .await;
        assert_not_found(case, resource_type, &missing_id, &reply);
    }

    // Every refusal left the store alone: the live deployment still reads back.
    let read_back = emulator.read("deployments", &live_id).await;
    assert_eq!(
        read_back.status, 200,
        "case after every refused read: the live deployment must still read back, got {} {:?}",
        read_back.status, read_back.json
    );
}

/// RULE 2: every token a resource has moved past — the create's and each earlier update's,
/// not only the immediately preceding one — is refused with the error class's one
/// concurrent-modification sentence, which quotes neither token nor resource; and the
/// token the current version handed out is still accepted.
#[tokio::test]
async fn every_superseded_update_token_states_the_concurrent_modification_sentence() {
    let emulator = Emulator::new();

    let created = emulator.create_rule("refusal-text-rule").await;
    let rule_arn = created.string_at("ruleArn");
    let rule_id = created.string_at("ruleId");
    let rule_path = format!("/rules/{}", label(&rule_arn));

    // Two accepted updates, so the create's token is TWO versions stale and the first
    // update's token is one.
    let mut tokens = vec![("the create's token".to_string(), created.string_at("updateToken"))];
    for version in ["2", "3"] {
        let body = serde_json::json!({
            "updateToken": tokens.last().expect("a token to spend").1,
            "isPublished": true,
            "ruleDescription": format!("version {version}"),
        });
        let applied = emulator.call("PATCH", &rule_path, Some(body)).await;
        assert_eq!(
            applied.status, 200,
            "setup: the update to version {version} expected 200, got {} {:?}",
            applied.status, applied.json
        );
        assert_eq!(
            applied.json["version"].as_str(),
            Some(version),
            "setup: the update must report version {version}, got {:?}",
            applied.json["version"]
        );
        tokens.push((
            format!("the token version {version} handed out"),
            applied.string_at("updateToken"),
        ));
    }
    // The last entry is the CURRENT token; everything before it is superseded.
    let current = tokens.pop().expect("the current token").1;

    // Rows: every superseded token, oldest first, plus a well-formed token no call ever
    // handed out.
    let mut rows = tokens.clone();
    rows.push((
        "a token the service never minted".to_string(),
        "00000000-0000-0000-0000-000000000000".to_string(),
    ));

    for (case, token) in &rows {
        let refused = emulator
            .call(
                "PATCH",
                &rule_path,
                Some(serde_json::json!({
                    "updateToken": token,
                    "isPublished": true,
                    "ruleDescription": "refused",
                })),
            )
            .await;
        assert_eq!(
            (refused.status, refused.code()),
            (409, Some("ConflictException".to_string())),
            "case {case:?}: expected a 409 ConflictException, got {} {:?}",
            refused.status,
            refused.json
        );
        assert_eq!(
            refused.message().as_deref(),
            Some(STALE_TOKEN_MESSAGE),
            "case {case:?}: expected the error class's sentence, got {:?}",
            refused.message()
        );
        let message = refused.message().unwrap_or_default();
        assert!(
            !message.contains(token.as_str()) && !message.contains(rule_id.as_str()),
            "case {case:?}: the sentence must quote neither the token nor the resource, got \
             {message:?}"
        );
        // The resource is named by the shape's own members instead.
        assert_eq!(
            refused.json["resourceId"].as_str(),
            Some(rule_id.as_str()),
            "case {case:?}: the refusal must name the resource it is about, got {:?}",
            refused.json["resourceId"]
        );
        assert_eq!(
            refused.json["resourceType"].as_str(),
            Some("Rule"),
            "case {case:?}: unexpected resourceType, got {:?}",
            refused.json["resourceType"]
        );
    }

    // The refusals are about the token, not about the rule: its current token still works,
    // and the accepted update is what a read reports.
    let accepted = emulator
        .call(
            "PATCH",
            &rule_path,
            Some(serde_json::json!({
                "updateToken": current,
                "isPublished": true,
                "ruleDescription": "version 4",
            })),
        )
        .await;
    assert_eq!(
        accepted.status, 200,
        "case the current token: expected 200, got {} {:?}",
        accepted.status, accepted.json
    );
    assert_eq!(
        accepted.json["version"].as_str(),
        Some("4"),
        "case the current token: the accepted update must report version 4, got {:?}",
        accepted.json["version"]
    );
    let read_back = emulator.read("rules", &rule_arn).await;
    assert_eq!(
        read_back.json, accepted.json,
        "case reading the rule back: the read must report the accepted update, got {:?}",
        read_back.json
    );
}

/// RULE 2, across entities: the policy update states the same sentence for a token its
/// policy has moved past, so the wording belongs to the error class rather than to one
/// operation.
#[tokio::test]
async fn a_policy_update_states_the_same_stale_token_sentence() {
    let emulator = Emulator::new();
    let created = emulator.create_policy("refusal-text-stale-policy").await;
    let policy_arn = created.string_at("policyArn");
    let policy_id = created.string_at("policyId");
    let policy_path = format!("/policies/{}", label(&policy_arn));
    let spent = created.string_at("updateToken");

    let applied = emulator
        .call(
            "PATCH",
            &policy_path,
            Some(serde_json::json!({
                "updateToken": spent,
                "isPublished": true,
                "priority": 2,
                "policyConfiguration": {
                    "remediationEnabled": true,
                    "resourcesCleanUp": true,
                },
            })),
        )
        .await;
    assert_eq!(
        applied.status, 200,
        "setup: the policy update expected 200, got {} {:?}",
        applied.status, applied.json
    );

    let refused = emulator
        .call(
            "PATCH",
            &policy_path,
            Some(serde_json::json!({
                "updateToken": spent,
                "isPublished": true,
                "priority": 3,
                "policyConfiguration": {
                    "remediationEnabled": true,
                    "resourcesCleanUp": true,
                },
            })),
        )
        .await;
    assert_eq!(
        (refused.status, refused.code()),
        (409, Some("ConflictException".to_string())),
        "case the policy's spent token: expected a 409 ConflictException, got {} {:?}",
        refused.status,
        refused.json
    );
    assert_eq!(
        refused.message().as_deref(),
        Some(STALE_TOKEN_MESSAGE),
        "case the policy's spent token: expected the error class's sentence, got {:?}",
        refused.message()
    );
    assert_eq!(
        refused.json["resourceId"].as_str(),
        Some(policy_id.as_str()),
        "case the policy's spent token: the refusal must name the policy, got {:?}",
        refused.json["resourceId"]
    );
    assert_eq!(
        refused.json["resourceType"].as_str(),
        Some("Policy"),
        "case the policy's spent token: unexpected resourceType, got {:?}",
        refused.json["resourceType"]
    );
}
