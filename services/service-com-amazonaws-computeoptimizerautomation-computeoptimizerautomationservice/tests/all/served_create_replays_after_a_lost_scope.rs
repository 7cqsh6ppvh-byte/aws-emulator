// SPDX-License-Identifier: CC0-1.0

//! WHEN the standing gate on a tokened create is judged, relative to the
//! client-token ledger.
//!
//! The rule under test: a request whose client token the ledger already holds
//! for the same parameters is a RETRY of a call the service performed, so it is
//! answered with what that call produced and nothing is performed again —
//! "A unique identifier to ensure idempotency of the request"
//! (`smithy_query(query="doc",shape="CreateAutomationRuleInput",member="clientToken")`).
//! A gate that only governs PERFORMING the call — the caller's standing in the
//! accounts the rule would apply its actions in, which an association grants and
//! a disassociation or an organization enrollment configuration takes away — is
//! therefore judged after the ledger, exactly where this service's other tokened
//! writes and initiations judge standing (`UpdateAutomationRule`,
//! `StartAutomationEvent`, `RollbackAutomationEvent`). Only the service-wide
//! enrollment gate, which decides whether the service acts for this caller at
//! all, stands ahead of the ledger.
//!
//! The rows below span what the rule generalises over: how the standing was lost
//! (a disassociation, an organization enrollment configuration in the mode that
//! forbids organization rules, and both), how many accounts the scope names (one,
//! three, and the fifty `OrganizationConfigurationAccountIds` allows), where the
//! account that loses its standing sits in that list (only, first, middle, last,
//! all of them), whether the caller's own account is among them, and which
//! `RuleApplyOrder` the configuration carries.
//!
//! Each row also drives the two answers the rule does NOT change: the same body
//! under a FRESH token is still refused 403 by the gate, and the same token with
//! different parameters is still answered 409.
//!
//! Every call goes over the wire — an awsJson1_0 `POST /` through the same
//! router the emulator binary mounts — through the harness
//! `automation_rule_lifecycle` owns, so nothing reaches into the store.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator, member, minimal_rule, string_member,
};
use crate::member_account_association_gate::assert_access_denied;
// The account lists and the configuration form are the ones the suite about the
// scope gate itself already builds, rather than a second copy of them.
use crate::organization_rule_scope_gate::{member_ids, rule_count, scope_configuration};

/// The `OrganizationRuleMode` that does NOT permit organization rules to apply
/// to an account, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")`. Such a
/// configuration "take[s] precedence over settings made by `AssociateAccounts`
/// and `DisassociateAccounts`", so storing one is the second way the standing an
/// association granted goes away.
const RULE_MODE_NONE_ALLOWED: &str = "NoneAllowed";

/// The `RuleApplyOrder` values a configuration can carry, from
/// `smithy_query(query="shape",shape="RuleApplyOrder")`.
const RULE_APPLY_ORDERS: [&str; 2] = ["BeforeAccountRules", "AfterAccountRules"];

/// How a row takes away the standing the served create was judged under.
#[derive(Debug)]
enum Revoke {
    /// `DisassociateAccounts` over the accounts it names.
    Disassociation(Vec<String>),
    /// A `NoneAllowed` organization enrollment configuration on each account it
    /// names.
    Configuration(Vec<String>),
}

/// A row of the table.
struct Row {
    case: &'static str,
    /// The accounts the rule's configuration is scoped to.
    scope: Vec<String>,
    /// The `ruleApplyOrder` the configuration carries.
    apply_order: &'static str,
    /// What happens to the scope's standing between the served create and its
    /// retry.
    revoke: Vec<Revoke>,
}

fn rows() -> Vec<Row> {
    let caller = state::caller_account_id();
    let three = member_ids(3201, 3);
    // The model allows `OrganizationConfigurationAccountIds` at length 1..=50,
    // and `AssociateAccounts` takes up to `state::MAX_ACCOUNT_IDS_PER_REQUEST`
    // ids, so the largest list the model admits is arranged in one call.
    let fifty = member_ids(3300, state::MAX_ACCOUNT_IDS_PER_REQUEST);
    let last_of_fifty = fifty.last().cloned().expect("the list is not empty");
    let both = member_ids(3701, 1);

    vec![
        Row {
            case: "one-member-disassociated",
            scope: member_ids(3101, 1),
            apply_order: RULE_APPLY_ORDERS[0],
            revoke: vec![Revoke::Disassociation(member_ids(3101, 1))],
        },
        Row {
            // Not in first place: the scope is judged account by account, so the
            // one that loses its standing sits in the middle.
            case: "three-members-middle-one-disassociated",
            scope: three.clone(),
            apply_order: RULE_APPLY_ORDERS[1],
            revoke: vec![Revoke::Disassociation(vec![three[1].clone()])],
        },
        Row {
            case: "three-members-all-disassociated",
            scope: member_ids(3401, 3),
            apply_order: RULE_APPLY_ORDERS[0],
            revoke: vec![Revoke::Disassociation(member_ids(3401, 3))],
        },
        Row {
            case: "caller-and-one-member-the-member-disassociated",
            scope: std::iter::once(caller.clone())
                .chain(member_ids(3501, 1))
                .collect(),
            apply_order: RULE_APPLY_ORDERS[1],
            revoke: vec![Revoke::Disassociation(member_ids(3501, 1))],
        },
        Row {
            case: "one-member-in-the-none-allowed-mode",
            scope: member_ids(3601, 1),
            apply_order: RULE_APPLY_ORDERS[0],
            revoke: vec![Revoke::Configuration(member_ids(3601, 1))],
        },
        Row {
            // Both ways of losing the standing, over the same account.
            case: "one-member-disassociated-and-then-configured",
            scope: both.clone(),
            apply_order: RULE_APPLY_ORDERS[0],
            revoke: vec![
                Revoke::Disassociation(both.clone()),
                Revoke::Configuration(both),
            ],
        },
        Row {
            case: "fifty-members-the-last-one-disassociated",
            scope: fifty.clone(),
            apply_order: RULE_APPLY_ORDERS[1],
            revoke: vec![Revoke::Disassociation(vec![last_of_fifty])],
        },
        Row {
            case: "fifty-members-the-first-one-configured",
            scope: fifty.clone(),
            apply_order: RULE_APPLY_ORDERS[0],
            revoke: vec![Revoke::Configuration(vec![fifty[0].clone()])],
        },
    ]
}

/// A create request for an `OrganizationRule` scoped to `scope`, carrying
/// `client_token`.
fn create_request(name: &str, scope: &[String], apply_order: &str, client_token: &str) -> Value {
    let mut request = minimal_rule(name);
    request["ruleType"] = json!("OrganizationRule");
    request["organizationConfiguration"] = scope_configuration(apply_order, Some(scope));
    request["clientToken"] = json!(client_token);
    request
}

/// Associate every member account in `scope` over the wire — the standing the
/// create is served under. The calling account is nobody's associated member, so
/// it is not named in the request.
async fn associate_scope(router: &MultiServiceRouter, scope: &[String], case: &str) {
    let members: Vec<&String> = scope
        .iter()
        .filter(|account_id| **account_id != state::caller_account_id())
        .collect();
    if members.is_empty() {
        return;
    }
    call_ok(
        router,
        "AssociateAccounts",
        &json!({"accountIds": members}),
        case,
    )
    .await;
}

/// Run a row's revocations over the wire, so the retry is judged on standing
/// some call actually took away.
async fn revoke(router: &MultiServiceRouter, steps: &[Revoke], case: &str) {
    for step in steps {
        match step {
            Revoke::Disassociation(accounts) => {
                call_ok(
                    router,
                    "DisassociateAccounts",
                    &json!({"accountIds": accounts}),
                    case,
                )
                .await;
            }
            Revoke::Configuration(accounts) => {
                for account_id in accounts {
                    call_ok(
                        router,
                        "PutOrganizationEnrollmentConfiguration",
                        &json!({
                            "target": {"accountId": account_id},
                            "organizationRuleMode": RULE_MODE_NONE_ALLOWED,
                        }),
                        case,
                    )
                    .await;
                }
            }
        }
    }
}

/// The retry of a create the service already served is answered with the rule
/// that create minted, even once the scope it was served under is no longer one
/// the caller may automate in — and the gate still refuses the same body under a
/// fresh token.
#[tokio::test]
async fn a_served_create_replays_once_its_scope_is_no_longer_reachable() {
    for row in rows() {
        let case = row.case;
        let router = emulator();
        associate_scope(&router, &row.scope, case).await;

        let token = format!("{case}-token");
        let request = create_request(case, &row.scope, row.apply_order, &token);
        let created = call_ok(&router, "CreateAutomationRule", &request, case).await;
        let rule_arn = string_member(&created, "ruleArn");

        revoke(&router, &row.revoke, case).await;

        // The IDENTICAL request again: the ledger recognises it, so it is
        // answered with the rule the first call minted, field for field.
        let (status, replayed) = call(&router, "CreateAutomationRule", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the retry of a served create must be replayed, got {status} \
             and {replayed}"
        );
        assert_eq!(
            replayed, created,
            "case {case:?}: the replay must answer with the rule the first call minted, \
             got {replayed}"
        );
        assert_eq!(
            rule_count(&router, case).await,
            1,
            "case {case:?}: the replay must mint no second rule"
        );

        // Read back through the implemented reader: the replay changed nothing
        // about the stored rule.
        let fetched = call_ok(
            &router,
            "GetAutomationRule",
            &json!({"ruleArn": rule_arn}),
            case,
        )
        .await;
        assert_eq!(
            member(&fetched, "organizationConfiguration"),
            member(&request, "organizationConfiguration"),
            "case {case:?}: the stored scope must stand as it was written, got {fetched}"
        );
        assert_eq!(
            member(&fetched, "ruleRevision").as_i64(),
            Some(state::INITIAL_RULE_REVISION),
            "case {case:?}: a replay is no update, so the revision stands, got {fetched}"
        );

        // The gate is still the gate: the same body under a token the ledger
        // does not hold asks the service to mint a SECOND rule over a scope the
        // caller may no longer automate in, and is refused — storing nothing.
        let mut fresh = request.clone();
        fresh["clientToken"] = json!(format!("{token}-fresh"));
        assert_access_denied(
            call(&router, "CreateAutomationRule", &fresh).await,
            &format!("{case}: under a fresh token"),
        );
        assert_eq!(
            rule_count(&router, case).await,
            1,
            "case {case:?}: the refused create must store nothing"
        );

        // And the ledger still judges the parameters: the same token with a
        // different body is the idempotency mismatch, not the gate's refusal.
        let mut mismatched = request.clone();
        mismatched["name"] = json!(format!("{case}-other"));
        assert_refused(
            call(&router, "CreateAutomationRule", &mismatched).await,
            409,
            "IdempotentParameterMismatchException",
            &format!("{case}: under the same token with other parameters"),
        );
    }
}

/// The replay answers from the STORE, so a retry whose minted rule has since
/// been deleted is answered by that rule's absence rather than by the standing
/// gate — the ledger is reached either way.
#[tokio::test]
async fn a_replayed_create_whose_rule_was_deleted_is_answered_by_its_absence() {
    let case = "deleted-then-retried";
    let router = emulator();
    let scope = member_ids(3801, 1);
    associate_scope(&router, &scope, case).await;

    let request = create_request(case, &scope, RULE_APPLY_ORDERS[0], "deleted-rule-token");
    let created = call_ok(&router, "CreateAutomationRule", &request, case).await;
    let rule_arn = string_member(&created, "ruleArn");
    call_ok(
        &router,
        "DeleteAutomationRule",
        &json!({"ruleArn": rule_arn, "ruleRevision": state::INITIAL_RULE_REVISION}),
        case,
    )
    .await;
    call_ok(
        &router,
        "DisassociateAccounts",
        &json!({"accountIds": scope}),
        case,
    )
    .await;

    let (status, body) = call(&router, "CreateAutomationRule", &request).await;
    assert_refused(
        (status, body.clone()),
        404,
        "ResourceNotFoundException",
        case,
    );
    assert_eq!(
        string_member(&body, "message"),
        state::RESOURCE_NOT_FOUND_MESSAGE,
        "case {case:?}: the absence must carry this service's not-found wording, got {body}"
    );
}

/// The service-wide enrollment gate stays AHEAD of the ledger: a retry made
/// while the account is opted out is refused, because an account that is not
/// opted in gets no answer from this service at all — and once it is opted back
/// in the same retry is replayed.
#[tokio::test]
async fn a_retry_by_an_opted_out_account_is_refused_before_the_ledger() {
    let case = "opted-out-retry";
    let router = emulator();
    let scope = member_ids(3901, 1);
    associate_scope(&router, &scope, case).await;

    let request = create_request(case, &scope, RULE_APPLY_ORDERS[0], "opted-out-token");
    let created = call_ok(&router, "CreateAutomationRule", &request, case).await;

    call_ok(
        &router,
        "DisassociateAccounts",
        &json!({"accountIds": scope}),
        case,
    )
    .await;
    call_ok(
        &router,
        "UpdateEnrollmentConfiguration",
        &json!({"status": "Inactive"}),
        case,
    )
    .await;

    assert_refused(
        call(&router, "CreateAutomationRule", &request).await,
        403,
        "OptInRequiredException",
        case,
    );

    call_ok(
        &router,
        "UpdateEnrollmentConfiguration",
        &json!({"status": "Active"}),
        case,
    )
    .await;
    let (status, replayed) = call(&router, "CreateAutomationRule", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the retry is replayed once the account is opted back in, got {status} \
         and {replayed}"
    );
    assert_eq!(
        string_member(&replayed, "ruleArn"),
        string_member(&created, "ruleArn"),
        "case {case:?}: the replay must answer with the rule the first call minted, \
         got {replayed}"
    );
}
