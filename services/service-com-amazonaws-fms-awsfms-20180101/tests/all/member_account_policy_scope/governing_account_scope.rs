// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ACCOUNT half of the administrative scope on a
//! policy: which accounts a stored policy applies to once the `AccountScope` of
//! the administrator in force is read.
//!
//! A child module of [`crate::member_account_policy_scope`], which owns the
//! policy-scope resolution these rows narrow and declares this file: this crate
//! roots its one test target at a hand-written `tests/all.rs`, so a suite that
//! belongs to an existing one is declared by that suite rather than beside it.
//!
//! Every test drives the service the way a client does — an awsJson1_1 `POST /`
//! through the wire harness in [`crate::policy_lifecycle`], with the
//! `X-Amz-Target` header and a SigV4 credential scope — so the whole
//! deserialize → handle → serialize walk runs and the assertions are about the
//! WIRE response.
//!
//! The rule under test is one sentence: the accounts a policy applies to are the
//! accounts of the policy's own scope that the administrative scope in force may
//! apply policies to, because an `AccountScope` "configures the accounts within
//! the administrator's Organizations organization that the specified Firewall
//! Manager administrator can apply policies to" — so a policy of that
//! administrator was never evaluated against an account its `AccountScope` does
//! not cover, whatever the policy's own `IncludeMap` or `ExcludeMap` names.
//!
//! That set is what every surface of a policy keyed by a member account reports
//! from, so the rule is asserted on all four: the page `ListComplianceStatus`
//! serves, and the (policy, member account) resolution of `GetComplianceDetail`,
//! `GetViolationDetails` and `GetProtectionStatus`.
//!
//! The rows below are the class the rule ranges over. One dimension is the
//! administrator's `AccountScope`: every form the model gives it — all accounts
//! enabled, a list of accounts, a list it excludes instead, and no account scope
//! at all — with the listed ids differing in length and digits, including an
//! `AWSAccountId` at the minimum length the model publishes. The other is the
//! policy's OWN scope: an `IncludeMap`, an `ExcludeMap`, and neither. What each
//! pair of rows expects is the intersection, computed from the two halves rather
//! than written out, so no row can bake in one recorded page.
//!
//! The narrowing is also asserted to happen on every READ: changing the
//! administrator's `AccountScope` moves accounts in and out of the policy's page
//! without the policy itself being written.

use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_fms_awsfms_20180101::state;
use smithy_server_runtime::MultiServiceRouter;

// The wire harness, the store seam, the organisation fixtures and the policy
// document builder live in one place each for this test target, so no two suites
// can drift in how a request is signed, the store is read or a policy is scoped.
use crate::admin_account_scopes::organization_status;
use crate::administrator_gated_operations::with_store;
use crate::compliance_status::associate;
use crate::policy_lifecycle::{call, emulator_with_engine, ACCOUNT};
use crate::policy_status_derivation::put_admin_scope_without_waiting;
use crate::protection_status::put_scoped_policy;

// The security-service type `GetProtectionStatus` reports for, and the modelled
// not-found assertion: both are the parent suite's, so the two halves of one
// resolution are read against the same policy type and hold the refusal to the
// same wording.
use super::{assert_not_found, SHIELD_ADVANCED};

/// The account associated as the organisation's DEFAULT administrator.
/// Deliberately NOT the calling account: the default administrator's scope is
/// the whole organisation and `PutAdminAccount` refuses to configure a scope for
/// it, so a test in which the CALLER holds a narrowed `AccountScope` has to
/// leave that role to another account.
const DEFAULT_ADMIN: &str = "100000000001";

/// Organisation accounts a stored policy names, so "all accounts" resolves to a
/// roster holding accounts beside the two administrators. The model constrains
/// `AWSAccountId` only to `^[0-9]+$` with length 1..1024, so these differ in
/// length and in digits — including an id at the MINIMUM length it publishes.
const ROSTER: &[&str] = &["222222222222", "333333333333", "7"];

/// One roster account, named so a row can mention it.
const SCOPED_ACCOUNT: &str = ROSTER[0];
/// A second roster account, of the same length and different digits.
const OTHER_ACCOUNT: &str = ROSTER[1];
/// The roster account at the minimum `AWSAccountId` length.
const SHORTEST_ACCOUNT: &str = ROSTER[2];

/// An `AWSAccountId` no scope of any row names and that no stored policy's maps
/// hold: an account of no organisation this store records.
const FOREIGN_ACCOUNT: &str = "999999999999";

/// A resource `GetViolationDetails` can be asked about, so the third reader can
/// be asked about a pair at all. Which resource is named does not matter to the
/// rule: the account is resolved before any resource is looked up.
const A_RESOURCE_ID: &str = "i-0123456789abcdef0";

/// Every account of the organisation these rows are read against: the two
/// administrators plus the [`ROSTER`].
fn organisation() -> Vec<&'static str> {
    let mut accounts = vec![DEFAULT_ADMIN, ACCOUNT];
    accounts.extend_from_slice(ROSTER);
    accounts
}

/// An `AdminScope` a delegated administrator can hold, carrying the
/// `AccountScope` under test and leaving the other two halves wide open — so a
/// row narrows the ACCOUNTS and nothing else, and the policies it is read
/// against stay in the administrator's policy-type and Region scope.
///
/// `None` is the scope that configures no `AccountScope` at all, which the model
/// allows and which grants the administrator no account.
fn admin_scope(account_scope: Option<Value>) -> Value {
    let mut scope = json!({
        "PolicyTypeScope": { "AllPolicyTypesEnabled": true },
        "RegionScope": { "AllRegionsEnabled": true },
    });
    if let Some(account_scope) = account_scope {
        scope["AccountScope"] = account_scope;
    }
    scope
}

/// Whether an `AccountScope` covers one account, as a row states its own
/// documented reading of it.
type Covers = fn(&str) -> bool;

/// One row of the administrative-scope dimension: the scope the calling account
/// holds, and which accounts it may apply policies to.
struct AccountScopeRow {
    name: &'static str,
    scope: Value,
    covers: Covers,
}

/// Every form the model gives an `AccountScope`, each with its own documented
/// reading of which accounts it covers.
fn account_scope_rows() -> Vec<AccountScopeRow> {
    vec![
        AccountScopeRow {
            name: "all-accounts-enabled",
            scope: admin_scope(Some(json!({ "AllAccountsEnabled": true }))),
            // "Allows the specified Firewall Manager administrator to manage all
            // accounts in the organization" (`AccountScope$AllAccountsEnabled`).
            covers: |_| true,
        },
        AccountScopeRow {
            name: "one-listed-account",
            scope: admin_scope(Some(json!({ "Accounts": [SCOPED_ACCOUNT] }))),
            // "If ExcludeSpecifiedAccounts is set to false, then the Firewall
            // Manager administrator can only apply policies to the accounts in
            // this list" (`AccountScope$Accounts`).
            covers: |account| account == SCOPED_ACCOUNT,
        },
        AccountScopeRow {
            name: "listed-accounts-of-differing-length",
            scope: admin_scope(Some(
                json!({ "Accounts": [SCOPED_ACCOUNT, SHORTEST_ACCOUNT] }),
            )),
            covers: |account| account == SCOPED_ACCOUNT || account == SHORTEST_ACCOUNT,
        },
        AccountScopeRow {
            name: "excluded-specified-accounts",
            scope: admin_scope(Some(json!({
                "Accounts": [SCOPED_ACCOUNT],
                "ExcludeSpecifiedAccounts": true,
            }))),
            // "If ExcludeSpecifiedAccounts is set to true, then the Firewall
            // Manager administrator can apply policies to all members of the
            // organization except for the accounts in this list"
            // (`AccountScope$Accounts`).
            covers: |account| account != SCOPED_ACCOUNT,
        },
        AccountScopeRow {
            name: "no-account-scope",
            scope: admin_scope(None),
            // A scope that configures no `AccountScope` has been granted no
            // account, so it covers none.
            covers: |_| false,
        },
    ]
}

/// One row of the policy dimension: the scope maps the stored policy carries,
/// and which accounts of the organisation the policy's OWN scope names.
struct PolicyScopeRow {
    name: &'static str,
    include: Option<Value>,
    exclude: Option<Value>,
    applies: Covers,
}

/// The policy scopes the rule is read against: an inclusion, an exclusion and
/// neither. A row names at most ONE of the two maps: "You can specify inclusions
/// or exclusions, but not both" (`Policy$IncludeMap` / `Policy$ExcludeMap`).
fn policy_scope_rows() -> Vec<PolicyScopeRow> {
    vec![
        PolicyScopeRow {
            name: "no-scope-maps",
            include: None,
            exclude: None,
            // "If you do not specify an IncludeMap, then Firewall Manager
            // applies the policy to all accounts except for those specified by
            // the ExcludeMap" (`Policy$IncludeMap`).
            applies: |_| true,
        },
        PolicyScopeRow {
            name: "included-accounts",
            include: Some(json!({ "ACCOUNT": [SCOPED_ACCOUNT, OTHER_ACCOUNT] })),
            exclude: None,
            applies: |account| account == SCOPED_ACCOUNT || account == OTHER_ACCOUNT,
        },
        PolicyScopeRow {
            name: "excluded-account",
            include: None,
            exclude: Some(json!({ "ACCOUNT": [OTHER_ACCOUNT] })),
            applies: |account| account != OTHER_ACCOUNT,
        },
    ]
}

/// The accounts the rule says a policy applies to under one pair of rows: the
/// organisation accounts the policy's own scope names that the administrative
/// scope in force also covers, in the ascending account-id order every page of
/// this service is served in.
fn expected(scope_row: &AccountScopeRow, policy_row: &PolicyScopeRow) -> Vec<String> {
    narrowed(policy_row.applies, scope_row.covers)
}

/// [`expected`] from the two halves directly, so a step that changes only the
/// administrative scope states its expectation the way a row does.
fn narrowed(applies: Covers, covers: Covers) -> Vec<String> {
    let mut accounts: Vec<String> = organisation()
        .into_iter()
        .filter(|account| applies(account) && covers(account))
        .map(str::to_string)
        .collect();
    accounts.sort();
    accounts
}

/// One step of the re-read sequence: the `AccountScope` the administrator is
/// moved to, and which accounts it covers once it is in force.
struct ScopeStep {
    name: &'static str,
    account_scope: Value,
    covers: Covers,
}

/// Onboard the CALLING account as a delegated administrator holding `scope`,
/// which is the only way the scope governing its policies is narrowed, and wait
/// for the onboarding the call started to complete.
///
/// The wait is part of the step, not a convenience: an onboarded
/// administrator's `AdminScope` is in force only once its `OrganizationStatus`
/// has reached `ONBOARDING_COMPLETE`, the status in which the account "can
/// perform actions on the resources defined in their AdminScope"
/// (`AdminAccountSummary$Status`).
/// The write is the sibling scope suite's one writer, so the two suites cannot
/// drift in how an administrator is onboarded; the wait is this suite's, because
/// it polls the service's own read for the condition instead of sleeping out the
/// span the service chose.
async fn onboard_caller(router: &MultiServiceRouter, case: &str, scope: &Value) {
    put_admin_scope_without_waiting(router, case, scope).await;
    wait_until_in_force(router, case).await;
}

/// Wait for the CONDITION the step depends on — the caller's own administrative
/// scope being in force — by asking the service's own read for it until it
/// answers `ONBOARDING_COMPLETE`, rather than for a span of the clock.
async fn wait_until_in_force(router: &MultiServiceRouter, case: &str) {
    let complete = organization_status("ONBOARDING_COMPLETE");
    // Generous: the service's own onboarding span is a fraction of this, so a
    // loaded host cannot turn a completed onboarding into a failure.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (status, body) =
            call(router, "GetAdminScope", &json!({ "AdminAccount": ACCOUNT })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetAdminScope to answer 200, got {status} with {body}"
        );
        if body["Status"].as_str() == Some(complete) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the administrator's onboarding never reached {complete}, the last \
             GetAdminScope reported {body}"
        );
        sleep(Duration::from_millis(20));
    }
}

/// A fresh emulator holding the organisation these rows are read against: its
/// default administrator, the [`ROSTER`] a stored policy contributes, the
/// calling account onboarded as a delegated administrator with `scope` in force,
/// and one Shield Advanced policy carrying `policy_row`'s scope maps.
///
/// Returns the router, the shared engine and that policy's `PolicyId`.
async fn seeded(
    case: &str,
    scope: &Value,
    policy_row: &PolicyScopeRow,
) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>, String) {
    // A fresh emulator per row, so one row's accounts cannot join another row's
    // organisation.
    let (router, engine) = emulator_with_engine();
    associate(&router, DEFAULT_ADMIN).await;
    seed_roster(&router).await;
    onboard_caller(&router, case, scope).await;
    let policy_id = put_scoped_policy(
        &router,
        policy_row.name,
        SHIELD_ADVANCED,
        policy_row.include.clone(),
        policy_row.exclude.clone(),
    )
    .await;
    (router, engine, policy_id)
}

/// The organisation accounts beside the two administrators, contributed the way
/// this store learns of a member account: a stored policy that names them.
async fn seed_roster(router: &MultiServiceRouter) {
    put_scoped_policy(
        router,
        "organisation-roster",
        "WAFV2",
        Some(json!({ "ACCOUNT": ROSTER })),
        None,
    )
    .await;
}

/// The `MemberAccount` of each `PolicyComplianceStatus` entry of one page, in
/// the order they were served.
fn served_accounts(case: &str, body: &Value) -> Vec<String> {
    body["PolicyComplianceStatusList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no PolicyComplianceStatusList in {body}"))
        .iter()
        .map(|entry| {
            entry["MemberAccount"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: an entry carries no MemberAccount: {entry}")
                })
                .to_string()
        })
        .collect()
}

/// The accounts `ListComplianceStatus` reports for one policy.
async fn compliance_page(router: &MultiServiceRouter, case: &str, policy_id: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "ListComplianceStatus",
        &json!({ "PolicyId": policy_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListComplianceStatus to answer 200, got {status} with {body}"
    );
    assert!(
        body["NextToken"].is_null(),
        "case {case:?}: the whole scope fits one page, so it must carry no NextToken, got {body}"
    );
    served_accounts(case, &body)
}

/// The rule, on the page `ListComplianceStatus` serves: one entry per account of
/// the policy's own scope that the administrator's `AccountScope` covers — and
/// none for the accounts it does not, however the policy's own maps name them.
#[tokio::test]
async fn the_compliance_page_is_the_policy_scope_the_account_scope_in_force_covers() {
    for scope_row in account_scope_rows() {
        for policy_row in policy_scope_rows() {
            let case = format!("{}/{}", scope_row.name, policy_row.name);
            let (router, engine, policy_id) = seeded(&case, &scope_row.scope, &policy_row).await;
            let want = expected(&scope_row, &policy_row);

            let served = compliance_page(&router, &case, &policy_id).await;
            assert_eq!(
                served, want,
                "case {case:?}: expected the compliance page to report {want:?}, got {served:?}"
            );

            // A reporting read leaves the store exactly as it was, so the next
            // caller is served the same page and no evaluation was invented for
            // the accounts it left out.
            let again = compliance_page(&router, &case, &policy_id).await;
            assert_eq!(
                again, want,
                "case {case:?}: repeating the read must answer {want:?}, got {again:?}"
            );
            let violations = with_store(&engine, |store| store.policy_violations.len());
            assert_eq!(
                violations, 0,
                "case {case:?}: the read must record no violation, got {violations}"
            );
        }
    }
}

/// The same rule, on every reader of a (policy, member account) pair: an account
/// the narrowed scope holds is reported, and one it does not is the modelled
/// not-found — on all three readers alike, so the answer cannot depend on which
/// surface of the policy was asked.
#[tokio::test]
async fn every_member_account_reader_agrees_with_the_account_scope_in_force() {
    for scope_row in account_scope_rows() {
        for policy_row in policy_scope_rows() {
            let case = format!("{}/{}", scope_row.name, policy_row.name);
            let (router, _engine, policy_id) = seeded(&case, &scope_row.scope, &policy_row).await;
            let want = expected(&scope_row, &policy_row);

            for account in organisation().into_iter().chain([FOREIGN_ACCOUNT]) {
                let row = format!("{case}/{account}");
                let in_scope = want.iter().any(|held| held == account);
                for (operation, request) in [
                    (
                        "GetProtectionStatus",
                        json!({ "PolicyId": policy_id, "MemberAccountId": account }),
                    ),
                    (
                        "GetComplianceDetail",
                        json!({ "PolicyId": policy_id, "MemberAccount": account }),
                    ),
                ] {
                    let reader = format!("{row}/{operation}");
                    let (status, body) = call(&router, operation, &request).await;
                    if in_scope {
                        assert_eq!(
                            status, 200,
                            "case {reader:?}: an account the policy applies to must be reported, \
                             got {status} with {body}"
                        );
                    } else {
                        assert_not_found(&reader, status, &body);
                    }
                }

                // `GetViolationDetails` names a resource too, which has its own
                // not-found until a violation of it is recorded (the
                // `violation_details` suite owns that half), so only the refusal
                // half of the rule is asserted on it here.
                if !in_scope {
                    let reader = format!("{row}/GetViolationDetails");
                    let (status, body) = call(
                        &router,
                        "GetViolationDetails",
                        &json!({
                            "PolicyId": policy_id,
                            "MemberAccount": account,
                            "ResourceId": A_RESOURCE_ID,
                            "ResourceType": state::RESOURCE_TYPE_EC2_INSTANCE,
                        }),
                    )
                    .await;
                    assert_not_found(&reader, status, &body);
                }
            }
        }
    }
}

/// The narrowing is derived on EVERY read: with no administrative scope in force
/// the policy's own scope stands, and changing the administrator's
/// `AccountScope` afterwards moves accounts out of the policy's page and back —
/// without the policy itself being written at all.
#[tokio::test]
async fn changing_the_account_scope_moves_accounts_in_and_out_of_the_policy_page() {
    let (router, _engine) = emulator_with_engine();
    associate(&router, DEFAULT_ADMIN).await;
    seed_roster(&router).await;
    // No scope maps, so the policy's own scope is the whole organisation and
    // every change below is the administrative scope's doing.
    let policy_id =
        put_scoped_policy(&router, "derived-on-read", SHIELD_ADVANCED, None, None).await;
    let every_account: Covers = |_| true;

    // The calling account holds no administrative scope of its own yet, so it
    // administers the organisation as its default administrator, whose scope
    // covers every account in it: nothing is narrowed. The caller itself is not
    // part of the organisation this store records yet — it joins the roster when
    // `PutAdminAccount` onboards it as an administrator below — so the whole
    // policy scope is the default administrator plus the accounts the stored
    // policies name.
    let mut before_onboarding = narrowed(every_account, every_account);
    before_onboarding.retain(|account| account != ACCOUNT);
    let served = compliance_page(&router, "no-scope-in-force", &policy_id).await;
    assert_eq!(
        served, before_onboarding,
        "case \"no-scope-in-force\": with no narrowed scope in force the whole policy scope must \
         be reported, expected {before_onboarding:?}, got {served:?}"
    );

    let (status, stored) = call(&router, "GetPolicy", &json!({ "PolicyId": policy_id })).await;
    assert_eq!(
        status, 200,
        "expected GetPolicy to answer 200, got {status} with {stored}"
    );

    let steps = vec![
        ScopeStep {
            name: "narrowed",
            account_scope: json!({ "Accounts": [SCOPED_ACCOUNT] }),
            covers: |account| account == SCOPED_ACCOUNT,
        },
        ScopeStep {
            name: "widened",
            account_scope: json!({ "AllAccountsEnabled": true }),
            covers: |_| true,
        },
        ScopeStep {
            name: "re-narrowed",
            account_scope: json!({ "Accounts": [SHORTEST_ACCOUNT, OTHER_ACCOUNT] }),
            covers: |account| account == SHORTEST_ACCOUNT || account == OTHER_ACCOUNT,
        },
    ];
    for step in steps {
        onboard_caller(&router, step.name, &admin_scope(Some(step.account_scope))).await;
        let want = narrowed(every_account, step.covers);
        let served = compliance_page(&router, step.name, &policy_id).await;
        assert_eq!(
            served, want,
            "case {:?}: expected the compliance page to report {want:?}, got {served:?}",
            step.name
        );
    }

    // The policy was never touched: its document, its scope maps and its update
    // token are exactly what they were before any scope moved.
    let (status, after) = call(&router, "GetPolicy", &json!({ "PolicyId": policy_id })).await;
    assert_eq!(
        status, 200,
        "expected GetPolicy to answer 200, got {status} with {after}"
    );
    assert_eq!(
        after["Policy"], stored["Policy"],
        "the narrowing must write nothing to the policy, expected {} got {}",
        stored["Policy"], after["Policy"]
    );
}
