// SPDX-License-Identifier: CC0-1.0

//! The ONE reading every organization-wide member of this service is paired with
//! its `ruleType` by.
//!
//! The rule under test: a member the model documents as required when `ruleType`
//! is `OrganizationRule` and as not to be specified for the account rule type is
//! refused in BOTH directions — absent from an organization-wide request, and
//! present on a request of any other rule type — and served in neither. The two
//! members documented that way are `organizationScope` on the preview requests
//! ("This parameter is required when `ruleType` is `OrganizationRule`. Don't
//! specify it when `ruleType` is `AccountRule`.", from
//! `smithy_query(query="doc",shape="ListAutomationRulePreviewRequest",member="organizationScope")`
//! and the same sentence on `ListAutomationRulePreviewSummariesRequest`) and
//! `organizationConfiguration` on the rule write requests ("Required for
//! OrganizationRule type", from
//! `smithy_query(query="doc",shape="CreateAutomationRuleRequest",member="organizationConfiguration")`).
//!
//! The table below drives the rule over every operation that takes one of those
//! members in its request — both previews and the create — and the rows differ
//! along what the rule generalises over: which member is judged, which of the
//! two `RuleType` values it is sent with, whether the member is present at all,
//! and the form a present member arrives in (carrying no list, naming one
//! account, naming several, naming organizational units, or excluding accounts).
//! An update is judged on the pair it MERGES into rather than on the members it
//! carries, which [`crate::organization_configuration_rule_type`] drives through
//! the same check.
//!
//! Every call goes over the wire — an awsJson1_0 `POST /` through the same
//! router the emulator binary mounts — through the harness
//! `automation_rule_lifecycle` owns, so nothing reaches into the store.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::ops::types::{
    RULE_APPLY_ORDER_VALUES, RULE_TYPE_VALUES,
};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;

use crate::automation_rule_lifecycle::{call, emulator, error_code, minimal_rule};
use crate::error_payloads::{constraint_report, error_message};

/// The rule type an organization-wide member belongs to. The other value of the
/// model's `RuleType` is read from the generated `RULE_TYPE_VALUES`, so the table
/// spans the modelled set rather than a list spelled here.
const ORGANIZATION_RULE: &str = "OrganizationRule";

/// What a request of the organization rule type carrying none of the member is
/// refused with.
const MEMBER_REQUIRED: &str = "Member is required for the OrganizationRule rule type";

/// What a request carrying the member outside that rule type is refused with.
const MEMBER_ONLY_FOR_ORGANIZATION_RULES: &str =
    "Member is valid only for the OrganizationRule rule type";

/// A second, member account id in the `AccountId` form (`^[0-9]{12}$`), for the
/// forms that name more than the caller's own account.
const MEMBER_ACCOUNT: &str = "777788889999";

/// An organization ROOT id and an organizational unit id, in the two forms
/// `OrganizationalUnitId` admits
/// (`^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`, from
/// `smithy_query(query="shape",shape="OrganizationalUnitId")`).
const ROOT_ID: &str = "r-ab12";
const ORGANIZATIONAL_UNIT_ID: &str = "ou-ab12-11111111";

/// What one request shape is judged to be.
#[derive(Debug)]
enum Verdict {
    /// The pair is one the service reads, so the call is served.
    Served,
    /// The pair cannot be read, so the call is refused with
    /// `InvalidParameterValueException` (HTTP 400) reporting `requirement` on
    /// the member.
    Refused(&'static str),
}

/// One row: the operation to call, the request, and the verdict it must reach.
struct Row {
    case: String,
    operation: &'static str,
    /// The member the verdict names, which is the member the row is about.
    member: &'static str,
    request: Value,
    verdict: Verdict,
}

/// The verdict a request of `rule_type` reaches when the member it is paired
/// with is present (or not): the rule, applied to one pair.
fn verdict_for(rule_type: &str, present: bool) -> Verdict {
    match (rule_type == ORGANIZATION_RULE, present) {
        (true, false) => Verdict::Refused(MEMBER_REQUIRED),
        (false, true) => Verdict::Refused(MEMBER_ONLY_FOR_ORGANIZATION_RULES),
        _ => Verdict::Served,
    }
}

/// Every form an `organizationScope` arrives in, as `(case, member)`.
///
/// The forms are built from the four members the model gives `OrganizationScope`
/// (`smithy_query(query="shape",shape="OrganizationScope")`: `accountIds`,
/// `organizationalUnitIds`, `excludedAccountIds` and
/// `excludedOrganizationalUnitIds`), each list at a size the model admits
/// (`length(min: 1, …)`). `Value::Null` is the request that carries no scope
/// member at all.
fn scope_forms() -> Vec<(&'static str, Value)> {
    let caller = state::caller_account_id();
    vec![
        ("no organizationScope member at all", Value::Null),
        ("a scope including nothing", json!({})),
        (
            "a scope naming one account",
            json!({"accountIds": [caller.clone()]}),
        ),
        (
            "a scope naming two accounts",
            json!({"accountIds": [caller.clone(), MEMBER_ACCOUNT]}),
        ),
        (
            "a scope naming an organization root",
            json!({"organizationalUnitIds": [ROOT_ID]}),
        ),
        (
            "a scope naming an organizational unit and excluding an account",
            json!({
                "organizationalUnitIds": [ORGANIZATIONAL_UNIT_ID],
                "excludedAccountIds": [MEMBER_ACCOUNT],
            }),
        ),
        (
            "a scope excluding an organizational unit only",
            json!({"excludedOrganizationalUnitIds": [ORGANIZATIONAL_UNIT_ID]}),
        ),
    ]
}

/// Every form an `organizationConfiguration` arrives in, as `(case, member)`.
///
/// Built from the members the model gives `OrganizationConfiguration`
/// (`smithy_query(query="shape",shape="OrganizationConfiguration")`), with the
/// apply order taking every value of `RuleApplyOrder` (the generated
/// `RULE_APPLY_ORDER_VALUES`). Every account list names the CALLER's own
/// account, which every caller may automate in, so what a row is judged on is
/// the pairing and not the association gate `organization_rule_scope_gate`
/// covers.
fn configuration_forms() -> Vec<(String, Value)> {
    let caller = state::caller_account_id();
    let mut forms = vec![
        (
            "no organizationConfiguration member at all".to_string(),
            Value::Null,
        ),
        (
            "a configuration carrying neither member".to_string(),
            json!({}),
        ),
        (
            "a configuration naming one account".to_string(),
            json!({"accountIds": [caller.clone()]}),
        ),
    ];
    for order in RULE_APPLY_ORDER_VALUES {
        forms.push((
            format!("a configuration with the {order} apply order"),
            json!({"ruleApplyOrder": order, "accountIds": [caller.clone()]}),
        ));
    }
    forms
}

/// The whole table: each member, on each operation that takes it, crossed with
/// both rule types and every form the member arrives in.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();

    // `organizationScope`, on both operations that read a preview selection.
    for operation in [
        "ListAutomationRulePreview",
        "ListAutomationRulePreviewSummaries",
    ] {
        for rule_type in RULE_TYPE_VALUES {
            for (form, scope) in scope_forms() {
                let mut request = json!({
                    "ruleType": rule_type,
                    "recommendedActionTypes": ["UpgradeEbsVolumeType"],
                });
                if !scope.is_null() {
                    request["organizationScope"] = scope.clone();
                }
                rows.push(Row {
                    case: format!("{operation}: a {rule_type} preview with {form}"),
                    operation,
                    member: "organizationScope",
                    request,
                    verdict: verdict_for(rule_type, !scope.is_null()),
                });
            }
        }
    }

    // `organizationConfiguration`, on the operation that writes a rule from the
    // members it carries.
    for rule_type in RULE_TYPE_VALUES {
        for (index, (form, configuration)) in configuration_forms().into_iter().enumerate() {
            let mut request = minimal_rule(&format!(
                "pairing-{}-{index}",
                rule_type.to_ascii_lowercase()
            ));
            request["ruleType"] = json!(rule_type);
            if !configuration.is_null() {
                request["organizationConfiguration"] = configuration.clone();
            }
            rows.push(Row {
                case: format!("CreateAutomationRule: a {rule_type} with {form}"),
                operation: "CreateAutomationRule",
                member: "organizationConfiguration",
                request,
                verdict: verdict_for(rule_type, !configuration.is_null()),
            });
        }
    }

    rows
}

/// Every organization-wide member of this service is paired with the rule type
/// in both directions: the type cannot be read without the member, the member
/// cannot be sent with another type, and each refusal reports that member with
/// the one wording, whichever operation received the request.
#[tokio::test]
async fn every_organization_wide_member_is_paired_with_the_rule_type_in_both_directions() {
    let router = emulator();

    for row in rows() {
        let case = row.case.as_str();
        let (status, body) = call(&router, row.operation, &row.request).await;
        match row.verdict {
            Verdict::Served => assert_eq!(
                status, 200,
                "case {case:?}: the pair the service reads must be served, got {status} and {body}"
            ),
            Verdict::Refused(requirement) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} and {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "InvalidParameterValueException",
                    "case {case:?}: expected InvalidParameterValueException, got {body}"
                );
                let expected = constraint_report(row.member, requirement);
                assert_eq!(
                    error_message(&body),
                    expected,
                    "case {case:?}: expected message {expected:?}, got {:?}",
                    error_message(&body)
                );
            }
        }
    }
}

/// The refusal is the SAME one whichever operation the member reached, so the
/// two previews cannot drift apart over it and neither can drift from the rule
/// write path: a request of the organization rule type carrying none of its
/// member is refused with the required-member report by all three, each naming
/// its own member and echoing nothing else of the request.
#[tokio::test]
async fn the_required_member_refusal_is_one_report_across_every_operation() {
    let router = emulator();
    let preview = json!({
        "ruleType": ORGANIZATION_RULE,
        "recommendedActionTypes": ["UpgradeEbsVolumeType"],
        "criteria": {"region": [{"comparison": "StringEquals", "values": ["us-east-1"]}]},
    });
    let mut create = minimal_rule("pairing-required");
    create["ruleType"] = json!(ORGANIZATION_RULE);

    let calls: [(&str, &str, &Value); 3] = [
        (
            "ListAutomationRulePreview",
            "organizationScope",
            &preview,
        ),
        (
            "ListAutomationRulePreviewSummaries",
            "organizationScope",
            &preview,
        ),
        (
            "CreateAutomationRule",
            "organizationConfiguration",
            &create,
        ),
    ];

    for (operation, member, request) in calls {
        let case = format!("{operation} with no {member}");
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} and {body}"
        );
        let expected = constraint_report(member, MEMBER_REQUIRED);
        let message = error_message(&body);
        assert_eq!(
            message, expected,
            "case {case:?}: expected message {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains("us-east-1") && !message.contains("UpgradeEbsVolumeType"),
            "case {case:?}: the refusal must echo no request value, got {message:?}"
        );
    }
}
