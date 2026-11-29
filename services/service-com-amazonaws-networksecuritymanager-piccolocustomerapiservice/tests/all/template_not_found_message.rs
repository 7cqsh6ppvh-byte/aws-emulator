// SPDX-License-Identifier: CC0-1.0

//! What `GetTemplate` SAYS when the identifier names no template.
//!
//! RULE under test: the template read's miss is the modelled `ResourceNotFoundException`
//! (HTTP 404, that `x-amzn-errortype`) whose `message` is the fixed sentence
//! `"Template not found: "` followed by the one variable part — the template id the
//! REQUEST's `templateIdentifier` carries, i.e. the resource segment of the ARN the model
//! documents the identifier to be, with a version suffix dropped, or the value itself when
//! it is already a bare id. The id in the sentence comes from that request alone, so two
//! reads in flight for different identifiers are told apart by their messages, and
//! `resourceId` / `resourceType` report the same id and `Template`.
//!
//! The rows span what the rule generalises over — the FORM of the identifier (ARN,
//! version-qualified ARN, another resource type's ARN, another service's ARN, a bare id),
//! its LENGTH at both published bounds of `TemplateIdentifier`'s `@length(1..1010)`
//! (`smithy_query(query="shape", shape="TemplateIdentifier")`) and one character past the
//! maximum, and the LIFECYCLE that made the template absent (never minted versus deleted).
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so what is asserted is what a client sees.

use std::sync::Arc;

use service_com_amazonaws_networksecuritymanager_piccolocustomerapiservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The published bounds of `TemplateIdentifier`'s `@length`, from
/// `smithy_query(query="shape", shape="TemplateIdentifier")`.
const IDENTIFIER_MIN_LEN: usize = 1;
const IDENTIFIER_MAX_LEN: usize = 1010;

/// What a caller sees: the HTTP facts it branches on plus the JSON body.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    json: serde_json::Value,
}

impl Reply {
    /// The modelled error code, with any shape-id or version decoration the protocol
    /// allows around it stripped.
    fn code(&self) -> Option<String> {
        self.error_code
            .as_deref()
            .map(|code| code.split(['#', ':']).next_back().unwrap_or(code).to_string())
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
        // The wire behaviour under test is the operation's, not SigV4's.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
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

    /// `GetTemplate`, with the identifier percent-encoded the way a client's URI builder
    /// carries an ARN in a `@httpLabel`.
    async fn get_template(&self, identifier: &str) -> Reply {
        let encoded = identifier.replace(':', "%3A").replace('/', "%2F");
        self.call("GET", &format!("/templates/{encoded}"), None).await
    }

    async fn create_template(&self, name: &str) -> Reply {
        let rule = self
            .call(
                "POST",
                "/rules",
                Some(serde_json::json!({
                    "ruleName": format!("{name}-rule"),
                    "firewallType": "WAF",
                    "ruleType": "CONFIGURATION",
                    "configuration": { "DefaultAction": "ALLOW" },
                })),
            )
            .await;
        assert_eq!(
            rule.status, 201,
            "case the rule {name:?} a template associates: expected 201, got {} {:?}",
            rule.status, rule.json
        );
        self.call(
            "POST",
            "/templates",
            Some(serde_json::json!({
                "templateName": name,
                "firewallType": "WAF",
                "associatedRuleList": [{ "ruleIdentifier": rule.string_at("ruleArn") }],
            })),
        )
        .await
    }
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

/// The sentence this refusal is required to state for `template_id`.
fn not_found_message(template_id: &str) -> String {
    format!("Template not found: {template_id}")
}

/// Assert `reply` is the template read's miss naming `template_id`.
fn assert_template_not_found(case: &str, template_id: &str, reply: &Reply) {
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
    assert_eq!(
        reply.json["message"].as_str(),
        Some(not_found_message(template_id).as_str()),
        "case {case:?}: expected the message {:?}, got {:?}",
        not_found_message(template_id),
        reply.json["message"]
    );
    assert_eq!(
        reply.json["resourceId"].as_str(),
        Some(template_id),
        "case {case:?}: expected resourceId {template_id:?}, got {:?}",
        reply.json["resourceId"]
    );
    assert_eq!(
        reply.json["resourceType"].as_str(),
        Some("Template"),
        "case {case:?}: expected resourceType \"Template\", got {:?}",
        reply.json["resourceType"]
    );
}

/// The identifier an ARN of `len` characters spells, paired with the template id it
/// carries: the ARN grammar is fixed, so the length is taken up by the resource segment.
fn arn_of_length(len: usize) -> (String, String) {
    let prefix = resource_arn("template", "");
    assert!(
        prefix.len() < len,
        "case an identifier of {len} characters: the ARN prefix {prefix:?} is already that long"
    );
    let id = "a".repeat(len - prefix.len());
    (format!("{prefix}{id}"), id)
}

/// RULE: every form and length of a `templateIdentifier` that names no template is refused
/// with the fixed sentence and the id that identifier carries.
#[tokio::test]
async fn an_unresolvable_template_identifier_states_the_id_it_carries() {
    let emulator = Emulator::new();

    let missing = "nevermintedtemplate1";
    let (longest_identifier, longest_id) = arn_of_length(IDENTIFIER_MAX_LEN);
    let rows: Vec<(String, String, String)> = vec![
        (
            "an ARN of this service naming no template".to_string(),
            resource_arn("template", missing),
            missing.to_string(),
        ),
        (
            "that same ARN qualified with a version".to_string(),
            format!("{}:3", resource_arn("template", missing)),
            missing.to_string(),
        ),
        (
            "a bare id naming no template".to_string(),
            missing.to_string(),
            missing.to_string(),
        ),
        (
            "another resource type's ARN".to_string(),
            resource_arn("rule", "notatemplateid1"),
            "notatemplateid1".to_string(),
        ),
        (
            "an ARN of another service entirely".to_string(),
            engine::emulator_arn("other-service", "us-east-1", "template/foreigntemplate1"),
            "foreigntemplate1".to_string(),
        ),
        (
            format!("the shortest identifier the model admits ({IDENTIFIER_MIN_LEN} character)"),
            "x".repeat(IDENTIFIER_MIN_LEN),
            "x".repeat(IDENTIFIER_MIN_LEN),
        ),
        (
            format!("the longest identifier the model admits ({IDENTIFIER_MAX_LEN} characters)"),
            longest_identifier,
            longest_id,
        ),
    ];

    for (case, identifier, expected_id) in rows {
        let reply = emulator.get_template(&identifier).await;
        assert_template_not_found(&case, &expected_id, &reply);
    }
}

/// RULE: one character past `TemplateIdentifier`'s published maximum is not a lookup at
/// all — the request fails the member's constraint, so the read answers the modelled
/// `ValidationException` (HTTP 400) rather than the not-found sentence.
#[tokio::test]
async fn an_identifier_past_the_modelled_maximum_is_a_validation_failure() {
    let emulator = Emulator::new();
    let (identifier, _) = arn_of_length(IDENTIFIER_MAX_LEN + 1);

    let reply = emulator.get_template(&identifier).await;
    let case = format!("an identifier of {} characters", IDENTIFIER_MAX_LEN + 1);
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected 400, got {} {:?}",
        reply.status, reply.json
    );
    assert_eq!(
        reply.code().as_deref(),
        Some("ValidationException"),
        "case {case:?}: expected the ValidationException error code, got {:?}",
        reply.error_code
    );
}

/// RULE: the id in the sentence is read from the request that asked, so a template the
/// lifecycle removed is named by its own id — in either spelling of its identifier — while
/// a template that is still stored is answered, and concurrent misses for different
/// identifiers each state their own id.
#[tokio::test]
async fn a_removed_template_is_named_by_its_own_id_and_misses_do_not_borrow_each_other() {
    let emulator = Emulator::new();

    let kept = emulator.create_template("message-kept-template").await;
    assert_eq!(
        kept.status, 201,
        "case the template that stays: expected 201, got {} {:?}",
        kept.status, kept.json
    );
    let removed = emulator.create_template("message-removed-template").await;
    assert_eq!(
        removed.status, 201,
        "case the template that is removed: expected 201, got {} {:?}",
        removed.status, removed.json
    );
    let removed_id = removed.string_at("templateId");
    let removed_arn = removed.string_at("templateArn");

    let deleted = emulator
        .call(
            "DELETE",
            &format!(
                "/templates/{}",
                removed_arn.replace(':', "%3A").replace('/', "%2F")
            ),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 204,
        "case removing the template: expected 204, got {} {:?}",
        deleted.status, deleted.json
    );

    // Either spelling of the removed template's identifier names the same template id.
    for (case, identifier) in [
        ("the removed template by its ARN", removed_arn.clone()),
        ("the removed template by its bare id", removed_id.clone()),
        (
            "the removed template by its version-qualified ARN",
            format!("{removed_arn}:1"),
        ),
    ] {
        let reply = emulator.get_template(&identifier).await;
        assert_template_not_found(case, &removed_id, &reply);
    }

    // Several reads in flight: each message names the identifier that read asked about,
    // and none of them names the template that is still stored.
    let kept_id = kept.string_at("templateId");
    let other_missing = format!("{removed_id}zz");
    let messages: Vec<(String, String)> = vec![
        (removed_id.clone(), removed_arn.clone()),
        (other_missing.clone(), other_missing.clone()),
        ("nosuchtemplateatall1".to_string(), "nosuchtemplateatall1".to_string()),
    ];
    for (expected_id, identifier) in messages {
        let reply = emulator.get_template(&identifier).await;
        let case = format!("the miss for {identifier:?} among several reads");
        assert_template_not_found(&case, &expected_id, &reply);
        assert!(
            !reply.string_at("message").contains(&kept_id),
            "case {case:?}: the message must not name the stored template {kept_id:?}, got {:?}",
            reply.json["message"]
        );
    }

    // The refusals changed nothing: the stored template still reads back.
    let still_there = emulator.get_template(&kept.string_at("templateArn")).await;
    assert_eq!(
        still_there.status, 200,
        "case the stored template after every refused read: expected 200, got {} {:?}",
        still_there.status, still_there.json
    );
    assert_eq!(
        still_there.string_at("templateId"),
        kept_id,
        "case the stored template after every refused read: it must still answer its own id"
    );
}
