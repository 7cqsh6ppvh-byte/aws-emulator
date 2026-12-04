// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the REJECTION both membership operations document
//! (`AssociateAccounts`, `DisassociateAccounts`).
//!
//! The rule under test: a membership request is refused when `accountIds` names
//! an account an organization enrollment configuration applies to — "Requests
//! that include an account to which an organization enrollment configuration
//! applies are rejected"
//! (`smithy_query(query="doc",shape="AssociateAccounts")` and the same sentence
//! on `DisassociateAccounts`) — because such a configuration "take[s] precedence
//! over settings made by `AssociateAccounts` and `DisassociateAccounts`", so the
//! per-account setting those operations write would change nothing any reader
//! resolves. The refusal is of the WHOLE request: it stores nothing for any
//! account the request names, consumes no client token, and leaves what every
//! reader reports for those accounts exactly as it was. A request naming only
//! accounts no configuration applies to is served as before.
//!
//! The rows span what the rule generalises over: both membership operations,
//! both `OrganizationRuleMode` values a configuration can carry, where the
//! configured account sits in `accountIds` (alone, first, in the middle, last,
//! named twice), one configured account and two, an account that carries an
//! association and one that does not, the calling account's own id, and the
//! requests that name no configured account at all.
//!
//! Every case drives the service the way a client does — an awsJson1_0 `POST /`
//! through the same [`MultiServiceRouter`](smithy_server_runtime::MultiServiceRouter)
//! the emulator binary mounts — using the harness `automation_rule_lifecycle`
//! owns. What a refused call did NOT store is read where the handlers write it
//! (through the reader `account_association` owns), and what the readers report
//! is read back over the wire.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use super::account_association::stored_enrollment;
use super::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator_with_engine, member, string_member,
};

/// Member account ids in the modelled `AccountId` form (`^[0-9]{12}$`) that are
/// not the calling account.
const MEMBER_A: &str = "111111111111";
const MEMBER_B: &str = "222222222222";
const MEMBER_C: &str = "333333333333";

/// The two operations the rejection is documented on
/// (`smithy_query(query="digest")`), spelled out so a rule implemented in only
/// one of them cannot make this suite pass.
const MEMBERSHIP_OPERATIONS: [&str; 2] = ["AssociateAccounts", "DisassociateAccounts"];

/// The `OrganizationRuleMode` values a configuration can carry, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")` — a configuration
/// APPLIES whichever of them it names.
const RULE_MODES: [&str; 2] = ["AnyAllowed", "NoneAllowed"];

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`).
const CONFIGURATION_TYPE: &str = "OrganizationRuleMode";

/// The `OrganizationRuleModeSourceType` of a target that carries the
/// configuration itself, from
/// `smithy_query(query="shape",shape="OrganizationRuleModeSourceType")`.
const SOURCE_APPLIED: &str = "Applied";

/// Store a configuration naming `mode` on the account `account_id`.
async fn put_configuration(router: &MultiServiceRouter, account_id: &str, mode: &str, case: &str) {
    call_ok(
        router,
        "PutOrganizationEnrollmentConfiguration",
        &json!({"target": {"accountId": account_id}, "organizationRuleMode": mode}),
        case,
    )
    .await;
}

/// Remove the configuration stored on the account `account_id`.
async fn delete_configuration(router: &MultiServiceRouter, account_id: &str, case: &str) {
    call_ok(
        router,
        "DeleteOrganizationEnrollmentConfiguration",
        &json!({
            "target": {"accountId": account_id},
            "configurationTypes": [CONFIGURATION_TYPE],
        }),
        case,
    )
    .await;
}

/// Associate `account_ids` over the wire, which is how a row reaches the state a
/// disassociation acts on.
async fn associate(router: &MultiServiceRouter, account_ids: &[&str], case: &str) {
    call_ok(
        router,
        "AssociateAccounts",
        &json!({"accountIds": account_ids}),
        case,
    )
    .await;
}

/// Everything the store holds for `account_id`, as a value a case can compare
/// before and after a call.
type StoredState = (String, Option<String>, Option<String>, Option<f64>);

/// The stored enrollment of every account in `account_ids`, read where the
/// handlers write it.
fn snapshot(engine: &Arc<engine::InMemoryEngine>, account_ids: &[&str]) -> Vec<StoredState> {
    account_ids
        .iter()
        .map(|account_id| {
            let stored = stored_enrollment(engine, account_id);
            (
                stored.status,
                stored.status_reason,
                stored.organization_rule_mode,
                stored.last_updated_timestamp.map(|at| at.as_secs_f64()),
            )
        })
        .collect()
}

/// The `message` an error body carries.
fn message_of(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The accountIds a membership response reports.
fn reported_account_ids(body: &Value) -> Vec<String> {
    let mut ids: Vec<String> = member(body, "accountIds")
        .as_array()
        .map(|ids| {
            ids.iter()
                .map(|id| id.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// One row: its case name, the accounts a configuration is stored on, the ids
/// the request names, and the account the refusal must be about (`None` when the
/// request names no configured account and is served).
type Row<'a> = (&'static str, Vec<&'a str>, Vec<&'a str>, Option<&'a str>);

/// A request that names an account a configuration applies to is refused with
/// `InvalidParameterValueException` (400) naming that account, whichever
/// membership operation it is, whichever rule mode the configuration carries and
/// wherever in `accountIds` the account sits — and the refused call stores
/// nothing for ANY account the request names. A request naming only accounts no
/// configuration applies to is served.
#[tokio::test]
async fn a_configured_account_is_refused_by_both_membership_operations() {
    let caller = state::caller_account_id();
    let caller_id: &str = &caller;
    let rows: Vec<Row<'_>> = vec![
        (
            "the-configured-account-alone",
            vec![MEMBER_A],
            vec![MEMBER_A],
            Some(MEMBER_A),
        ),
        (
            "the-configured-account-first",
            vec![MEMBER_A],
            vec![MEMBER_A, MEMBER_B, MEMBER_C],
            Some(MEMBER_A),
        ),
        (
            "the-configured-account-in-the-middle",
            vec![MEMBER_B],
            vec![MEMBER_A, MEMBER_B, MEMBER_C],
            Some(MEMBER_B),
        ),
        (
            "the-configured-account-last",
            vec![MEMBER_C],
            vec![MEMBER_A, MEMBER_B, MEMBER_C],
            Some(MEMBER_C),
        ),
        (
            "the-configured-account-named-twice",
            vec![MEMBER_B],
            vec![MEMBER_B, MEMBER_B],
            Some(MEMBER_B),
        ),
        (
            "two-configured-accounts",
            vec![MEMBER_B, MEMBER_C],
            vec![MEMBER_A, MEMBER_B, MEMBER_C],
            Some(MEMBER_B),
        ),
        (
            "two-configured-accounts-named-in-the-other-order",
            vec![MEMBER_B, MEMBER_C],
            vec![MEMBER_A, MEMBER_C, MEMBER_B],
            Some(MEMBER_C),
        ),
        // The calling account carries no configuration of its own — it is the
        // management account this emulator serves, which an organization
        // enrollment configuration can't be created for — so it is named here
        // BESIDE a configured account: the refusal is about that one.
        (
            "the-calling-account-beside-a-configured-account",
            vec![MEMBER_A],
            vec![caller_id, MEMBER_A],
            Some(MEMBER_A),
        ),
        (
            "no-configured-account-named",
            vec![MEMBER_A],
            vec![MEMBER_B, MEMBER_C],
            None,
        ),
        (
            "nothing-configured",
            Vec::new(),
            vec![MEMBER_A, MEMBER_B, MEMBER_C],
            None,
        ),
    ];

    for operation in MEMBERSHIP_OPERATIONS {
        for mode in RULE_MODES {
            for (row, configured, requested, refused_about) in &rows {
                let case = format!("{operation}/{mode}/{row}");
                // One fresh store per case, so each is judged on the state its
                // own calls put there.
                let (router, engine) = emulator_with_engine();

                // A disassociation acts on an association, so the accounts it
                // names are associated first — BEFORE any configuration is
                // stored, which is the only order in which an association can
                // be recorded at all.
                if operation == "DisassociateAccounts" {
                    associate(&router, requested, &case).await;
                }
                for account_id in configured {
                    put_configuration(&router, account_id, mode, &case).await;
                }

                let before = snapshot(&engine, requested);
                let answer = call(
                    &router,
                    operation,
                    &json!({"accountIds": requested.clone()}),
                )
                .await;

                match refused_about {
                    Some(account_id) => {
                        let message = message_of(&answer.1);
                        assert_refused(answer, 400, "InvalidParameterValueException", &case);
                        assert!(
                            message.contains(account_id),
                            "case {case:?}: the refusal must name the account it is about, got \
                             {message:?}"
                        );
                        assert!(
                            message.contains("accountIds"),
                            "case {case:?}: the refusal must name the member it is about, got \
                             {message:?}"
                        );
                        assert_eq!(
                            snapshot(&engine, requested),
                            before,
                            "case {case:?}: the refused call must store nothing for any account \
                             it names"
                        );
                    }
                    None => {
                        let (status, body) = answer;
                        assert_eq!(
                            status, 200,
                            "case {case:?}: no named account has a configuration applied, so the \
                             request is served, got {status} and {body}"
                        );
                        let mut expected: Vec<String> =
                            requested.iter().map(|id| (*id).to_string()).collect();
                        expected.sort();
                        expected.dedup();
                        assert_eq!(
                            reported_account_ids(&body),
                            expected,
                            "case {case:?}: every named account must be reported, got {body}"
                        );
                        let expected_mode = if operation == "AssociateAccounts" {
                            state::ORGANIZATION_RULE_MODE_ANY_ALLOWED
                        } else {
                            state::ORGANIZATION_RULE_MODE_NONE_ALLOWED
                        };
                        for account_id in requested {
                            let stored = stored_enrollment(&engine, account_id);
                            assert_eq!(
                                stored.reported_organization_rule_mode(),
                                expected_mode,
                                "case {case:?}: the served call must be recorded for \
                                 {account_id}, got {stored:?}"
                            );
                        }
                        // An account the request never named keeps the
                        // configuration stored on it.
                        for account_id in configured.iter().filter(|id| !requested.contains(id)) {
                            let listed = call_ok(
                                &router,
                                "ListOrganizationEnrollmentConfigurations",
                                &json!({"maxResults": 100}),
                                &case,
                            )
                            .await;
                            let target_ids: Vec<String> =
                                member(&listed, "organizationEnrollmentConfigurations")
                                    .as_array()
                                    .map(|rows| {
                                        rows.iter()
                                            .map(|row| string_member(row, "targetId"))
                                            .collect()
                                    })
                                    .unwrap_or_default();
                            assert!(
                                target_ids.iter().any(|id| id == account_id),
                                "case {case:?}: the configuration on {account_id} is untouched, \
                                 got {listed}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// The refusal is judged PER CALL against the configurations in place right
/// then, and it consumes no client token: the token a refused call carried is
/// still free afterwards for another request (a token the refusal had claimed
/// would answer `IdempotentParameterMismatchException`), and once the
/// configuration is gone the account the refusal was about is acted on
/// normally.
#[tokio::test]
async fn the_refusal_is_per_call_and_consumes_no_client_token() {
    for operation in MEMBERSHIP_OPERATIONS {
        let case = format!("{operation}/per-call");
        let (router, engine) = emulator_with_engine();
        let expected_mode = if operation == "AssociateAccounts" {
            state::ORGANIZATION_RULE_MODE_ANY_ALLOWED
        } else {
            state::ORGANIZATION_RULE_MODE_NONE_ALLOWED
        };

        // A disassociation acts on an association, so both accounts carry one
        // before any configuration is stored.
        if operation == "DisassociateAccounts" {
            associate(&router, &[MEMBER_A, MEMBER_B], &case).await;
        }
        put_configuration(&router, MEMBER_A, RULE_MODES[0], &case).await;

        assert_refused(
            call(
                &router,
                operation,
                &json!({"accountIds": [MEMBER_A], "clientToken": "membership-token-1"}),
            )
            .await,
            400,
            "InvalidParameterValueException",
            &case,
        );

        // The token the refused call carried names no request yet, so ANOTHER
        // request may use it; a token the refusal had recorded would answer 409
        // for this different account list.
        let other = call_ok(
            &router,
            operation,
            &json!({"accountIds": [MEMBER_B], "clientToken": "membership-token-1"}),
            &case,
        )
        .await;
        assert_eq!(
            reported_account_ids(&other),
            vec![MEMBER_B.to_string()],
            "case {case:?}: the refused call must leave its client token free, got {other}"
        );

        // Judged per call: with the configuration gone the account is acted on,
        // through the same association state a fresh request starts from.
        delete_configuration(&router, MEMBER_A, &case).await;
        if operation == "DisassociateAccounts" {
            associate(&router, &[MEMBER_A], &case).await;
        }
        let answer = call_ok(
            &router,
            operation,
            &json!({"accountIds": [MEMBER_A], "clientToken": "membership-token-2"}),
            &case,
        )
        .await;
        assert_eq!(
            reported_account_ids(&answer),
            vec![MEMBER_A.to_string()],
            "case {case:?}: the account must be acted on once no configuration applies, got \
             {answer}"
        );
        let stored = stored_enrollment(&engine, MEMBER_A);
        assert_eq!(
            stored.organization_rule_mode.as_deref(),
            Some(expected_mode),
            "case {case:?}: the call must be recorded where the handler writes it, got {stored:?}"
        );
    }
}

/// A refused disassociation leaves the organization's reach exactly where it
/// was: the account keeps reporting the configuration's mode as `Applied`, its
/// analysed actions stay in the management account's retrieval scope, and no
/// response ever claims the account was disassociated.
#[tokio::test]
async fn a_refused_disassociation_claims_nothing_and_changes_nothing() {
    let (router, _engine) = emulator_with_engine();

    // An associated member account whose analysed inventory the management
    // account can list.
    associate(&router, &[MEMBER_A], "arrange").await;
    let listed_before = call_ok(
        &router,
        "ListRecommendedActions",
        &json!({"filters": [{"name": "AccountId", "values": [MEMBER_A]}], "maxResults": 100}),
        "arrange",
    )
    .await;
    let actions_before = member(&listed_before, "recommendedActions")
        .as_array()
        .map(Vec::len)
        .unwrap_or_default();
    assert!(
        actions_before > 0,
        "case \"arrange\": the associated member account brings its analysed inventory, got \
         {listed_before}"
    );

    // A configuration that permits the organization's rules now applies to it.
    put_configuration(&router, MEMBER_A, RULE_MODES[0], "configure").await;

    let answer = call(
        &router,
        "DisassociateAccounts",
        &json!({"accountIds": [MEMBER_A]}),
    )
    .await;
    let message = message_of(&answer.1);
    assert_refused(
        answer,
        400,
        "InvalidParameterValueException",
        "refused-disassociation",
    );
    assert!(
        message.contains(MEMBER_A),
        "case \"refused-disassociation\": the refusal must name the account, got {message:?}"
    );

    // Every reader still reports the account as the configuration has it.
    let listed = call_ok(
        &router,
        "ListAccounts",
        &json!({"maxResults": 100}),
        "after-refusal",
    )
    .await;
    let account = member(&listed, "accounts")
        .as_array()
        .and_then(|accounts| {
            accounts
                .iter()
                .find(|account| string_member(account, "accountId") == MEMBER_A)
                .cloned()
        })
        .unwrap_or(Value::Null);
    assert_eq!(
        string_member(&account, "organizationRuleMode"),
        RULE_MODES[0],
        "case \"after-refusal\": the account keeps the configuration's mode, got {listed}"
    );
    assert_eq!(
        string_member(member(&account, "organizationRuleModeSource"), "sourceType"),
        SOURCE_APPLIED,
        "case \"after-refusal\": the mode still comes from the configuration, got {listed}"
    );

    let listed_after = call_ok(
        &router,
        "ListRecommendedActions",
        &json!({"filters": [{"name": "AccountId", "values": [MEMBER_A]}], "maxResults": 100}),
        "after-refusal",
    )
    .await;
    assert_eq!(
        member(&listed_after, "recommendedActions")
            .as_array()
            .map(Vec::len)
            .unwrap_or_default(),
        actions_before,
        "case \"after-refusal\": the refused removal left the retrieval scope unchanged, got \
         {listed_after}"
    );
}
