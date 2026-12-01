// SPDX-License-Identifier: CC0-1.0

//! The one-of settings a managed rule group's CONFIGURATION carries, end to end over
//! the wire.
//!
//! The rule asserted here: a setting of a `ManagedRuleGroupConfig` that the model
//! documents as a one-of has to name exactly ONE of its alternatives, and a request
//! naming none or several is refused with the modelled `WAFInvalidParameterException`
//! (HTTP 400) whose `Field` is the `ParameterExceptionField` value WAF names that
//! setting by, whose `Parameter` is the setting's own shape name and whose `Reason` is
//! WAF's exactly-one sentence — before anything is stored or priced. It is the same
//! judgement the document's own one-of settings get
//! ([`crate::saved_document_one_of_settings`]), one level in: inside the "additional
//! information that's used by a managed rule group"
//! (`smithy_query(query="shape",shape="ManagedRuleGroupConfig")`).
//!
//! The setting this spans is the AI security rule group's `BedrockGuardrails`, which
//! "specif[ies] exactly one of the following settings: `Disable`,
//! `ProtectRequestOnly`, or `ProtectRequestAndResponse`"
//! (`smithy_query(query="shape",shape="BedrockGuardrails")`), named by the
//! `BEDROCK_GUARDRAILS` value of `ParameterExceptionField`
//! (`smithy_query(query="shape",shape="ParameterExceptionField")`). It is the only
//! configuration setting of this model documented as a one-of; a setting the model
//! grows belongs in this table beside it.
//!
//! The rows differ along what the rule generalises over: how many alternatives are
//! named (none, one, two, all three) and WHICH ones, so each refused row differs from
//! an accepted one in that alone. The operations are the three that take a rule list
//! carrying a `ManagedRuleGroupStatement` — `CreateWebACL` and `UpdateWebACL`, which
//! save one, and `CheckCapacity`, which prices one; a rule group cannot carry a
//! `ManagedRuleGroupStatement` at all (`crate::managed_products` pins that), so its
//! save operations cannot reach the setting.
//!
//! The statement that carries the configuration names a group of the catalogue this
//! service publishes (`service_…::state::MANAGED_RULE_GROUP_CATALOGUE`): the accepted
//! rows have to be saved and priced, and a statement naming a group no vendor
//! publishes resolves to nothing. That is also what makes the table a statement about
//! the SETTING rather than about the group carrying it.
//!
//! Every call goes through the same front door a real client uses (the `Waf` harness
//! in [`crate::web_acl_lifecycle`]), so what these tests observe is what an SDK
//! observes.

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::state::{
    ManagedRuleGroupDescriptor, MANAGED_RULE_GROUP_CATALOGUE,
};

use crate::web_acl_lifecycle::{visibility, Waf};

/// The scope the rows are saved and priced in. A scope is only the namespace a call
/// is made in and this judgement is about one statement's own settings, so one
/// namespace carries the table.
const SCOPE: &str = "REGIONAL";

/// The `ParameterExceptionField` value WAF names this setting by. Written out here
/// rather than imported, so the table does not restate the code under test.
const FIELD_BEDROCK_GUARDRAILS: &str = "BEDROCK_GUARDRAILS";

/// The `Parameter` the refusal carries: the setting the one-of is, as the model names
/// it.
const PARAMETER_BEDROCK_GUARDRAILS: &str = "BedrockGuardrails";

/// The `ErrorReason` WAF carries for a one-of that names none of its alternatives or
/// several, as the recorded refusals of that class word it.
const EXACTLY_ONE_REASON: &str =
    "You have used none or multiple values for a field that requires exactly one value.";

/// The error code every refused row answers.
const INVALID_PARAMETER: &str = "WAFInvalidParameterException";

/// The error body's message member, whichever casing the shape models.
fn error_message(body: &Value) -> &str {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The three members the model gives `WAFInvalidParameterException`, and the message
/// WAF composes from exactly those three.
fn assert_invalid_parameter(body: &Value, case: &str) {
    assert_eq!(
        (
            body["Field"].as_str(),
            body["Parameter"].as_str(),
            body["Reason"].as_str()
        ),
        (
            Some(FIELD_BEDROCK_GUARDRAILS),
            Some(PARAMETER_BEDROCK_GUARDRAILS),
            Some(EXACTLY_ONE_REASON)
        ),
        "case {case:?}: expected Field {FIELD_BEDROCK_GUARDRAILS:?}, Parameter \
         {PARAMETER_BEDROCK_GUARDRAILS:?} and the exactly-one reason, got {body}"
    );
    assert_eq!(
        error_message(body),
        format!(
            "Error reason: {EXACTLY_ONE_REASON}, field: {FIELD_BEDROCK_GUARDRAILS}, \
             parameter: {PARAMETER_BEDROCK_GUARDRAILS}"
        ),
        "case {case:?}: the message must read the way WAF composes it, got {body}"
    );
}

/// The IAM role an inspecting alternative names: `BedrockGuardrailsRequestOnly$RoleArn`
/// is `@required` and "the role must be in the same Amazon Web Services account as the
/// web ACL" (its own doc), so it is built from the account this emulator answers for,
/// in the form the member's `@pattern` fixes
/// (`smithy_query(query="shape",shape="BedrockGuardrailsRequestOnly")`).
fn guardrails_role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/waf-bedrock-guardrails",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// The managed rule group the rows carry their configuration on: a group of the
/// catalogue this service publishes that provides "an advanced set of protections,
/// such as the Amazon Web Services Managed Rules rule groups that are used for WAF
/// intelligent threat mitigation" — the family a `ManagedRuleGroupConfigs` setting
/// configures. Selected FROM the catalogue, so a catalogue that grows or shrinks
/// fails here with a diagnosis rather than an index panic.
fn carrier_group() -> &'static ManagedRuleGroupDescriptor {
    MANAGED_RULE_GROUP_CATALOGUE
        .iter()
        .find(|group| group.is_advanced_managed_rule_set)
        .expect("the published catalogue must list an intelligent-threat-mitigation group")
}

/// A rule running [`carrier_group`] with one `ManagedRuleGroupConfigs` entry: the AI
/// security configuration, whose `BedrockGuardrails` is `guardrails`.
///
/// A rule that RUNS a rule group carries `OverrideAction` rather than `Action` ("you
/// can only use this for rule statements that reference a rule group",
/// `OverrideAction`'s own doc), and a `ManagedRuleGroupStatement` is well placed only
/// as a rule's own top-level statement (its own doc), so this is the one placement the
/// configuration has.
fn ai_security_rule(name: &str, guardrails: Value) -> Value {
    let group = carrier_group();
    json!({
        "Name": name,
        "Priority": 0,
        "Statement": {
            "ManagedRuleGroupStatement": {
                "VendorName": group.vendor_name,
                "Name": group.name,
                "ManagedRuleGroupConfigs": [{
                    "AWSManagedRulesAISecurityRuleSet": { "BedrockGuardrails": guardrails }
                }],
            }
        },
        "OverrideAction": { "None": {} },
        "VisibilityConfig": visibility(name),
    })
}

/// One row: the `BedrockGuardrails` a request writes, and whether WAF accepts it.
struct Row {
    case: &'static str,
    /// The setting, as this row writes it.
    guardrails: Value,
    /// Whether exactly one alternative is named, which is what the service accepts.
    accepted: bool,
}

/// Every row of the table: the setting naming none of its alternatives, each one of
/// them on its own, each pair of them, and all three.
fn rows() -> Vec<Row> {
    let disable = || json!({ "Disable": {} });
    let request_only = || json!({ "ProtectRequestOnly": { "RoleArn": guardrails_role_arn() } });
    let request_and_response =
        || json!({ "ProtectRequestAndResponse": { "RoleArn": guardrails_role_arn() } });
    vec![
        Row {
            case: "BedrockGuardrails naming none of its alternatives",
            guardrails: json!({}),
            accepted: false,
        },
        Row {
            case: "BedrockGuardrails turning Amazon Bedrock Guardrails off",
            guardrails: disable(),
            accepted: true,
        },
        Row {
            case: "BedrockGuardrails inspecting requests only",
            guardrails: request_only(),
            accepted: true,
        },
        Row {
            case: "BedrockGuardrails inspecting requests and responses",
            guardrails: request_and_response(),
            accepted: true,
        },
        Row {
            case: "BedrockGuardrails naming Disable and ProtectRequestOnly",
            guardrails: json!({
                "Disable": {},
                "ProtectRequestOnly": { "RoleArn": guardrails_role_arn() },
            }),
            accepted: false,
        },
        Row {
            case: "BedrockGuardrails naming Disable and ProtectRequestAndResponse",
            guardrails: json!({
                "Disable": {},
                "ProtectRequestAndResponse": { "RoleArn": guardrails_role_arn() },
            }),
            accepted: false,
        },
        Row {
            case: "BedrockGuardrails naming both inspecting alternatives",
            guardrails: json!({
                "ProtectRequestOnly": { "RoleArn": guardrails_role_arn() },
                "ProtectRequestAndResponse": { "RoleArn": guardrails_role_arn() },
            }),
            accepted: false,
        },
        Row {
            case: "BedrockGuardrails naming all three alternatives",
            guardrails: json!({
                "Disable": {},
                "ProtectRequestOnly": { "RoleArn": guardrails_role_arn() },
                "ProtectRequestAndResponse": { "RoleArn": guardrails_role_arn() },
            }),
            accepted: false,
        },
    ]
}

/// The web ACL names one `ListWebACLs` page reports.
fn listed_names(page: &Value) -> Vec<String> {
    page["WebACLs"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["Name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// A `CreateWebACL` body carrying `rules`.
fn create_body(name: &str, rules: Value) -> Value {
    json!({
        "Name": name,
        "Scope": SCOPE,
        "DefaultAction": { "Allow": {} },
        "VisibilityConfig": visibility(name),
        "Rules": rules,
    })
}

/// `CreateWebACL` stores a rule whose configuration names exactly one alternative and
/// refuses one that names none or several, leaving nothing behind.
///
/// Every row runs on its own emulator under the same name, so the only difference
/// between a stored row and a refused one is the setting; an accepted row is read back
/// through `GetWebACL`, which is what shows the configuration was STORED rather than
/// accepted and dropped.
#[tokio::test]
async fn create_web_acl_judges_a_managed_rule_group_configuration_one_of() {
    for Row {
        case,
        guardrails,
        accepted,
    } in rows()
    {
        let waf = Waf::new();
        let name = "ai-security-acl";
        let rules = json!([ai_security_rule("ai-security", guardrails)]);

        if accepted {
            let created = waf.ok("CreateWebACL", create_body(name, rules.clone())).await;
            let id = created["Summary"]["Id"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: the create answers Summary.Id"))
                .to_string();
            let got = waf
                .ok("GetWebACL", json!({ "Name": name, "Scope": SCOPE, "Id": &id }))
                .await;
            assert_eq!(
                got["WebACL"]["Rules"], rules,
                "case {case:?}: the stored rule must read back verbatim, got {got}"
            );
        } else {
            let body = waf
                .refused(
                    "CreateWebACL",
                    create_body(name, rules),
                    INVALID_PARAMETER,
                    case,
                )
                .await;
            assert_invalid_parameter(&body, case);
            let page = waf.ok("ListWebACLs", json!({ "Scope": SCOPE })).await;
            assert!(
                !listed_names(&page).contains(&name.to_string()),
                "case {case:?}: a refused create must leave no web ACL named {name:?}, \
                 got {page}"
            );
        }
    }
}

/// `UpdateWebACL` judges the same setting, and a refused update leaves the stored web
/// ACL and its `LockToken` exactly as they were.
///
/// One emulator carries the whole table: the web ACL is created with an accepted
/// configuration, every refused row is then attempted against it, and the accepted
/// rows are applied in turn — so each row is observed against a document that already
/// holds a configuration of this kind.
#[tokio::test]
async fn update_web_acl_judges_it_and_a_refused_update_changes_nothing() {
    let waf = Waf::new();
    let name = "ai-security-acl";
    let stored = json!([ai_security_rule("ai-security", json!({ "Disable": {} }))]);
    let created = waf
        .ok("CreateWebACL", create_body(name, stored.clone()))
        .await;
    let id = created["Summary"]["Id"]
        .as_str()
        .expect("the create answers Summary.Id")
        .to_string();
    let mut lock = created["Summary"]["LockToken"]
        .as_str()
        .expect("the create answers Summary.LockToken")
        .to_string();

    let update_body = |lock: &str, rules: Value| {
        json!({
            "Name": name,
            "Scope": SCOPE,
            "Id": &id,
            "DefaultAction": { "Allow": {} },
            "VisibilityConfig": visibility(name),
            "LockToken": lock,
            "Rules": rules,
        })
    };

    for Row {
        case,
        guardrails,
        accepted,
    } in rows()
    {
        let rules = json!([ai_security_rule("ai-security", guardrails)]);
        if accepted {
            let updated = waf.ok("UpdateWebACL", update_body(&lock, rules.clone())).await;
            let next = updated["NextLockToken"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: the update answers NextLockToken"))
                .to_string();
            assert_ne!(
                next, lock,
                "case {case:?}: an applied update must rotate the lock token, got {updated}"
            );
            lock = next;
            let got = waf
                .ok("GetWebACL", json!({ "Name": name, "Scope": SCOPE, "Id": &id }))
                .await;
            assert_eq!(
                got["WebACL"]["Rules"], rules,
                "case {case:?}: the applied update must store the rule verbatim, got {got}"
            );
        } else {
            let body = waf
                .refused(
                    "UpdateWebACL",
                    update_body(&lock, rules),
                    INVALID_PARAMETER,
                    case,
                )
                .await;
            assert_invalid_parameter(&body, case);
            let got = waf
                .ok("GetWebACL", json!({ "Name": name, "Scope": SCOPE, "Id": &id }))
                .await;
            assert_eq!(
                got["LockToken"].as_str(),
                Some(lock.as_str()),
                "case {case:?}: a refused update must leave the lock token where it was, \
                 got {got}"
            );
        }
    }
}

/// `CheckCapacity` judges the setting before it prices anything: a rule list WAF would
/// refuse to store is not one it quotes a price for either, and a configuration that
/// names exactly one alternative is priced at the carrier group's published capacity —
/// the price of a statement that runs that group, because nothing prices a
/// `ManagedRuleGroupConfigs` setting.
#[tokio::test]
async fn check_capacity_judges_it_before_it_prices_the_rules() {
    let waf = Waf::new();
    for Row {
        case,
        guardrails,
        accepted,
    } in rows()
    {
        let rules = json!([ai_security_rule("ai-security", guardrails)]);
        let request = json!({ "Scope": SCOPE, "Rules": rules });
        if accepted {
            let priced = waf.ok("CheckCapacity", request).await;
            assert_eq!(
                priced["Capacity"].as_i64(),
                Some(carrier_group().capacity),
                "case {case:?}: expected the carrier group's published capacity {}, got \
                 {priced}",
                carrier_group().capacity
            );
        } else {
            let body = waf
                .refused("CheckCapacity", request, INVALID_PARAMETER, case)
                .await;
            assert_invalid_parameter(&body, case);
        }
    }
}
