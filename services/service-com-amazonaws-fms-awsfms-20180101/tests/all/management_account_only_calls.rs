// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal of a Firewall Manager call that only the
//! organization's management account can perform.
//!
//! The rule asserted here, in one sentence: an operation that administers the
//! organization's Firewall Manager administrators — which the model documents as
//! the organization's management account's own — is refused for a caller that is
//! not the management account of the organization that caller belongs to, and
//! while the organization holds no such administration to read or write, with the
//! modelled `InvalidOperationException` naming the calling account and the
//! organization's management account, never with an error code outside that
//! operation's own modelled error union.
//!
//! The two operations are the ones whose model says so:
//! `ListAdminAccountsForOrganization` ("This operation can be called only from
//! the organization's management account") and `PutAdminAccount` ("Only the
//! organization's management account can create an Firewall Manager
//! administrator account"). Their modelled error unions
//! (`smithy_query(query="operation",
//! operation="ListAdminAccountsForOrganization,PutAdminAccount")`) both declare
//! `InvalidOperationException` and NEITHER declares `AccessDeniedException`,
//! which is why that code is asserted against here.
//!
//! `GetAdminScope`, the read side of what `PutAdminAccount` writes, is NOT in
//! this class and is asserted here as the contrast: it reports what the ONE
//! account its request names resolves to, so while the organization holds no
//! administration it answers its OWN modelled `ResourceNotFoundException`
//! rather than this refusal.
//!
//! The classes the rule ranges over:
//!
//! * the OPERATION — both of them — each with payload forms that differ in
//!   shape: no members at all, a page bound, a one-digit account id, a 12-digit
//!   one, a scope, and a scope that is invalid anyway (so the refusal is shown
//!   to precede payload validation);
//! * the STORE state that holds no administration: an organization that was
//!   never onboarded, and an association whose tear-down the CLOCK has already
//!   completed (a role pending deletion whose completion instant has passed,
//!   and a role already deleted);
//! * WHICH organization the calling account belongs to — one another account
//!   manages, one the caller created and so manages, and none at all — crossed
//!   with the administration that organization holds: none, the one default
//!   administrator, and that one plus a delegated administrator. Membership is
//!   AWS Organizations' own per-account state, so it is seeded in THAT service's
//!   store on the shared engine, the way this service's handlers read it;
//! * the signing REGION, which this refusal does not depend on — it names
//!   accounts, not a Region.
//!
//! The control is the same calls with an administration associated: each is then
//! answered from its own lookup instead, and what a refused call tried to write
//! is not in the store.
//!
//! ## The administrator account must belong to the caller's organization
//!
//! The same per-account membership state decides a SECOND admission this suite
//! asserts, at the bottom of the file: an account a request member is documented
//! to take from the caller's organization in AWS Organizations
//! (`AssociateAdminAccountRequest$AdminAccount` — "This account must be a member
//! account of the organization in Organizations whose resources you want to
//! protect") is refused with the modelled `InvalidInputException` when
//! Organizations does not record it as belonging to that organization, and
//! nothing is written for it.
//!
//! The account `PutAdminAccount`'s own `AdminAccount` names is admitted by the
//! same state and documented by the same kind of sentence ("The account must be
//! a member of the organization that was onboarded to Firewall Manager by
//! AssociateAdminAccount"), and that half is the child suite
//! [`put_admin_account_organization_membership`], declared below.
//!
//! Those tests range over: WHICH organization the caller belongs to (one it
//! manages, whose whole roster Organizations holds; one another account manages,
//! of which Organizations records the caller and that organization's management
//! account; and none at all, where there is no roster to resolve an account
//! against and the association is answered from this service's own state); the
//! FORM of the account id, spanning the modelled `AWSAccountId` (`^[0-9]+$`,
//! length 1..1024) from one digit to the longest value it admits; and the
//! administrator slot's own state, so the resolution is shown to precede the
//! occupancy decision.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::json;
use service_com_amazonaws_fms_awsfms_20180101::state;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations;

// The administrator record builder and the wire harness both live in one place
// for this test target, so this suite seeds a store and signs a request exactly
// as its siblings do.
use crate::administrator_gate_clock_reading::association;
use crate::administrator_gated_operations::{associate_admin, error_message, with_store};
use crate::policy_lifecycle::{call_in, emulator_with_engine, error_code, ACCOUNT, REGION};

// The same per-account membership state decides the admission of the account
// `PutAdminAccount`'s own `AdminAccount` names, which this suite declares as a
// child of its own: a suite file directly under `tests/all/` has to be declared
// in `tests/all.rs`, and that is the one file of this crate a fix may not touch,
// while a directory under `tests/all/` with no `mod.rs` is declared by its
// parent module instead. The `#[path]` is what points the declaration into this
// suite's own directory: a module this test target reaches through a `#[path]`
// of its own resolves its children beside itself, not under its name.
#[path = "management_account_only_calls/put_admin_account_organization_membership.rs"]
mod put_admin_account_organization_membership;

/// A second Region, to assert the refusal does not depend on which Region the
/// request is signed for.
///
/// `pub(crate)` so the child suite below asserts the same independence through
/// this one constant rather than a second copy of it.
pub(crate) const OTHER_REGION: &str = "eu-central-1";

/// A 12-digit account id other than the caller's, well formed under the model's
/// `AWSAccountId` (`^[0-9]+$`, length 1..1024).
const OTHER_ACCOUNT: &str = "123456789012";

/// A one-digit account id: the SHORTEST string that satisfies `AWSAccountId`'s
/// own constraints, a form the issue did not cite.
const SHORTEST_ACCOUNT: &str = "9";

/// The refusal the live service words for a caller performing an action only the
/// organization's management account can perform. The fixed text is the
/// requirement; the two accounts in it are state — the account the request is
/// made by, and the organization's management account.
fn management_account_refusal(caller: &str, management_account: &str) -> String {
    format!(
        "{caller} is not the management account of the Organization but is attempting to \
         perform an action that only the Organization management account can perform. The \
         Organization management account is {management_account}"
    )
}

/// One call to a management-account-only operation: a name for the assertion
/// messages, the operation, and the payload a client sends.
fn management_account_only_calls() -> Vec<(&'static str, &'static str, serde_json::Value)> {
    vec![
        (
            "the enumeration with no members at all",
            "ListAdminAccountsForOrganization",
            json!({}),
        ),
        (
            "the enumeration with a page bound",
            "ListAdminAccountsForOrganization",
            json!({ "MaxResults": 1 }),
        ),
        (
            "an administrator write with no scope",
            "PutAdminAccount",
            json!({ "AdminAccount": OTHER_ACCOUNT }),
        ),
        (
            "an administrator write with a scope",
            "PutAdminAccount",
            json!({
                "AdminAccount": SHORTEST_ACCOUNT,
                "AdminScope": { "AccountScope": { "AllAccountsEnabled": true } },
            }),
        ),
        (
            "an administrator write with a scope that is invalid anyway",
            "PutAdminAccount",
            json!({
                "AdminAccount": OTHER_ACCOUNT,
                "AdminScope": {
                    "AccountScope": { "AllAccountsEnabled": true, "Accounts": [OTHER_ACCOUNT] },
                },
            }),
        ),
    ]
}

/// One store state in which the organization holds no Firewall Manager
/// administration at the instant a request decides from: a name, and the
/// association to seed (`None` for an organization that was never onboarded).
fn unadministered_stores() -> Vec<(&'static str, Option<state::AdminAccountRecord>)> {
    let now = SystemTime::now();
    vec![
        ("never onboarded", None),
        (
            "a tear-down the clock has completed",
            Some(association(
                state::ROLE_STATUS_PENDING_DELETION,
                Some(now - Duration::from_millis(1)),
            )),
        ),
        (
            "a role already deleted",
            Some(association(state::ROLE_STATUS_DELETED, None)),
        ),
    ]
}

/// While the organization holds no Firewall Manager administration, every call
/// that only its management account can make is refused with the modelled
/// `InvalidOperationException`, carrying the message the live service words for
/// it — whatever the payload's form, whichever Region the request is signed for,
/// and however the organization came to hold no administration.
#[tokio::test]
async fn management_account_only_calls_are_refused_with_the_modelled_invalid_operation() {
    for (store_case, seeded) in unadministered_stores() {
        for region in [REGION, OTHER_REGION] {
            let (router, engine) = emulator_with_engine();
            with_store(&engine, |store| {
                store.admin_account = seeded.clone();
            });
            // The organization's management account: with no Organizations
            // control plane mounted on this engine there is no organization
            // record to read, so the refusal names the account this emulator
            // presents — which is the account Organizations records as the
            // management account of the organization it belongs to, pinned
            // against Organizations itself by the cross-service suite
            // `fms_management_account_only_refusal` in `core/router`.
            let expected = management_account_refusal(ACCOUNT, ACCOUNT);

            for (case, operation, request) in management_account_only_calls() {
                let (status, body) = call_in(&router, operation, &request, region).await;
                let code = error_code(&body);
                assert_eq!(
                    (status, code.as_str()),
                    (400, "InvalidOperationException"),
                    "case {store_case:?} / {case:?} in {region}: expected the modelled \
                     InvalidOperationException, got {status} / {code:?} with {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message, expected,
                    "case {store_case:?} / {case:?} in {region}: expected the refusal to name \
                     the calling account and the organization's management account, got \
                     {message:?}"
                );
            }
        }
    }
}

/// The contrast: `GetAdminScope` is answered from its OWN lookup of the account
/// it names in every one of those same states, so an organization that holds no
/// Firewall Manager administration answers the modelled
/// `ResourceNotFoundException` for it and never the refusal above \u2014 whichever
/// account the request names and whichever Region it is signed for.
#[tokio::test]
async fn the_scope_read_answers_its_own_not_found_while_the_organization_holds_no_administration() {
    for (store_case, seeded) in unadministered_stores() {
        for region in [REGION, OTHER_REGION] {
            let (router, engine) = emulator_with_engine();
            with_store(&engine, |store| {
                store.admin_account = seeded.clone();
            });
            // Account-id forms spanning the modelled `AWSAccountId` (`^[0-9]+$`,
            // length 1..1024): the calling account, another 12-digit one, and
            // the shortest well-formed id.
            for account in [ACCOUNT, OTHER_ACCOUNT, SHORTEST_ACCOUNT] {
                let (status, body) = call_in(
                    &router,
                    "GetAdminScope",
                    &json!({ "AdminAccount": account }),
                    region,
                )
                .await;
                let code = error_code(&body);
                assert_eq!(
                    (status, code.as_str()),
                    (400, "ResourceNotFoundException"),
                    "case {store_case:?} / {account} in {region}: an account that is no \
                     administrator is this read's own not-found, got {status} / {code:?} with \
                     {body}"
                );
                assert_eq!(
                    error_message(&body),
                    state::RESOURCE_NOT_FOUND_MESSAGE,
                    "case {store_case:?} / {account} in {region}: the not-found text is the \
                     service-wide constant, got {body}"
                );
            }
        }
    }
}

/// The refusal names the account the request is made by and the account AWS
/// Organizations records as the organization's management account — both read
/// from state, neither a literal in the refusal's text.
#[tokio::test]
async fn the_refusal_names_the_calling_account_and_the_organizations_management_account() {
    let (router, _engine) = emulator_with_engine();
    let (status, body) = call_in(
        &router,
        "ListAdminAccountsForOrganization",
        &json!({}),
        REGION,
    )
    .await;
    let message = error_message(&body);
    assert_eq!(
        status, 400,
        "the call must be refused, got {status} with {body}"
    );
    assert!(
        message.starts_with(&format!("{ACCOUNT} is not the management account")),
        "the refusal leads with the calling account, got {message:?}"
    );
    assert!(
        message.ends_with(&format!(
            "The Organization management account is {ACCOUNT}"
        )),
        "the refusal ends with the organization's management account, got {message:?}"
    );
}

/// The control: with an administration associated the SAME calls are answered
/// from their own lookup instead — the enumeration reports the administrator,
/// the write onboards one and the read reports back what it wrote — so the
/// refusal above belongs to the organization's state and not to the operations.
#[tokio::test]
async fn with_an_administration_associated_the_same_calls_are_answered_from_their_own_lookup() {
    for region in [REGION, OTHER_REGION] {
        let (router, _engine) = emulator_with_engine();
        associate_admin(&router).await;

        let (status, body) = call_in(
            &router,
            "ListAdminAccountsForOrganization",
            &json!({}),
            region,
        )
        .await;
        assert_eq!(
            status, 200,
            "region {region}: the enumeration must be served once an administration exists, got \
             {status} with {body}"
        );

        // An account that is no administrator is answered by this operation's
        // OWN lookup: the modelled not-found, not the management-account
        // refusal.
        let (status, body) = call_in(
            &router,
            "GetAdminScope",
            &json!({ "AdminAccount": OTHER_ACCOUNT }),
            region,
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "region {region}: an account that is no administrator is this operation's own \
             not-found, got {status} with {body}"
        );

        // And the write is accepted, with the scope it wrote read back.
        let scope = json!({
            "AccountScope": { "AllAccountsEnabled": true },
            "RegionScope": { "AllRegionsEnabled": true },
            "PolicyTypeScope": { "AllPolicyTypesEnabled": true },
        });
        let (status, body) = call_in(
            &router,
            "PutAdminAccount",
            &json!({ "AdminAccount": OTHER_ACCOUNT, "AdminScope": scope }),
            region,
        )
        .await;
        assert_eq!(
            status, 200,
            "region {region}: the administrator write must be accepted, got {status} with {body}"
        );
        let (status, body) = call_in(
            &router,
            "GetAdminScope",
            &json!({ "AdminAccount": OTHER_ACCOUNT }),
            region,
        )
        .await;
        assert_eq!(
            status, 200,
            "region {region}: the onboarded administrator must be reported back, got {status} \
             with {body}"
        );
        assert_eq!(
            body["AdminScope"]["AccountScope"]["AllAccountsEnabled"].as_bool(),
            Some(true),
            "region {region}: expected the scope the write persisted, got {body}"
        );
    }
}

/// A refused call wrote nothing: once an administration IS associated, no
/// account a refused `PutAdminAccount` named is an administrator of the
/// organization.
#[tokio::test]
async fn a_refused_management_account_only_call_writes_nothing() {
    let (router, _engine) = emulator_with_engine();
    for (case, operation, request) in management_account_only_calls() {
        let (status, body) = call_in(&router, operation, &request, REGION).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "InvalidOperationException"),
            "case {case:?}: expected the modelled refusal, got {status} with {body}"
        );
    }

    associate_admin(&router).await;
    for account in [OTHER_ACCOUNT, SHORTEST_ACCOUNT] {
        let (status, body) = call_in(
            &router,
            "GetAdminScope",
            &json!({ "AdminAccount": account }),
            REGION,
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "account {account}: a refused write must have onboarded no administrator, but \
             GetAdminScope answers {status} with {body}"
        );
    }
    let (status, body) = call_in(
        &router,
        "ListAdminAccountsForOrganization",
        &json!({}),
        REGION,
    )
    .await;
    let reported = body["AdminAccounts"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        (status, reported.len()),
        (200, 1),
        "the organization must hold only the default administrator, got {status} with {body}"
    );
    assert_eq!(
        reported[0]["AdminAccount"].as_str(),
        Some(ACCOUNT),
        "the one administrator must be the associated default one, got {body}"
    );
}

/// Read or write the AWS ORGANIZATIONS store on the shared engine: WHICH
/// organization the calling account belongs to, and which account manages it, is
/// that service's own per-account state, and this service's handlers read it
/// there — so a test puts the caller in an organization the same way.
pub(crate) fn with_organization<R>(
    engine: &Arc<engine::InMemoryEngine>,
    body: impl FnOnce(
        &mut organizations::ComAmazonawsOrganizationsAwsorganizationsv20161128State,
    ) -> R,
) -> R {
    let handle = organizations::service_state(&**engine).expect("the AWS Organizations store");
    let mut store = handle.lock();
    body(&mut store)
}

/// Make the calling account a MEMBER of an organization another account manages,
/// and report the account that organization records as its management account.
fn join_an_organization_managed_by_another_account(engine: &Arc<engine::InMemoryEngine>) -> String {
    let management = with_organization(engine, |store| {
        store.clear_membership();
        store.join_member_organization(organizations::DEFAULT_FEATURE_SET);
        store
            .caller_organization()
            .expect("the account now belongs to an organization")
            .master_account_id
            .clone()
    });
    assert_ne!(
        management, ACCOUNT,
        "a member organization's management account must be an account other than the caller's"
    );
    management
}

/// Onboard `account` as a delegated administrator, which only succeeds while the
/// caller may make a management-account-only call.
async fn onboard_delegated_administrator(
    router: &smithy_server_runtime::MultiServiceRouter,
    account: &str,
) {
    let (status, body) = call_in(
        router,
        "PutAdminAccount",
        &json!({
            "AdminAccount": account,
            "AdminScope": { "AccountScope": { "AllAccountsEnabled": true } },
        }),
        REGION,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup PutAdminAccount({account}): expected the write to be accepted, got {status} with \
         {body}"
    );
}

/// The administrator accounts `ListAdminAccountsForOrganization` reports, walked
/// page by page so the set does not depend on the page bound.
async fn enumerated_administrators(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
) -> Vec<String> {
    let mut accounts = Vec::new();
    let mut request = json!({ "MaxResults": 1 });
    loop {
        let (status, body) =
            call_in(router, "ListAdminAccountsForOrganization", &request, REGION).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the enumeration must be served, got {status} with {body}"
        );
        for summary in body["AdminAccounts"].as_array().cloned().unwrap_or_default() {
            accounts.push(
                summary["AdminAccount"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
        }
        match body["NextToken"].as_str() {
            Some(token) => request = json!({ "MaxResults": 1, "NextToken": token }),
            None => break,
        }
    }
    accounts.sort();
    accounts
}

/// The administration the organization holds while a management-account-only call
/// is made: a name, and the delegated administrators to onboard beside the one
/// default administrator (an empty list for an organization that is not onboarded
/// to Firewall Manager at all).
fn administration_states() -> Vec<(&'static str, Option<&'static [&'static str]>)> {
    vec![
        ("no administration at all", None),
        ("the default administrator alone", Some(&[])),
        (
            "the default administrator and delegated ones",
            Some(&[OTHER_ACCOUNT, SHORTEST_ACCOUNT]),
        ),
    ]
}

/// The gate is the CALLER's standing: a caller that belongs to an organization
/// another account manages is refused every management-account-only call, whatever
/// Firewall Manager administration the organization holds — whichever Region it
/// signs for and whatever payload it sends — and the refusal names it and that
/// organization's management account.
///
/// The administration is onboarded first, while the caller belongs to no
/// organization at all and so is reserved away from nothing, which is also the
/// state the suite's other tests drive.
#[tokio::test]
async fn a_member_account_is_refused_whatever_administration_the_organization_holds() {
    for (administration, delegated) in administration_states() {
        let (router, engine) = emulator_with_engine();
        let mut onboarded: Vec<String> = Vec::new();
        if let Some(delegated) = delegated {
            associate_admin(&router).await;
            onboarded.push(ACCOUNT.to_string());
            for account in delegated {
                onboard_delegated_administrator(&router, account).await;
                onboarded.push((*account).to_string());
            }
        }
        onboarded.sort();

        let management = join_an_organization_managed_by_another_account(&engine);
        let expected = management_account_refusal(ACCOUNT, &management);

        for region in [REGION, OTHER_REGION] {
            for (case, operation, request) in management_account_only_calls() {
                // Twice: a refusal is not a one-shot that a repeat turns into an
                // answer.
                for round in 1..=2 {
                    let (status, body) = call_in(&router, operation, &request, region).await;
                    let code = error_code(&body);
                    assert_eq!(
                        (status, code.as_str()),
                        (400, "InvalidOperationException"),
                        "case {administration:?} / {case:?} in {region}, call {round}: expected \
                         the modelled InvalidOperationException, got {status} / {code:?} with \
                         {body}"
                    );
                    let message = error_message(&body);
                    assert_eq!(
                        message, expected,
                        "case {administration:?} / {case:?} in {region}, call {round}: expected \
                         the refusal to name the calling account and the organization's \
                         management account, got {message:?}"
                    );
                    assert!(
                        body.get("AdminAccounts").is_none(),
                        "case {administration:?} / {case:?} in {region}, call {round}: a refused \
                         call must disclose no administrator, got {body}"
                    );
                }
            }
        }

        // What the refused calls tried to write is not in the store: back in no
        // organization, the enumeration reports exactly the administrators
        // onboarded above.
        with_organization(&engine, |store| store.clear_membership());
        if onboarded.is_empty() {
            let (status, body) = call_in(
                &router,
                "ListAdminAccountsForOrganization",
                &json!({}),
                REGION,
            )
            .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "InvalidOperationException"),
                "case {administration:?}: an organization that holds no administration is still \
                 refused, got {status} with {body}"
            );
        } else {
            let reported = enumerated_administrators(&router, administration).await;
            assert_eq!(
                reported, onboarded,
                "case {administration:?}: a refused call must have written nothing, got \
                 {reported:?}"
            );
        }
    }
}

/// The control, on the other organization the caller can belong to: an account
/// that created an organization IS its management account, so the same calls are
/// answered from Firewall Manager's own state — the write onboards a delegated
/// administrator, the read reports its scope back, and the enumeration reports
/// every administrator the organization holds.
#[tokio::test]
async fn the_organizations_management_account_is_served_the_same_calls() {
    let (router, engine) = emulator_with_engine();
    let management = with_organization(&engine, |store| {
        store.create_organization(organizations::DEFAULT_FEATURE_SET);
        store
            .caller_organization()
            .expect("the account now belongs to the organization it created")
            .master_account_id
            .clone()
    });
    assert_eq!(
        management, ACCOUNT,
        "the account that created the organization is its management account"
    );

    associate_admin(&router).await;
    assert_eq!(
        enumerated_administrators(&router, "the default administrator alone").await,
        vec![ACCOUNT.to_string()],
        "the organization must hold only the administrator that was associated"
    );

    let mut expected = vec![ACCOUNT.to_string()];
    for account in [OTHER_ACCOUNT, SHORTEST_ACCOUNT] {
        // An account `PutAdminAccount` onboards "must be a member of the
        // organization that was onboarded to Firewall Manager by
        // AssociateAdminAccount" (`PutAdminAccountRequest$AdminAccount`), and
        // membership is Organizations' own state, so the organization is told
        // about the account there before the write names it.
        record_member_account(&engine, account);
        onboard_delegated_administrator(&router, account).await;
        expected.push(account.to_string());

        let (status, body) = call_in(
            &router,
            "GetAdminScope",
            &json!({ "AdminAccount": account }),
            REGION,
        )
        .await;
        assert_eq!(
            status, 200,
            "case GetAdminScope({account}): the onboarded administrator must be reported back, \
             got {status} with {body}"
        );
        assert_eq!(
            body["AdminScope"]["AccountScope"]["AllAccountsEnabled"].as_bool(),
            Some(true),
            "case GetAdminScope({account}): expected the scope the write persisted, got {body}"
        );
    }
    expected.sort();

    let reported = enumerated_administrators(&router, "every administrator").await;
    assert_eq!(
        reported, expected,
        "the enumeration must report every administrator the organization holds, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// The administrator account must belong to the caller's organization
//
// `AssociateAdminAccountRequest$AdminAccount` is documented as an account that
// "must be a member account of the organization in Organizations whose
// resources you want to protect". Membership is AWS Organizations' own
// per-account state, so these tests seed it in THAT service's store on the
// shared engine — the way this service's handlers read it — and assert the
// association against it.
// ---------------------------------------------------------------------------

/// Two more 12-digit account ids, recorded as member accounts of the
/// organization the caller manages: accounts the organization HOLDS but that are
/// neither the caller nor its management account, so the roster the rule is
/// decided from is more than the one account every other test in this file
/// drives.
const ROSTER_MEMBERS: &[&str] = &["222222222222", "333333333333"];

/// The membership states the caller can be in, named for the assertion messages
/// and seeded by [`seed_membership`].
const MEMBERSHIPS: &[&str] = &[
    "an organization the caller manages",
    "an organization another account manages",
];

/// Well-formed `AWSAccountId` values (the model's
/// `com.amazonaws.fms#AWSAccountId`: `^[0-9]+$`, length 1..1024) that no seeded
/// organization holds, spanning the form the rule generalizes over: the
/// shortest value the constraint admits, a 12-digit id, one longer than an AWS
/// account id, and the longest value the constraint admits.
fn non_member_accounts() -> Vec<String> {
    vec![
        SHORTEST_ACCOUNT.to_string(),
        "000000000001".to_string(),
        "123456789012345678901234567890".to_string(),
        "9".repeat(1024),
    ]
}

/// The refusal this service words for a request member documented to name an
/// account of the caller's organization that names an account the organization
/// does not hold. The fixed text is the requirement; the member the account was
/// sent in and the account id itself come from the request.
///
/// `pub(crate)` here, and on the two organization helpers below, so the child
/// suite that pins the same rule for `PutAdminAccount`'s own `AdminAccount`
/// words the refusal and seeds membership through these rather than keeping a
/// second copy of them.
pub(crate) fn non_member_account_refusal(member: &str, account: &str) -> String {
    format!("{member} names account {account}, which is not a member of your organization")
}

/// Record `account` as a member account of the organization the caller manages,
/// the way AWS Organizations holds its roster: who belongs to the organization
/// is that service's state, so a test puts an account in the organization there.
pub(crate) fn record_member_account(engine: &Arc<engine::InMemoryEngine>, account: &str) {
    with_organization(engine, |store| {
        let organization = store
            .organization
            .as_ref()
            .expect("the caller manages an organization")
            .id
            .clone();
        store.accounts.insert(
            account.to_string(),
            organizations::AccountRecord {
                id: account.to_string(),
                arn: format!("arn:aws:organizations::{ACCOUNT}:account/{organization}/{account}"),
                email: format!("{account}@example.com"),
                name: format!("Member {account}"),
                status: organizations::ACCOUNT_STATUS_ACTIVE.to_string(),
                joined_method: organizations::ACCOUNT_JOINED_METHOD_CREATED.to_string(),
                joined_timestamp: ::aws_smithy_types::DateTime::from(SystemTime::now()),
            },
        );
    });
}

/// Seed the membership `case` names in the AWS Organizations store on the shared
/// engine, and report the accounts Organizations then records as belonging to
/// the organization the caller belongs to — `None` when it belongs to none,
/// where there is no roster for an account to be resolved against.
fn seed_membership(engine: &Arc<engine::InMemoryEngine>, case: &str) -> Option<Vec<String>> {
    match case {
        // An organization the caller CREATED, and so manages: Organizations
        // holds its whole account roster, which is the management account it was
        // created from plus every member account recorded in it.
        "an organization the caller manages" => {
            with_organization(engine, |store| {
                store.clear_membership();
                store.create_organization(organizations::DEFAULT_FEATURE_SET);
            });
            let mut roster = vec![ACCOUNT.to_string()];
            for account in ROSTER_MEMBERS {
                record_member_account(engine, account);
                roster.push((*account).to_string());
            }
            Some(roster)
        }
        // An organization ANOTHER account manages: its roster is not state a
        // member account can read, so the accounts Organizations records as
        // belonging to it are the calling account and its management account.
        "an organization another account manages" => {
            let management = join_an_organization_managed_by_another_account(engine);
            Some(vec![ACCOUNT.to_string(), management])
        }
        // No organization at all.
        "no organization at all" => {
            with_organization(engine, |store| store.clear_membership());
            None
        }
        other => panic!("no membership is defined for {other}"),
    }
}

/// How many accounts the organization of the membership `case` holds, read from
/// a throwaway emulator so a row below can re-seed a FRESH one and take the
/// account at one position of the roster it reports.
fn roster_size(case: &str) -> usize {
    let (_router, engine) = emulator_with_engine();
    seed_membership(&engine, case)
        .unwrap_or_else(|| panic!("case {case:?}: the caller belongs to an organization"))
        .len()
}

/// An account AWS Organizations does not record as belonging to the caller's
/// organization is refused the administrator association with the modelled
/// `InvalidInputException`, whichever way the caller belongs to its
/// organization, whatever the form of the account id and whichever Region the
/// request is signed for — and nothing is written for it: the administrator slot
/// is still empty afterwards and the gate every organization-scoped call takes
/// is still closed.
#[tokio::test]
async fn an_account_outside_the_organization_is_refused_the_administrator_association() {
    for membership in MEMBERSHIPS {
        for account in non_member_accounts() {
            for region in [REGION, OTHER_REGION] {
                let (router, engine) = emulator_with_engine();
                let roster = seed_membership(&engine, membership)
                    .unwrap_or_else(|| panic!("case {membership:?}: an organization is recorded"));
                assert!(
                    !roster.contains(&account),
                    "case {membership:?} / {account}: the case is only about anything while the \
                     organization does not hold the account, but its roster is {roster:?}"
                );

                let (status, body) = call_in(
                    &router,
                    "AssociateAdminAccount",
                    &json!({ "AdminAccount": account }),
                    region,
                )
                .await;
                let code = error_code(&body);
                assert_eq!(
                    (status, code.as_str()),
                    (400, "InvalidInputException"),
                    "case {membership:?} / {account} in {region}: expected the modelled \
                     InvalidInputException, got {status} / {code:?} with {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message,
                    non_member_account_refusal("AdminAccount", &account),
                    "case {membership:?} / {account} in {region}: expected the refusal to name \
                     the member and the account, got {message:?}"
                );

                // Nothing was written: the slot holds no association, so the
                // administrator read is its own not-found and the gate is closed.
                let (status, body) = call_in(&router, "GetAdminAccount", &json!({}), region).await;
                let code = error_code(&body);
                assert_eq!(
                    (status, code.as_str()),
                    (400, "ResourceNotFoundException"),
                    "case {membership:?} / {account} in {region}: a refused association must \
                     leave the slot empty, but GetAdminAccount answers {status} / {code:?} with \
                     {body}"
                );
                let (status, body) = call_in(&router, "ListPolicies", &json!({}), region).await;
                let code = error_code(&body);
                assert_eq!(
                    (status, code.as_str()),
                    (400, "AccessDeniedException"),
                    "case {membership:?} / {account} in {region}: a refused association must \
                     leave the administrator gate closed, but ListPolicies answers {status} / \
                     {code:?} with {body}"
                );
            }
        }
    }
}

/// The other side of the same rule: every account AWS Organizations DOES record
/// as belonging to the caller's organization is associated, and read back
/// through `GetAdminAccount` as the default administrator with its role ready.
#[tokio::test]
async fn an_account_the_organization_holds_is_associated_and_read_back() {
    for membership in MEMBERSHIPS {
        for index in 0..roster_size(membership) {
            let (router, engine) = emulator_with_engine();
            let roster = seed_membership(&engine, membership)
                .unwrap_or_else(|| panic!("case {membership:?}: an organization is recorded"));
            let account = roster[index].clone();

            let (status, body) = call_in(
                &router,
                "AssociateAdminAccount",
                &json!({ "AdminAccount": account }),
                REGION,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {membership:?} / {account}: an account the organization holds must be \
                 associated, got {status} with {body}"
            );

            let (status, body) = call_in(&router, "GetAdminAccount", &json!({}), REGION).await;
            assert_eq!(
                status, 200,
                "case {membership:?} / {account}: the association must be reported back, got \
                 {status} with {body}"
            );
            assert_eq!(
                body["AdminAccount"].as_str(),
                Some(account.as_str()),
                "case {membership:?} / {account}: expected the associated account, got {body}"
            );
            assert_eq!(
                body["RoleStatus"].as_str(),
                Some(state::ROLE_STATUS_READY),
                "case {membership:?} / {account}: expected the ready role status, got {body}"
            );
        }
    }
}

/// The control on the third membership state: while AWS Organizations records no
/// organization for the caller there is no roster to resolve an account against,
/// so the association is answered from this service's own state — the state
/// every other test in this test target drives.
#[tokio::test]
async fn with_no_organization_recorded_the_association_is_answered_from_firewall_manager_state() {
    for account in non_member_accounts() {
        let (router, engine) = emulator_with_engine();
        assert!(
            seed_membership(&engine, "no organization at all").is_none(),
            "case {account}: the caller must belong to no organization for this control"
        );

        let (status, body) = call_in(
            &router,
            "AssociateAdminAccount",
            &json!({ "AdminAccount": account }),
            REGION,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {account}: with no organization recorded the association must be answered, got \
             {status} with {body}"
        );

        let (status, body) = call_in(&router, "GetAdminAccount", &json!({}), REGION).await;
        assert_eq!(
            (status, body["AdminAccount"].as_str()),
            (200, Some(account.as_str())),
            "case {account}: the association must be reported back, got {status} with {body}"
        );
    }
}

/// The account is resolved against the organization BEFORE the administrator
/// slot is decided: a request naming an account the organization does not hold
/// is invalid whatever the slot holds, so it is this refusal and not the
/// occupied-slot `InvalidOperationException` — and the association the slot
/// already holds is untouched.
#[tokio::test]
async fn the_account_is_resolved_before_the_administrator_slot_is_decided() {
    for membership in MEMBERSHIPS {
        let (router, engine) = emulator_with_engine();
        seed_membership(&engine, membership)
            .unwrap_or_else(|| panic!("case {membership:?}: an organization is recorded"));
        associate_admin(&router).await;

        for account in non_member_accounts() {
            let (status, body) = call_in(
                &router,
                "AssociateAdminAccount",
                &json!({ "AdminAccount": account }),
                REGION,
            )
            .await;
            let code = error_code(&body);
            assert_eq!(
                (status, code.as_str()),
                (400, "InvalidInputException"),
                "case {membership:?} / {account}: an account outside the organization is refused \
                 as a bad parameter whatever the slot holds, got {status} / {code:?} with {body}"
            );
            assert_eq!(
                error_message(&body),
                non_member_account_refusal("AdminAccount", &account),
                "case {membership:?} / {account}: expected the membership refusal, got {body}"
            );
        }

        let (status, body) = call_in(&router, "GetAdminAccount", &json!({}), REGION).await;
        assert_eq!(
            (status, body["AdminAccount"].as_str()),
            (200, Some(ACCOUNT)),
            "case {membership:?}: the association already held must be untouched, got {status} \
             with {body}"
        );
    }
}

