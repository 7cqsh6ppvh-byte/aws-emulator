// SPDX-License-Identifier: CC0-1.0

//! One organization, two services: WRITING the organization's Firewall Manager
//! administration is the organization's management account's call, whichever account the
//! write names as the administrator — the caller's own included.
//!
//! RULE: an operation the model documents as callable only from the organization's
//! management account — `PutAdminAccount` ("Only the organization's management account can
//! create an Firewall Manager administrator account") — is refused for a caller that is not
//! the management account of the organization that caller belongs to, with the modelled
//! `InvalidOperationException` (HTTP 400) whose message names the calling account and the
//! account `organizations:DescribeOrganization` reports as `Organization$MasterAccountId`,
//! and writes nothing. The refusal is a fact about the CALLER's standing, so neither what
//! the payload names nor what Firewall Manager administration the organization already
//! holds admits such a caller, and the refusal precedes the payload's own validation.
//!
//! The subject of the write is not an exception to it, which is what separates the WRITE
//! from the READ of the same administration: `GetAdminScope` excuses a caller asking about
//! ITS OWN account (the sibling suite
//! `fms_admin_scope_is_the_management_accounts_read`), because reading one's own scope is
//! not an action only the management account can perform — but CREATING an administrator is
//! one whoever it is created for, so a member caller naming itself is refused too.
//!
//! Only a cross-service suite can pin this: WHICH organization the caller belongs to, and
//! which account manages it, is the AWS Organizations store's state, while the write and
//! its refusal are Firewall Manager's — so both services are mounted on ONE engine, exactly
//! as `core/router/src/lib.rs` mounts them, and every assertion goes over the awsJson1_1
//! wire each service publishes.
//!
//! The rows span what the rule generalises over:
//!
//! * the account the write NAMES: the caller's own account, and the forms the model's
//!   `AWSAccountId` admits (`^[0-9]+$`, length 1..1024) — a 12-digit id, the shortest
//!   well-formed one, and one longer than an account id ever is;
//! * the scope it sends: none at all, a full one, a narrowed one, and one that is invalid
//!   anyway (so the refusal is shown to precede payload validation);
//! * the Firewall Manager administration the organization holds while the write is made:
//!   none at all, the one default administrator, and that one plus delegated administrators
//!   its management account onboarded;
//! * the Region the request is signed for, which names no account and so decides nothing.
//!
//! The control is the same writes made by the account that DOES manage the organization:
//! each is served from Firewall Manager's own state, with what it wrote read back through
//! `GetAdminScope`, and the invalid scope is answered by this operation's own
//! `InvalidInputException`.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The two control planes' wire harness — the signed call, the per-service helpers, the
// account the emulator presents and the refusal's wording — and the organization membership
// and administration helpers both live in the sibling suites that pin the read and the
// enumeration of the same rule, so this suite drives the same services through them rather
// than keeping a second copy.
use crate::fms_admin_scope_is_the_management_accounts_read::{
    build_router_with_engine, caller, error_code, error_message, fms,
    join_an_organization_managed_by_another_account, leave_every_organization,
    management_account_refusal, record_member_account, reported_management_account, REGIONS,
};
use crate::fms_organization_administration_enumeration::{
    associate_default_administrator, become_the_management_account, enumerated_administrators,
};

/// The accounts the writes below name as the administrator to create, spanning the forms
/// the model's `AWSAccountId` admits (`^[0-9]+$`, length 1..1024): a 12-digit id, the
/// shortest well-formed one, and one longer than an account id ever is. None of them is an
/// administrator of the organization in any row, so what a refused write would have created
/// is observable by its absence.
const SUBJECT_ACCOUNTS: [&str; 3] = ["123456789012", "7", "999999999999999999"];

/// The delegated administrators the organization's management account onboards in the setup
/// of the administered row. Deliberately disjoint from [`SUBJECT_ACCOUNTS`], so the
/// administration a refused write must have left alone is the set these onboarded.
const SETUP_DELEGATED_ACCOUNTS: [&str; 2] = ["333333333333", "44"];

/// The Firewall Manager administration the organization holds while the refused writes are
/// made.
const ADMINISTRATION_STATES: [&str; 3] = [
    "no administration at all",
    "the default administrator alone",
    "the default administrator and delegated administrators",
];

/// A scope granting everything its four members can grant.
fn full_scope() -> Value {
    json!({
        "AccountScope": { "AllAccountsEnabled": true },
        "RegionScope": { "AllRegionsEnabled": true },
        "PolicyTypeScope": { "AllPolicyTypesEnabled": true },
    })
}

/// A NARROWED scope: it names the accounts and the Regions it grants instead of enabling
/// all of them, so it is distinguishable on the wire from the full administrative scope the
/// organization's default administrator holds.
fn narrowed_scope() -> Value {
    json!({
        "AccountScope": { "Accounts": [SUBJECT_ACCOUNTS[0]] },
        "RegionScope": { "Regions": [REGIONS[0]] },
    })
}

/// A scope no writer may grant: "You can either enable management of all accounts through
/// this operation, or you can specify a list of accounts to manage in
/// `AccountScope$Accounts`. You cannot specify both." (`AccountScope$AllAccountsEnabled`).
fn invalid_scope() -> Value {
    json!({ "AccountScope": { "AllAccountsEnabled": true, "Accounts": [SUBJECT_ACCOUNTS[0]] } })
}

/// The administrator writes every row is driven with: a name for the assertion messages and
/// the payload a client sends.
fn administrator_writes() -> Vec<(&'static str, Value)> {
    vec![
        (
            "the caller's own account, with a narrowed scope",
            json!({ "AdminAccount": caller(), "AdminScope": narrowed_scope() }),
        ),
        (
            "the caller's own account, with no scope at all",
            json!({ "AdminAccount": caller() }),
        ),
        (
            "a 12-digit account, with a full scope",
            json!({ "AdminAccount": SUBJECT_ACCOUNTS[0], "AdminScope": full_scope() }),
        ),
        (
            "the shortest well-formed account id, with no scope at all",
            json!({ "AdminAccount": SUBJECT_ACCOUNTS[1] }),
        ),
        (
            "an account id longer than any account, with a narrowed scope",
            json!({ "AdminAccount": SUBJECT_ACCOUNTS[2], "AdminScope": narrowed_scope() }),
        ),
        (
            "a 12-digit account, with a scope that is invalid anyway",
            json!({ "AdminAccount": SUBJECT_ACCOUNTS[0], "AdminScope": invalid_scope() }),
        ),
    ]
}

/// The account ids an `AdminScope` grants through `AccountScope$Accounts`, as the wire
/// reports them: an absent list and an empty one are the same grant, so both read as none.
fn scoped_accounts(scope: &Value) -> Vec<String> {
    scope["AccountScope"]["Accounts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|account| account.as_str().unwrap_or_default().to_string())
        .collect()
}

/// Whether an `AdminScope` enables management of ALL accounts, which a narrowed scope does
/// not and the default administrator's full scope does.
fn all_accounts_enabled(scope: &Value) -> bool {
    scope["AccountScope"]["AllAccountsEnabled"]
        .as_bool()
        .unwrap_or(false)
}

/// Put the organization in `administration` and report the administrator accounts it then
/// holds, sorted — the set a refused write must leave untouched.
///
/// Delegated administrators can only be onboarded by the organization's management account,
/// so the caller becomes that account for the setup; the row's own refusals are driven after
/// it is a member of an organization it does not manage again.
async fn seed_administration(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    administration: &str,
) -> Vec<String> {
    if administration == ADMINISTRATION_STATES[0] {
        return Vec::new();
    }
    let mut held = vec![caller().to_string()];
    if administration == ADMINISTRATION_STATES[1] {
        associate_default_administrator(router, administration).await;
        held.sort();
        return held;
    }
    leave_every_organization(engine);
    become_the_management_account(router).await;
    associate_default_administrator(router, administration).await;
    for account in SETUP_DELEGATED_ACCOUNTS {
        // An account `PutAdminAccount` onboards "must be a member of the
        // organization that was onboarded to Firewall Manager by
        // AssociateAdminAccount" (`PutAdminAccountRequest$AdminAccount`), and
        // which accounts the organization holds is Organizations' own state, so
        // the organization is told about the account there first.
        record_member_account(engine, account);
        let (status, body) = fms(
            router,
            "PutAdminAccount",
            REGIONS[0],
            &json!({ "AdminAccount": account, "AdminScope": full_scope() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup {administration:?} / PutAdminAccount({account}): the management account's \
             write must be accepted, got {status} with {body}"
        );
        held.push(account.to_string());
    }
    held.sort();
    held
}

/// A caller that belongs to an organization it does NOT manage may not write that
/// organization's Firewall Manager administration: every `PutAdminAccount` it makes is
/// refused with the modelled `InvalidOperationException` naming it and the management
/// account Organizations reports — whichever account the write names, whatever scope it
/// sends, whichever Region it signs for and whatever administration the organization already
/// holds — and the administration is exactly what it was.
#[tokio::test]
async fn a_member_account_may_not_write_the_organizations_administration() {
    for administration in ADMINISTRATION_STATES {
        let (router, engine) = build_router_with_engine();
        let held = seed_administration(&router, &engine, administration).await;

        join_an_organization_managed_by_another_account(&engine);
        let management = reported_management_account(&router, administration).await;
        assert_ne!(
            management,
            caller(),
            "case {administration:?}: the caller must belong to an organization it does not \
             manage for this rule to be about anything"
        );
        let refusal = management_account_refusal(caller(), &management);

        for region in REGIONS {
            for (case, request) in administrator_writes() {
                // Twice: a refusal is not a one-shot that a repeat turns into an answer.
                for round in 1..=2 {
                    let (status, body) = fms(&router, "PutAdminAccount", region, &request).await;
                    let code = error_code(&body);
                    assert_eq!(
                        (status, code.as_str()),
                        (400, "InvalidOperationException"),
                        "case {administration:?} / {case:?} in {region}, call {round}: expected \
                         the modelled InvalidOperationException, got {status} / {code:?} with \
                         {body}"
                    );
                    assert_eq!(
                        error_message(&body),
                        refusal,
                        "case {administration:?} / {case:?} in {region}, call {round}: expected \
                         the refusal to name the calling account and the management account \
                         Organizations reports, got {body}"
                    );
                }
            }
        }

        // Back as the management account of an organization of its own, so what Firewall
        // Manager holds is readable: no write above landed.
        leave_every_organization(&engine);
        become_the_management_account(&router).await;
        if held.is_empty() {
            let (status, body) = fms(
                &router,
                "ListAdminAccountsForOrganization",
                REGIONS[0],
                &json!({}),
            )
            .await;
            let code = error_code(&body);
            assert_eq!(
                (status, code.as_str()),
                (400, "InvalidOperationException"),
                "case {administration:?}: no refused write may have onboarded the organization \
                 to Firewall Manager, so there is still no administration to enumerate, got \
                 {status} / {code:?} with {body}"
            );
        } else {
            let reported = enumerated_administrators(&router, REGIONS[0], administration).await;
            assert_eq!(
                reported, held,
                "case {administration:?}: a refused write must have onboarded no administrator, \
                 got {reported:?}"
            );
        }

        for account in SUBJECT_ACCOUNTS {
            let (status, body) = fms(
                &router,
                "GetAdminScope",
                REGIONS[0],
                &json!({ "AdminAccount": account }),
            )
            .await;
            let code = error_code(&body);
            assert_eq!(
                (status, code.as_str()),
                (400, "ResourceNotFoundException"),
                "case {administration:?} / GetAdminScope({account}): an account no accepted \
                 write named is no administrator, got {status} / {code:?} with {body}"
            );
        }

        // And the write that named the CALLER's own account narrowed nothing: the account is
        // either no administrator at all, or still the default administrator holding the
        // full administrative scope that role carries.
        let (status, body) = fms(
            &router,
            "GetAdminScope",
            REGIONS[0],
            &json!({ "AdminAccount": caller() }),
        )
        .await;
        if held.is_empty() {
            let code = error_code(&body);
            assert_eq!(
                (status, code.as_str()),
                (400, "ResourceNotFoundException"),
                "case {administration:?} / GetAdminScope(the caller's own account): the refused \
                 write must have made it no administrator, got {status} / {code:?} with {body}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {administration:?} / GetAdminScope(the caller's own account): the default \
                 administrator must still be reported, got {status} with {body}"
            );
            let scope = body["AdminScope"].clone();
            assert!(
                all_accounts_enabled(&scope) && scoped_accounts(&scope).is_empty(),
                "case {administration:?} / GetAdminScope(the caller's own account): the refused \
                 write must not have narrowed the default administrator's full scope, got {body}"
            );
        }
    }
}

/// The control, on the other organization the caller can belong to: once it has created an
/// organization of its own it IS that organization's management account, so the same writes
/// are served from Firewall Manager's own state — every account-id form is onboarded and
/// read back with the scope that was sent, an absent scope leaves the stored one as it is,
/// and the invalid scope is answered by this operation's OWN `InvalidInputException` rather
/// than by the refusal above.
#[tokio::test]
async fn the_management_account_writes_the_administration_and_reads_it_back() {
    let (router, engine) = build_router_with_engine();
    leave_every_organization(&engine);
    become_the_management_account(&router).await;
    associate_default_administrator(&router, "an organization of the caller's own").await;

    let mut expected = vec![caller().to_string()];
    for account in SUBJECT_ACCOUNTS {
        // As in the setup above: the organization holds the account before the
        // write names it as its administrator.
        record_member_account(&engine, account);
        let (status, body) = fms(
            &router,
            "PutAdminAccount",
            REGIONS[1],
            &json!({ "AdminAccount": account, "AdminScope": full_scope() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case PutAdminAccount({account}): the management account's write must be accepted, \
             got {status} with {body}"
        );
        let (status, body) = fms(
            &router,
            "GetAdminScope",
            REGIONS[0],
            &json!({ "AdminAccount": account }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case GetAdminScope({account}): the administrator the write onboarded must be \
             reported back, got {status} with {body}"
        );
        assert!(
            all_accounts_enabled(&body["AdminScope"]),
            "case GetAdminScope({account}): expected the full scope the write sent, got {body}"
        );
        expected.push(account.to_string());
    }
    expected.sort();
    assert_eq!(
        enumerated_administrators(&router, REGIONS[0], "every administrator written").await,
        expected,
        "the enumeration must report every administrator the accepted writes onboarded"
    );

    // A narrowed scope is stored as it was sent, not widened to the grant the default
    // administrator holds.
    let narrowed = SUBJECT_ACCOUNTS[0];
    let (status, body) = fms(
        &router,
        "PutAdminAccount",
        REGIONS[0],
        &json!({ "AdminAccount": narrowed, "AdminScope": narrowed_scope() }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case PutAdminAccount({narrowed}) with a narrowed scope: expected 200, got {status} with \
         {body}"
    );
    let (status, body) = fms(
        &router,
        "GetAdminScope",
        REGIONS[1],
        &json!({ "AdminAccount": narrowed }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case GetAdminScope({narrowed}): expected 200, got {status} with {body}"
    );
    let scope = body["AdminScope"].clone();
    assert_eq!(
        (scoped_accounts(&scope), all_accounts_enabled(&scope)),
        (vec![SUBJECT_ACCOUNTS[0].to_string()], false),
        "case GetAdminScope({narrowed}): expected the narrowed scope the write sent, got {body}"
    );

    // The operation "creates or updates an Firewall Manager administrator account"
    // (`smithy_query(query="doc", shape="PutAdminAccount")`), and `AdminScope` is an
    // optional member of that payload — so an UPDATE that sends none configures nothing and
    // leaves the administrator's stored scope as it is, which is this service's reading of an
    // absent optional member of a `Put` payload (`src/ops/put_admin_account.rs:41-44`). The
    // read reports the same narrowed grant.
    let (status, body) = fms(
        &router,
        "PutAdminAccount",
        REGIONS[0],
        &json!({ "AdminAccount": narrowed }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case PutAdminAccount({narrowed}) with no scope: expected 200, got {status} with {body}"
    );
    let (status, body) = fms(
        &router,
        "GetAdminScope",
        REGIONS[0],
        &json!({ "AdminAccount": narrowed }),
    )
    .await;
    let scope = body["AdminScope"].clone();
    assert_eq!(
        (status, scoped_accounts(&scope), all_accounts_enabled(&scope)),
        (200, vec![SUBJECT_ACCOUNTS[0].to_string()], false),
        "case GetAdminScope({narrowed}) after a write with no scope: the stored scope must be \
         unchanged, got {body}"
    );

    // The payload validation a member caller's refusal precedes is this operation's own
    // modelled `InvalidInputException` for the account that may make the call.
    let (status, body) = fms(
        &router,
        "PutAdminAccount",
        REGIONS[0],
        &json!({ "AdminAccount": SUBJECT_ACCOUNTS[1], "AdminScope": invalid_scope() }),
    )
    .await;
    let code = error_code(&body);
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidInputException"),
        "case PutAdminAccount with a scope that grants all accounts and lists accounts too: \
         expected the modelled InvalidInputException, got {status} / {code:?} with {body}"
    );

    // And a write naming the organization's DEFAULT administrator is refused for that
    // account's own reason — its scope is already the whole organization — which is not the
    // management-account refusal: that one is about the CALLER's standing.
    let (status, body) = fms(
        &router,
        "PutAdminAccount",
        REGIONS[0],
        &json!({ "AdminAccount": caller(), "AdminScope": narrowed_scope() }),
    )
    .await;
    let code = error_code(&body);
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidOperationException"),
        "case PutAdminAccount(the default administrator): expected the modelled \
         InvalidOperationException, got {status} / {code:?} with {body}"
    );
    let message = error_message(&body);
    assert!(
        !message.contains("is not the management account of the Organization"),
        "case PutAdminAccount(the default administrator): the caller IS the management account, \
         so this refusal must not be the one that measures a caller against it, got {message:?}"
    );
    assert!(
        message.contains(caller()),
        "case PutAdminAccount(the default administrator): the refusal must name the account it \
         is about, got {message:?}"
    );
}
