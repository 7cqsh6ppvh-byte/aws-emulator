// SPDX-License-Identifier: CC0-1.0

//! Which verdict `DeleteRule` owes, and in which ORDER the two gates in front of the
//! removal decide it.
//!
//! RULE under test, in the order the operation applies it:
//!
//! 1. `ruleIdentifier` is documented "The identifier of the rule. This is the rule's Amazon
//!    Resource Name (ARN)" (`smithy_query(query="operation",operation="DeleteRule")`), so a
//!    value of any other form is a field of the request that failed validation: the modelled
//!    `ValidationException` — HTTP 400, `x-amzn-errortype` naming the shape, `reason`
//!    `FIELD_VALIDATION_FAILED`, message `<member> must be the resource's ARN.` — decided
//!    BEFORE the store is consulted, so WHAT the store holds for that value cannot change the
//!    answer: neither the `@idempotent` 204 nor the in-use 409 may answer a malformed
//!    identifier.
//! 2. A well-formed identifier is decided by the LIVE reference graph: while a resource this
//!    service still holds associates the rule, the delete is the modelled `ConflictException`
//!    (409); a reference whose holder has itself been removed is no longer a reference, so
//!    the identical call then succeeds.
//! 3. Otherwise the rule is removed and the answer is the modelled 204 with an empty body —
//!    including for an identifier that names no rule, which is the `@idempotent` success, so
//!    repeating a delete that succeeded answers 204 again.
//!
//! `rule_identifier_form` pins gate 1 over an unpinned rule and `rule_reference_api_lifecycle`
//! pins gate 2 over holders created through their own operations; what is pinned here is the
//! PRECEDENCE between them (a malformed identifier for a rule that IS pinned is still the 400,
//! never the 409) and the teardown order a client writes — holder first, then rule — answering
//! 204 whatever the holder was and however many rules it carried.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so what is asserted is what a client sees.

use std::sync::Arc;

use service_com_amazonaws_networksecuritymanager_piccolocustomerapiservice::EmulatedService;
use service_com_amazonaws_networksecuritymanager_piccolocustomerapiservice::state::service_state;
use smithy_server_runtime::MultiServiceRouter;

/// The member a rule identifier arrives in, as the model spells it.
const MEMBER: &str = "ruleIdentifier";

/// The message this service states when a resource cannot be changed because something
/// still uses it: the whole sentence is fixed text for this error class.
const IN_USE_MESSAGE: &str = "The resource is currently in use and cannot be modified";

/// The sentence the identifier-form refusal states: fixed text naming the offending member.
fn arn_required_message(member: &str) -> String {
    format!("{member} must be the resource's ARN.")
}

/// What a caller sees: the HTTP facts it branches on plus the JSON body.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_code: Option<String>,
    /// Whether the response carried no body at all, which a modelled 204 owes.
    empty_body: bool,
    json: serde_json::Value,
}

impl Reply {
    /// The modelled error code, with any shape-id or version decoration the protocol allows
    /// around it stripped.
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
    /// The same shared engine the router handed the service, so a test can assert what the
    /// store holds as well as what the wire returns.
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The wire behaviour under test is the operations', not SigV4's.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// How many rules the store holds, so a refusal can be shown to have removed nothing.
    fn rules_len(&self) -> usize {
        service_state(&*self.engine)
            .expect("the service state is reachable from the shared engine")
            .lock()
            .rules
            .len()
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
            // The credential scope is what routes the request to this service and names the
            // region its ARNs carry.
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
        let empty_body = raw.is_empty();
        let json = if empty_body {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or(serde_json::Value::Null)
        };
        Reply {
            status,
            error_code,
            empty_body,
            json,
        }
    }

    async fn create_rule(&self, name: &str) -> Reply {
        self.call(
            "POST",
            "/rules",
            Some(serde_json::json!({
                "ruleName": name,
                // `RuleFirewallType` models exactly one value, WAF.
                "firewallType": "WAF",
                "ruleType": "CONFIGURATION",
                "configuration": {"DefaultAction": {"Allow": {}}},
                "isPublished": true,
            })),
        )
        .await
    }

    async fn create_template(&self, name: &str, rule_arns: &[String]) -> Reply {
        let associations: Vec<serde_json::Value> = rule_arns
            .iter()
            .map(|arn| serde_json::json!({"ruleIdentifier": arn}))
            .collect();
        self.call(
            "POST",
            "/templates",
            Some(serde_json::json!({
                "templateName": name,
                "firewallType": "WAF",
                "associatedRuleList": associations,
                "isPublished": true,
            })),
        )
        .await
    }

    async fn create_policy(&self, name: &str, rule_arns: &[String]) -> Reply {
        let associations: Vec<serde_json::Value> = rule_arns
            .iter()
            .map(|arn| serde_json::json!({"ruleIdentifier": arn}))
            .collect();
        self.call(
            "POST",
            "/policies",
            Some(serde_json::json!({
                "policyName": name,
                "priority": 100,
                "firewallType": "WAF",
                "policyConfiguration": {
                    "remediationEnabled": false,
                    "resourcesCleanUp": true,
                    // The two enum values come from `ExistingCustomerWebACLResolution` and
                    // `WAFConflictResolutionOptions` in the model.
                    "wafConfig": {
                        "existingCustomerWebACLResolution": "NO_REMEDIATION",
                        "conflictResolution": "MERGE_WHERE_APPLICABLE",
                    },
                },
                "associatedTemplateAndRuleList": associations,
                "isPublished": true,
            })),
        )
        .await
    }

    async fn get_rule(&self, identifier: &str) -> Reply {
        self.call("GET", &format!("/rules/{}", path_label(identifier)), None)
            .await
    }

    async fn delete_rule(&self, identifier: &str) -> Reply {
        self.call("DELETE", &format!("/rules/{}", path_label(identifier)), None)
            .await
    }

    async fn list_rule_ids(&self) -> Vec<String> {
        let reply = self.call("GET", "/rules", None).await;
        assert_eq!(
            reply.status, 200,
            "listing the rules expected 200, got {} {:?}",
            reply.status, reply.json
        );
        reply.json["rules"]
            .as_array()
            .expect("rules is required")
            .iter()
            .map(|rule| {
                rule["ruleId"]
                    .as_str()
                    .expect("every listed rule carries its ruleId")
                    .to_string()
            })
            .collect()
    }
}

/// An identifier is a NON-greedy `@httpLabel`, so one containing `/` — a resource ARN —
/// reaches the server percent-encoded, exactly as an AWS SDK sends it.
fn path_label(identifier: &str) -> String {
    identifier.replace('/', "%2F")
}

/// Which operation created the resource holding the reference that pins the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HolderKind {
    /// A template's `associatedRuleList`.
    Template,
    /// A policy's `associatedTemplateAndRuleList`.
    Policy,
}

impl HolderKind {
    /// The output member carrying the created holder's ARN, the identifier its delete takes.
    fn arn_member(self) -> &'static str {
        match self {
            HolderKind::Template => "templateArn",
            HolderKind::Policy => "policyArn",
        }
    }

    /// The collection its delete addresses.
    fn collection(self) -> &'static str {
        match self {
            HolderKind::Template => "templates",
            HolderKind::Policy => "policies",
        }
    }
}

/// What the store holds for the rule the delete names, which gate 1 must be indifferent to.
#[derive(Debug, Clone, Copy)]
enum StoreState {
    /// No rule at all: a well-formed identifier would be the `@idempotent` 204.
    NoRule,
    /// The rule exists and nothing references it: a well-formed identifier would remove it.
    Unpinned,
    /// The rule exists and a holder of this kind references it: a well-formed identifier
    /// would be the in-use 409.
    PinnedBy(HolderKind),
}

/// Assert `reply` is the identifier-form refusal, whole: status, error code, reason, message
/// and the absent `fieldList` (that member names fields whose VALUES failed a constraint).
fn assert_arn_required(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case}: expected 400, got {} {:?}",
        reply.status, reply.json
    );
    assert_eq!(
        reply.code(),
        Some("ValidationException".to_string()),
        "case {case}: expected the modelled error code, got {:?}",
        reply.error_code
    );
    assert_eq!(
        reply.json["reason"].as_str(),
        Some("FIELD_VALIDATION_FAILED"),
        "case {case}: expected the modelled reason, got {:?}",
        reply.json["reason"]
    );
    assert_eq!(
        reply.json["message"].as_str(),
        Some(arn_required_message(MEMBER).as_str()),
        "case {case}: unexpected message, got {:?}",
        reply.json["message"]
    );
    assert!(
        reply.json["fieldList"].is_null(),
        "case {case}: this refusal states no fieldList, got {:?}",
        reply.json["fieldList"]
    );
}

/// The identifier forms that are NOT an ARN, each paired with the case it names.
///
/// Rows differ along the FORM, not the value: a bare entity id, the stored rule's OWN bare id
/// and name (the two spellings a lookup could otherwise resolve), the shortest value
/// `RuleIdentifier`'s `@length(1..1010)` admits, an ARN with no resource remainder, one whose
/// literal first segment is not `arn`, and one whose partition segment is empty (the ARN
/// `@pattern` admits none of these).
fn non_arn_forms(stored: Option<(&str, &str)>) -> Vec<(String, String)> {
    let mut forms = vec![
        (
            "a bare id no rule holds".to_string(),
            "0123456789abcdef".to_string(),
        ),
        (
            "the shortest value the member's @length admits".to_string(),
            "x".to_string(),
        ),
        (
            "an ARN with no resource remainder".to_string(),
            "arn:aws:network-security-manager:us-east-1:123456789012:".to_string(),
        ),
        (
            "a value whose first segment is not arn".to_string(),
            "urn:aws:network-security-manager:us-east-1:123456789012:rule/0123456789abcdef"
                .to_string(),
        ),
        (
            "an ARN whose partition segment is empty".to_string(),
            "arn::network-security-manager:us-east-1:123456789012:rule/0123456789abcdef"
                .to_string(),
        ),
    ];
    if let Some((rule_id, rule_name)) = stored {
        forms.push(("the stored rule's own bare id".to_string(), rule_id.to_string()));
        forms.push(("the stored rule's name".to_string(), rule_name.to_string()));
    }
    forms
}

/// RULE (gate 1 before gate 2): a `ruleIdentifier` that is not the rule's ARN is the modelled
/// 400 `ValidationException` whatever the store holds for it — an absent rule, a free rule, or
/// a rule a template or a policy still pins — and it removes nothing; the store decides only
/// what a WELL-FORMED identifier is answered with.
#[tokio::test]
async fn delete_rule_decides_the_identifier_form_before_it_reads_the_store() {
    for state in [
        StoreState::NoRule,
        StoreState::Unpinned,
        StoreState::PinnedBy(HolderKind::Template),
        StoreState::PinnedBy(HolderKind::Policy),
    ] {
        let case_state = format!("{state:?}");
        let emulator = Emulator::new();

        // Build the state this row describes, all of it through the service's own operations.
        let rule_name = "verdict-order-rule";
        let stored = match state {
            StoreState::NoRule => None,
            StoreState::Unpinned | StoreState::PinnedBy(_) => {
                let created = emulator.create_rule(rule_name).await;
                assert_eq!(
                    created.status, 201,
                    "case {case_state}: creating the rule expected 201, got {} {:?}",
                    created.status, created.json
                );
                Some(created)
            }
        };
        let rule_arn = stored
            .as_ref()
            .map(|created| created.string_at("ruleArn"))
            // An ARN of this service naming no rule: the form a well-formed miss arrives in.
            .unwrap_or_else(|| {
                engine::emulator_arn(
                    "network-security-manager",
                    "us-east-1",
                    "rule/0123456789abcdef",
                )
            });
        let pinned = match state {
            StoreState::PinnedBy(kind) => {
                let references = vec![rule_arn.clone()];
                let holder = match kind {
                    HolderKind::Template => {
                        emulator.create_template("verdict-holder", &references).await
                    }
                    HolderKind::Policy => {
                        emulator.create_policy("verdict-holder", &references).await
                    }
                };
                assert_eq!(
                    holder.status, 201,
                    "case {case_state}: creating the holder expected 201, got {} {:?}",
                    holder.status, holder.json
                );
                // The create must have persisted the reference under the holder's own ARN.
                assert!(
                    !holder.string_at(kind.arn_member()).is_empty(),
                    "case {case_state}: the holder owes its ARN, got {:?}",
                    holder.json
                );
                true
            }
            _ => false,
        };

        let rules_before = emulator.rules_len();
        let identity = stored
            .as_ref()
            .map(|created| (created.string_at("ruleId"), rule_name.to_string()));
        let stored_pair = identity
            .as_ref()
            .map(|(id, name)| (id.as_str(), name.as_str()));
        for (form, identifier) in non_arn_forms(stored_pair) {
            let case = format!("{case_state}, {form} ({identifier:?})");
            let reply = emulator.delete_rule(&identifier).await;
            assert_arn_required(&case, &reply);
            assert_eq!(
                emulator.rules_len(),
                rules_before,
                "case {case}: a refused delete must remove nothing, store holds {}",
                emulator.rules_len()
            );
        }

        // The control: the SAME call with the documented form is answered by the store — which
        // is what makes the refusals above a decision about the form rather than the state.
        let well_formed = emulator.delete_rule(&rule_arn).await;
        if pinned {
            assert_eq!(
                well_formed.status, 409,
                "case {case_state}: a pinned rule's ARN expected 409, got {} {:?}",
                well_formed.status, well_formed.json
            );
            assert_eq!(
                well_formed.code(),
                Some("ConflictException".to_string()),
                "case {case_state}: expected the modelled error code, got {:?}",
                well_formed.error_code
            );
            assert_eq!(
                well_formed.json["message"].as_str(),
                Some(IN_USE_MESSAGE),
                "case {case_state}: expected the in-use message, got {:?}",
                well_formed.json["message"]
            );
            assert_eq!(
                emulator.rules_len(),
                rules_before,
                "case {case_state}: the refused delete left {} rule(s) behind",
                emulator.rules_len()
            );
        } else {
            assert_eq!(
                well_formed.status, 204,
                "case {case_state}: a well-formed identifier expected 204, got {} {:?}",
                well_formed.status, well_formed.json
            );
            assert!(
                well_formed.empty_body,
                "case {case_state}: the modelled output is Unit, so the body is empty, got \
                 {:?}",
                well_formed.json
            );
        }
    }
}

/// One row of the teardown table.
struct TeardownRow {
    label: &'static str,
    /// The holders to create, released in this order before the rule is deleted.
    holders: &'static [HolderKind],
    /// How many OTHER rules each holder associates beside the one under test, so the release
    /// is matched by identifier rather than by the reference's position in the list.
    other_rules: usize,
}

/// The teardown table: rows span both operations that persist a rule reference, one and two
/// holders at once, and a reference standing alone as well as among others.
fn teardown_rows() -> Vec<TeardownRow> {
    vec![
        TeardownRow {
            label: "a template holds the only rule",
            holders: &[HolderKind::Template],
            other_rules: 0,
        },
        TeardownRow {
            label: "a template holds the rule among two others",
            holders: &[HolderKind::Template],
            other_rules: 2,
        },
        TeardownRow {
            label: "a policy holds the only rule",
            holders: &[HolderKind::Policy],
            other_rules: 0,
        },
        TeardownRow {
            label: "a template and a policy both hold the rule",
            holders: &[HolderKind::Template, HolderKind::Policy],
            other_rules: 1,
        },
    ]
}

/// RULE (gate 2, then gate 3): the in-use refusal is driven by LIVE holders only, so the
/// teardown order a client writes — every holder deleted through its own operation, then the
/// rule — answers 204 with an empty body, the rule is gone from the read and the list path,
/// and repeating the delete answers 204 again (`@idempotent`).
#[tokio::test]
async fn deleting_every_holder_first_leaves_the_rule_deletable() {
    for row in teardown_rows() {
        let label = row.label;
        let emulator = Emulator::new();

        let created = emulator.create_rule("teardown-rule").await;
        assert_eq!(
            created.status, 201,
            "case {label}: creating the rule expected 201, got {} {:?}",
            created.status, created.json
        );
        let rule_id = created.string_at("ruleId");
        let rule_arn = created.string_at("ruleArn");

        let mut other_rule_arns: Vec<String> = Vec::new();
        let mut holders: Vec<(HolderKind, String)> = Vec::new();
        for (index, kind) in row.holders.iter().copied().enumerate() {
            let mut references = vec![rule_arn.clone()];
            for other in 0..row.other_rules {
                let extra = emulator
                    .create_rule(&format!("bystander-{index}-{other}"))
                    .await;
                assert_eq!(
                    extra.status, 201,
                    "case {label}: creating bystander {index}-{other} expected 201, got {} {:?}",
                    extra.status, extra.json
                );
                let arn = extra.string_at("ruleArn");
                other_rule_arns.push(arn.clone());
                references.push(arn);
            }
            let name = format!("teardown-holder-{index}");
            let holder = match kind {
                HolderKind::Template => emulator.create_template(&name, &references).await,
                HolderKind::Policy => emulator.create_policy(&name, &references).await,
            };
            assert_eq!(
                holder.status, 201,
                "case {label}: creating holder {index} ({kind:?}) expected 201, got {} {:?}",
                holder.status, holder.json
            );
            holders.push((kind, holder.string_at(kind.arn_member())));
        }

        // The teardown a client writes: holders first, each through its own delete.
        for (index, (kind, holder_arn)) in holders.iter().enumerate() {
            let released = emulator
                .call(
                    "DELETE",
                    &format!("/{}/{}", kind.collection(), path_label(holder_arn)),
                    None,
                )
                .await;
            assert_eq!(
                released.status, 204,
                "case {label}: deleting holder {index} ({kind:?}) expected 204, got {} {:?}",
                released.status, released.json
            );
            assert!(
                released.empty_body,
                "case {label}: holder {index} ({kind:?}) owes an empty 204 body, got {:?}",
                released.json
            );
        }

        // Nothing live references the rule any more, so the rule delete succeeds.
        let deleted = emulator.delete_rule(&rule_arn).await;
        assert_eq!(
            deleted.status, 204,
            "case {label}: deleting the released rule expected 204, got {} {:?}",
            deleted.status, deleted.json
        );
        assert!(
            deleted.empty_body,
            "case {label}: the modelled output is Unit, so the body is empty, got {:?}",
            deleted.json
        );
        assert!(
            deleted.error_code.is_none(),
            "case {label}: a success carries no error code, got {:?}",
            deleted.error_code
        );

        // And it is gone: from the read path, from the listing, and from the store.
        let gone = emulator.get_rule(&rule_arn).await;
        assert_eq!(
            gone.status, 404,
            "case {label}: reading the deleted rule expected 404, got {} {:?}",
            gone.status, gone.json
        );
        assert_eq!(
            gone.code(),
            Some("ResourceNotFoundException".to_string()),
            "case {label}: expected the modelled error code, got {:?}",
            gone.error_code
        );
        let listed = emulator.list_rule_ids().await;
        assert!(
            !listed.contains(&rule_id),
            "case {label}: the deleted rule {rule_id} must be gone from the listing, got \
             {listed:?}"
        );
        assert_eq!(
            emulator.rules_len(),
            other_rule_arns.len(),
            "case {label}: only the bystanders may remain, store holds {}",
            emulator.rules_len()
        );

        // `@idempotent`: the identical call on the now-absent rule is still the 204.
        let again = emulator.delete_rule(&rule_arn).await;
        assert_eq!(
            again.status, 204,
            "case {label}: repeating the delete expected 204, got {} {:?}",
            again.status, again.json
        );
        assert!(
            again.empty_body,
            "case {label}: the repeated delete owes an empty body, got {:?}",
            again.json
        );

        // The delete removed exactly the rule it named.
        for other in &other_rule_arns {
            let still_there = emulator.get_rule(other).await;
            assert_eq!(
                still_there.status, 200,
                "case {label}: the bystander {other:?} must survive, got {} {:?}",
                still_there.status, still_there.json
            );
        }
    }
}
