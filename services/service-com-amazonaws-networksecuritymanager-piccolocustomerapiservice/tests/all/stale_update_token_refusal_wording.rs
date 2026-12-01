// SPDX-License-Identifier: CC0-1.0

//! What this service states when a write carries an `updateToken` the resource has moved
//! past.
//!
//! RULE under test: a write whose `updateToken` is not the one the addressed resource
//! currently carries is refused with the modelled `ConflictException` (HTTP 409, that
//! `x-amzn-errortype`) whose `message` is this error class's one fixed sentence — an
//! invalid update token, the entity modified by another process — while the resource the
//! refusal is about is named only through the shape's `resourceId` / `resourceType`
//! members and nothing stored changes. The sentence interpolates nothing: no token, id,
//! name, version or timestamp, so it is the same words whichever entity is written,
//! whichever stale token is carried, and whatever else the request asks for.
//!
//! The rule belongs to the refusal, not to one operation: the rows below span both of
//! this service's writes that take an `updateToken` and compare it against the stored one
//! (`smithy_query(query="operation", operation="UpdateRule,UpdatePolicy")` — each takes a
//! `@required` `UpdateToken` of `@length(36, 36)` and declares `ConflictException`
//! `@httpError 409`), and for each the PROVENANCE of the stale token: the create's token,
//! an earlier update's token, well-formed tokens the service never minted, and the OTHER
//! resource's live token.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so what is asserted is what a client sees.

use std::sync::Arc;

use service_com_amazonaws_networksecuritymanager_piccolocustomerapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The fixed sentence a stale `updateToken` is refused with, written out here rather than
/// read from the crate, so this suite pins the words a client reads.
const CONFLICT_MESSAGE: &str = "Invalid update token - entity was modified by another process";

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

    async fn write(&self, target: &Target, body: serde_json::Value) -> Reply {
        self.call(
            "PATCH",
            &format!(
                "/{}/{}",
                target.collection,
                path_label(&target.identifier)
            ),
            Some(body),
        )
        .await
    }

    async fn read(&self, target: &Target) -> Reply {
        self.call(
            "GET",
            &format!(
                "/{}/{}",
                target.collection,
                path_label(&target.identifier)
            ),
            None,
        )
        .await
    }
}

/// An identifier is a NON-greedy `@httpLabel`, so one containing `/` — the resource's ARN
/// — reaches the server percent-encoded, exactly as an AWS SDK sends it.
fn path_label(identifier: &str) -> String {
    identifier.replace('/', "%2F")
}

/// One resource under test: where its write hangs, how a refusal names it, and the
/// description member its write takes.
struct Target {
    label: &'static str,
    collection: &'static str,
    /// The `ServiceResourceType` the refusal reports for this entity.
    resource_type: &'static str,
    description_member: &'static str,
    identifier: String,
    resource_id: String,
}

/// The body of a write to `target`: the token under test, the `@required` `isPublished`,
/// and whatever else the row varies along.
fn write_body(target: &Target, token: &str, row: &Row) -> serde_json::Value {
    let mut body = serde_json::json!({
        "updateToken": token,
        "isPublished": row.is_published,
    });
    if let Some(description) = row.description {
        body[target.description_member] = serde_json::json!(description);
    }
    if let Some(client_token) = row.client_token {
        body["clientToken"] = serde_json::json!(client_token);
    }
    body
}

/// One refused write: where its stale token came from, and what else the request carries.
struct Row {
    label: String,
    token: String,
    description: Option<&'static str>,
    client_token: Option<&'static str>,
    is_published: bool,
}

/// The rule and the policy, each seeded and then moved two versions on, so every token
/// handed out before the last one is stale.
async fn seed(emulator: &Emulator) -> Vec<(Target, Vec<String>, String)> {
    let created_rule = emulator
        .call(
            "POST",
            "/rules",
            Some(serde_json::json!({
                "ruleName": "stale-token-rule",
                "firewallType": "WAF",
                "ruleType": "CONFIGURATION",
                "configuration": {"DefaultAction": "ALLOW"},
                "isPublished": true,
            })),
        )
        .await;
    assert_eq!(
        created_rule.status, 201,
        "setup the rule: expected 201, got {} {:?}",
        created_rule.status, created_rule.json
    );

    let created_policy = emulator
        .call(
            "POST",
            "/policies",
            Some(serde_json::json!({
                "policyName": "stale-token-policy",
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
        created_policy.status, 201,
        "setup the policy: expected 201, got {} {:?}",
        created_policy.status, created_policy.json
    );

    let seeds = [
        (
            Target {
                label: "rule",
                collection: "rules",
                resource_type: "Rule",
                description_member: "ruleDescription",
                identifier: created_rule.string_at("ruleArn"),
                resource_id: created_rule.string_at("ruleId"),
            },
            created_rule.string_at("updateToken"),
        ),
        (
            Target {
                label: "policy",
                collection: "policies",
                resource_type: "Policy",
                description_member: "policyDescription",
                identifier: created_policy.string_at("policyArn"),
                resource_id: created_policy.string_at("policyId"),
            },
            created_policy.string_at("updateToken"),
        ),
    ];

    let mut seeded = Vec::new();
    for (target, created_token) in seeds {
        // Two accepted writes, so this resource has TWO tokens behind it: the create's
        // and the first update's. The current token is accepted every time, which is what
        // makes the refusals below about staleness rather than about the token's form.
        let mut spent: Vec<String> = Vec::new();
        let mut live = created_token;
        for round in 0..2 {
            let row = Row {
                label: format!("{} round {round}", target.label),
                token: live.clone(),
                description: Some("moved on"),
                client_token: None,
                is_published: true,
            };
            let applied = emulator.write(&target, write_body(&target, &live, &row)).await;
            assert_eq!(
                applied.status, 200,
                "setup {}: the current token must be accepted, got {} {:?}",
                row.label, applied.status, applied.json
            );
            spent.push(live);
            live = applied.string_at("updateToken");
            assert!(
                !spent.contains(&live),
                "setup {}: a rotated token must not repeat one already handed out, got \
                 {live:?}",
                row.label
            );
        }
        seeded.push((target, spent, live));
    }
    seeded
}

/// RULE: every write carrying a token its resource has moved past is refused with the one
/// fixed sentence, whichever entity is written and wherever the token came from.
#[tokio::test]
async fn every_stale_update_token_states_the_one_conflict_sentence() {
    let emulator = Emulator::new();
    let seeded = seed(&emulator).await;

    // Each resource's live token, so one resource's write can be offered the other's: a
    // token the service really minted, for the wrong resource.
    let live: Vec<String> = seeded.iter().map(|(_, _, live)| live.clone()).collect();

    for (index, (target, spent, current)) in seeded.iter().enumerate() {
        let settled = emulator.read(target).await;
        assert_eq!(
            settled.status, 200,
            "case {}: the seeded resource must read back, got {} {:?}",
            target.label, settled.status, settled.json
        );
        assert_eq!(
            settled.string_at("updateToken"),
            *current,
            "case {}: a read must hand out the live token, got {:?}",
            target.label,
            settled.json["updateToken"]
        );

        let other = live[(index + 1) % live.len()].clone();
        let mut rows = vec![
            Row {
                label: format!("{}: the token the create returned", target.label),
                token: spent[0].clone(),
                description: Some("never applied"),
                client_token: None,
                is_published: true,
            },
            Row {
                label: format!("{}: the token an earlier update returned", target.label),
                token: spent[1].clone(),
                description: None,
                client_token: None,
                is_published: false,
            },
            Row {
                label: format!("{}: another resource's live token", target.label),
                token: other,
                description: Some("never applied"),
                client_token: None,
                is_published: true,
            },
            Row {
                // The all-zero value of `UpdateToken`'s modelled pattern
                // `^([0-9a-f]{8})-([0-9a-f]{4}-){3}([0-9a-f]{12})$`.
                label: format!("{}: a token the service never minted", target.label),
                token: "00000000-0000-0000-0000-000000000000".to_string(),
                description: None,
                client_token: None,
                is_published: true,
            },
            Row {
                // The all-`f` value of that same pattern, with a fresh idempotency token:
                // a first-ever request, so the refusal is not a replayed result.
                label: format!("{}: a never-minted token with a clientToken", target.label),
                token: "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
                description: Some("never applied"),
                client_token: Some("stale-token-client"),
                is_published: false,
            },
        ];
        // The token the FIRST of this resource's two updates was answered with is stale
        // too once the second landed — asserted above through `spent[1]`; the row below
        // offers the live token of the resource itself, which must be ACCEPTED, pinning
        // that the refusals are about the token's staleness.
        let accepted = Row {
            label: format!("{}: the live token", target.label),
            token: current.clone(),
            description: Some("applied"),
            client_token: None,
            is_published: true,
        };

        for row in rows.drain(..) {
            let refused = emulator
                .write(target, write_body(target, &row.token, &row))
                .await;
            assert_eq!(
                refused.status, 409,
                "case {}: expected 409, got {} {:?}",
                row.label, refused.status, refused.json
            );
            assert_eq!(
                refused.code().as_deref(),
                Some("ConflictException"),
                "case {}: expected the ConflictException error code, got {:?}",
                row.label,
                refused.error_code
            );
            assert_eq!(
                refused.json["message"].as_str(),
                Some(CONFLICT_MESSAGE),
                "case {}: expected the message {CONFLICT_MESSAGE:?}, got {:?}",
                row.label,
                refused.json["message"]
            );
            assert_eq!(
                refused.json["resourceType"].as_str(),
                Some(target.resource_type),
                "case {}: expected resourceType {:?}, got {:?}",
                row.label,
                target.resource_type,
                refused.json["resourceType"]
            );
            assert_eq!(
                refused.json["resourceId"].as_str(),
                Some(target.resource_id.as_str()),
                "case {}: expected resourceId {:?}, got {:?}",
                row.label,
                target.resource_id,
                refused.json["resourceId"]
            );
            let after = emulator.read(target).await;
            assert_eq!(
                after.json, settled.json,
                "case {}: a refused write must change nothing, got {:?}",
                row.label, after.json
            );
        }

        let applied = emulator
            .write(target, write_body(target, &accepted.token, &accepted))
            .await;
        assert_eq!(
            applied.status, 200,
            "case {}: the live token must still be accepted after the refusals, got {} \
             {:?}",
            accepted.label, applied.status, applied.json
        );
    }
}

/// RULE: the sentence states nothing drawn from the request or from state — the same
/// refusal, word for word, for two resources of DIFFERENT entities whose ids, names and
/// tokens all differ.
#[tokio::test]
async fn the_conflict_sentence_names_neither_the_resource_nor_the_token() {
    let emulator = Emulator::new();
    let seeded = seed(&emulator).await;

    let mut messages: Vec<(&'static str, String)> = Vec::new();
    for (target, spent, _) in &seeded {
        let row = Row {
            label: format!("{}: the token the create returned", target.label),
            token: spent[0].clone(),
            description: Some("never applied"),
            client_token: None,
            is_published: true,
        };
        let refused = emulator
            .write(target, write_body(target, &row.token, &row))
            .await;
        let message = refused.string_at("message");
        // Nothing of the request or of the resource may appear in the sentence.
        for absent in [
            row.token.as_str(),
            target.resource_id.as_str(),
            target.identifier.as_str(),
        ] {
            assert!(
                !message.contains(absent),
                "case {}: the sentence must not state {absent:?}, got {message:?}",
                row.label
            );
        }
        messages.push((target.label, message));
    }

    assert_eq!(
        messages.len(),
        2,
        "case the entity sweep: expected one refusal per entity, got {messages:?}"
    );
    assert!(
        messages
            .iter()
            .all(|(_, message)| message == CONFLICT_MESSAGE),
        "case the entity sweep: every entity must state {CONFLICT_MESSAGE:?}, got \
         {messages:?}"
    );
}
