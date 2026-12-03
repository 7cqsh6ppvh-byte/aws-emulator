// SPDX-License-Identifier: CC0-1.0

//! One organization, two services: enumerating the organization's Firewall Manager
//! administrators is the organization's MANAGEMENT ACCOUNT's call, whatever administration
//! the organization holds.
//!
//! RULE: an operation the model documents as callable only from the organization's
//! management account — `ListAdminAccountsForOrganization` ("This operation can be called
//! only from the organization's management account") and `PutAdminAccount` ("Only the
//! organization's management account can create an Firewall Manager administrator
//! account") — is refused for a caller that is not the management account of the
//! organization that caller belongs to, with the modelled `InvalidOperationException`
//! (HTTP 400) naming the calling account and the account
//! `organizations:DescribeOrganization` reports as `Organization$MasterAccountId`; what
//! Firewall Manager administration the organization currently holds does not admit such a
//! caller, and the management account is answered from the service's own state.
//!
//! Only a cross-service suite can pin this: WHICH organization the caller belongs to, and
//! which account manages it, is the AWS Organizations store's state, while the refusal and
//! the enumeration are Firewall Manager's — so both services are mounted on ONE engine,
//! exactly as `core/router/src/lib.rs` mounts them, and every assertion goes over the
//! awsJson1_1 wire each service publishes.
//!
//! The rows span what the rule generalises over:
//!
//! * the OPERATION — both of the two — and the form of its payload (no members at all, a
//!   page bound, an account id of 12 digits and one of a single digit, with and without an
//!   administrative scope);
//! * the Region the request is signed for, which names no account and so decides nothing;
//! * the Firewall Manager administration the organization holds while the call is made:
//!   none at all, the one default administrator `AssociateAdminAccount` associated, and
//!   that one plus delegated administrators `PutAdminAccount` onboarded;
//! * WHICH organization the caller belongs to: one another account manages (refused) and
//!   one the caller created and therefore manages (served).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The two control planes' wire harness — the signed call, the per-service helpers, the
// account the emulator presents and the refusal's wording — lives in the sibling suite that
// pins the read side of the same rule, so this suite drives the same services through it
// rather than keeping a second copy.
use crate::fms_admin_scope_is_the_management_accounts_read::{
    build_router_with_engine, caller, error_code, error_message, fms, management_account_refusal,
    organizations, reported_management_account, REGIONS,
};

/// Delegated administrator accounts, spanning the forms the model's `AWSAccountId` admits
/// (`^[0-9]+$`, length 1..1024): a 12-digit id and the shortest well-formed one.
const DELEGATED_ACCOUNTS: [&str; 2] = ["222222222222", "7"];

/// Make the caller a MEMBER of an organization another account manages, through the store
/// of the service that OWNS that fact: membership is Organizations' per-account state, and
/// an account belongs to at most one organization, so the membership it holds is replaced
/// rather than added to.
///
/// `pub(crate)` here and below so the sibling suite pinning the WRITE side of the same rule
/// moves the caller between organizations, and reads Firewall Manager's administration back,
/// through these helpers rather than keeping a second copy of them.
pub(crate) fn join_an_organization_managed_by_another_account(engine: &Arc<engine::InMemoryEngine>) {
    use service_com_amazonaws_organizations_awsorganizationsv20161128::state;
    let handle = state::service_state(&**engine).expect("the AWS Organizations store");
    let mut store = handle.lock();
    store.clear_membership();
    store.join_member_organization(state::DEFAULT_FEATURE_SET);
}

/// Record that the caller belongs to NO organization, so the organization it manages can be
/// created over the Organizations wire again.
pub(crate) fn leave_every_organization(engine: &Arc<engine::InMemoryEngine>) {
    use service_com_amazonaws_organizations_awsorganizationsv20161128::state;
    let handle = state::service_state(&**engine).expect("the AWS Organizations store");
    handle.lock().clear_membership();
}

/// Make the caller the management account of an organization of its own, over the
/// Organizations wire: "the account whose user is calling the CreateOrganization operation
/// automatically becomes the management account of the new organization".
pub(crate) async fn become_the_management_account(router: &MultiServiceRouter) -> String {
    let (status, body) = organizations(router, "CreateOrganization", &json!({})).await;
    assert_eq!(
        status, 200,
        "setup CreateOrganization: expected 200, got {status} with {body}"
    );
    let management =
        reported_management_account(router, "an organization of the caller's own").await;
    assert_eq!(
        management,
        caller(),
        "the account that created the organization is its management account, got {body}"
    );
    management
}

/// One call to a management-account-only operation: a name for the assertion messages, the
/// operation, and the payload a client sends.
///
/// Its own table rather than the sibling suite's: the rows here span the PAYLOAD forms this
/// rule generalises over — a scope and no scope, a 12-digit account id and the shortest
/// well-formed one — which is what shows the refusal precedes payload validation.
fn management_account_only_calls() -> Vec<(&'static str, &'static str, Value)> {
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
            json!({ "AdminAccount": DELEGATED_ACCOUNTS[0] }),
        ),
        (
            "an administrator write with a scope",
            "PutAdminAccount",
            json!({
                "AdminAccount": DELEGATED_ACCOUNTS[1],
                "AdminScope": { "AccountScope": { "AllAccountsEnabled": true } },
            }),
        ),
    ]
}

/// Onboard the organization to Firewall Manager with the caller as its default
/// administrator. `AssociateAdminAccount` is not reserved to the management account, so a
/// member caller may make this call.
pub(crate) async fn associate_default_administrator(router: &MultiServiceRouter, case: &str) {
    let (status, body) = fms(
        router,
        "AssociateAdminAccount",
        REGIONS[0],
        &json!({ "AdminAccount": caller() }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AssociateAdminAccount must onboard the organization, got {status} with \
         {body}"
    );
}

/// The administrator accounts `ListAdminAccountsForOrganization` reports, walked across
/// every page so the set does not depend on the page bound.
pub(crate) async fn enumerated_administrators(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
) -> Vec<String> {
    let mut accounts = Vec::new();
    let mut request = json!({ "MaxResults": 1 });
    loop {
        let (status, body) = fms(router, "ListAdminAccountsForOrganization", region, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the management account's enumeration must be served, got {status} \
             with {body}"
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

/// A caller that belongs to an organization it does NOT manage is refused every
/// management-account-only call, whichever Region it signs for and whatever payload it
/// sends — both while the organization holds no Firewall Manager administration and once
/// the default administrator has been associated, which is the state the enumeration would
/// otherwise have something to report in.
#[tokio::test]
async fn a_member_account_is_refused_every_management_account_only_call() {
    for administration in ["no administration at all", "a default administrator"] {
        let (router, _engine) = build_router_with_engine();
        let management = reported_management_account(&router, administration).await;
        assert_ne!(
            management,
            caller(),
            "case {administration:?}: the caller must belong to an organization it does not \
             manage for this rule to be about anything"
        );
        if administration == "a default administrator" {
            associate_default_administrator(&router, administration).await;
        }
        let expected = management_account_refusal(caller(), &management);

        for region in REGIONS {
            for (case, operation, request) in management_account_only_calls() {
                // Twice: a refusal is not a one-shot that a repeat turns into an answer.
                for round in 1..=2 {
                    let (status, body) = fms(&router, operation, region, &request).await;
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
                         the refusal to name the calling account and the management account \
                         Organizations reports, got {message:?}"
                    );
                    assert!(
                        body.get("AdminAccounts").is_none(),
                        "case {administration:?} / {case:?} in {region}, call {round}: a refused \
                         call must disclose no administrator, got {body}"
                    );
                }
            }
        }
    }
}

/// The control, on the other organization the caller can belong to: once it has created an
/// organization of its own it IS that organization's management account, so the same calls
/// are answered from Firewall Manager's own state — the write onboards a delegated
/// administrator and the enumeration reports every administrator the organization holds.
#[tokio::test]
async fn the_management_account_is_served_the_organizations_administrators() {
    let (router, _engine) = build_router_with_engine();
    become_the_management_account(&router).await;
    associate_default_administrator(&router, "an organization of the caller's own").await;

    let mut expected = vec![caller().to_string()];
    let reported =
        enumerated_administrators(&router, REGIONS[0], "the default administrator alone").await;
    assert_eq!(
        reported, expected,
        "the organization must hold only the administrator that was associated, got {reported:?}"
    );

    for account in DELEGATED_ACCOUNTS {
        let (status, body) = fms(
            &router,
            "PutAdminAccount",
            REGIONS[1],
            &json!({
                "AdminAccount": account,
                "AdminScope": { "AccountScope": { "AllAccountsEnabled": true } },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case PutAdminAccount({account}): the management account's write must be accepted, \
             got {status} with {body}"
        );
        expected.push(account.to_string());
    }
    expected.sort();

    for region in REGIONS {
        let reported = enumerated_administrators(&router, region, "every administrator").await;
        assert_eq!(
            reported, expected,
            "region {region}: the enumeration must report every administrator the organization \
             holds, got {reported:?}"
        );
    }
}

/// And the refusal is about the CALLER's standing, not about what Firewall Manager holds:
/// an organization whose administrators were all onboarded by its management account is
/// still not enumerated for a caller that belongs to an organization it does not manage,
/// and the write that caller is refused onboards nothing.
#[tokio::test]
async fn an_administered_organization_is_not_enumerated_by_a_member_account() {
    let (router, engine) = build_router_with_engine();
    become_the_management_account(&router).await;
    associate_default_administrator(&router, "an organization of the caller's own").await;

    let mut expected = vec![caller().to_string()];
    for account in DELEGATED_ACCOUNTS {
        let (status, body) = fms(
            &router,
            "PutAdminAccount",
            REGIONS[0],
            &json!({
                "AdminAccount": account,
                "AdminScope": { "AccountScope": { "AllAccountsEnabled": true } },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup PutAdminAccount({account}): expected 200, got {status} with {body}"
        );
        expected.push(account.to_string());
    }
    expected.sort();
    assert_eq!(
        enumerated_administrators(&router, REGIONS[0], "the administered organization").await,
        expected,
        "setup: the organization must hold the administrators that were onboarded"
    );

    // The caller now belongs to an organization another account manages, with Firewall
    // Manager's administration untouched.
    join_an_organization_managed_by_another_account(&engine);
    let management =
        reported_management_account(&router, "a membership of another organization").await;
    assert_ne!(
        management,
        caller(),
        "the caller must now belong to an organization it does not manage"
    );
    let refusal = management_account_refusal(caller(), &management);

    for region in REGIONS {
        for (case, operation, request) in management_account_only_calls() {
            let (status, body) = fms(&router, operation, region, &request).await;
            let code = error_code(&body);
            assert_eq!(
                (status, code.as_str()),
                (400, "InvalidOperationException"),
                "case {case:?} in {region} on an administered organization: expected the modelled \
                 InvalidOperationException, got {status} / {code:?} with {body}"
            );
            assert_eq!(
                error_message(&body),
                refusal,
                "case {case:?} in {region} on an administered organization: expected the refusal \
                 to name the calling account and the management account Organizations reports, \
                 got {body}"
            );
            assert!(
                body.get("AdminAccounts").is_none(),
                "case {case:?} in {region}: a refused call must disclose no administrator of the \
                 organization, got {body}"
            );
        }
    }

    // Back as the management account: every administrator is still the set its own writes
    // onboarded, so nothing a refused call named was written.
    leave_every_organization(&engine);
    become_the_management_account(&router).await;
    for region in REGIONS {
        let reported = enumerated_administrators(&router, region, "after the refusals").await;
        assert_eq!(
            reported, expected,
            "region {region}: a refused call must have written nothing, got {reported:?}"
        );
    }
}
