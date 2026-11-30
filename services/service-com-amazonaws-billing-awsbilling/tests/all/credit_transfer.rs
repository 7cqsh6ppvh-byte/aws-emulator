// SPDX-License-Identifier: CC0-1.0

//! `TransferCredit`, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about the RULE the operation follows: it MOVES the
//! credit its `creditId` names to the account its `destinationAccountId` names,
//! so that account owns it afterwards and nothing else about the credit changes
//! — the id, the type, every balance, the validity period, the applicable
//! products and the console configuration are kept, and only the credit's
//! sharing settings go with the transfer. The answer reports the credit's
//! available balance (its remaining balance minus any amount reserved for a bill
//! that isn't finalized), the new owner, and the credit's own id as both
//! `sourceCreditId` and `newCreditId`, a transfer creating no credit. A caller
//! that is not the payer of the family, a destination outside the family or
//! already owning the credit, an id no credit is held under, and a credit that
//! has ended or has no available balance are each refused with the error the
//! model declares, and nothing moves. A `dryRun` answers the same and changes
//! nothing; a `clientToken` makes a retry perform nothing.
//!
//! The rows span what the rule generalises over: which account owns the credit
//! and which one receives it, how the request spells the id, how much of the
//! balance is reserved, which optional members the credit records, whether a
//! client token is given, and each documented refusal.
//!
//! The wire harness (`call`, `error_code`, `message`) and the credit builder are
//! the ones `billing_views.rs`, `rejection_fidelity.rs` and `credits.rs` own.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{Credit, CreditAmount};
use service_com_amazonaws_billing_awsbilling::{
    ComAmazonawsBillingAwsbillingState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, ACCOUNT_ID};
use crate::credits::{credit, seed};
use crate::rejection_fidelity::message;

/// A linked account of the same consolidated billing family as the caller.
const MEMBER_A: &str = "210987654321";

/// A second linked account of that family.
const MEMBER_B: &str = "123456789012";

/// A 12-digit account id that is in no consolidated billing family of this
/// emulator.
const OUTSIDE_ACCOUNT: &str = "999999999999";

/// Seconds in a day, for placing a credit's validity period.
const DAY: u64 = 24 * 60 * 60;

/// The member of a `CreditData` that reports who owns the credit — "the account
/// ID that owns the credit" in the modeled `CreditData`
/// (`smithy_query(query="shape",shape="CreditData")`), and the one member a
/// transfer is documented to change.
const OWNER_MEMBER: &str = "accountId";

/// The members of a `CreditData` that carry the credit's sharing settings, which
/// the transfer removes: the accounts "entitled to apply this credit", the
/// sharing configuration, the Cost Category scope that configuration may name,
/// and whether the OWNING account has credit sharing turned on. Source: the same
/// modeled `CreditData`.
///
/// Every member outside these and [`OWNER_MEMBER`] — the console configuration
/// included — must come back unchanged.
const SHARING_MEMBERS: &[&str] = &[
    "shareableAccounts",
    "creditSharingType",
    "costCategoryArn",
    "ruleName",
    "accountHasCreditSharingEnabled",
];

/// One router over ONE shared engine — what `core/router` builds in production,
/// so every call in a test observes the same state — holding `credits` and a
/// consolidated billing family of the caller plus [`MEMBER_A`] and [`MEMBER_B`].
///
/// Most credits are minted by AWS's billing systems rather than by an API of
/// this service, so the ledger is seeded the way those systems would and then
/// driven over the wire (the seam `tests/all/credits.rs` uses).
fn emulator_holding(credits: Vec<Credit>) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let mut state = state.lock();
        state
            .consolidated_billing_family
            .insert(MEMBER_A.to_string(), "Linked Account A".to_string());
        state
            .consolidated_billing_family
            .insert(MEMBER_B.to_string(), "Linked Account B".to_string());
    }
    seed(&engine, credits);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// A `TransferCredit` request body.
fn transfer_body(
    credit_id: &str,
    destination_account_id: &str,
    client_token: Option<&str>,
    dry_run: Option<bool>,
) -> Value {
    let mut body = json!({
        "creditId": credit_id,
        "destinationAccountId": destination_account_id,
    });
    if let Some(token) = client_token {
        body["clientToken"] = json!(token);
    }
    if let Some(flag) = dry_run {
        body["dryRun"] = json!(flag);
    }
    body
}

/// Send one `TransferCredit` call.
async fn transfer(
    router: &MultiServiceRouter,
    credit_id: &str,
    destination_account_id: &str,
    client_token: Option<&str>,
    dry_run: Option<bool>,
) -> (u16, Value) {
    call(
        router,
        "TransferCredit",
        &transfer_body(credit_id, destination_account_id, client_token, dry_run),
    )
    .await
}

/// The `CreditData` `GetCredits` reports for `credit_id` when `account_id` owns
/// it, or `None` when that account owns no such credit — the read every
/// ownership assertion here goes through.
async fn reported_credit(
    router: &MultiServiceRouter,
    account_id: &str,
    credit_id: &str,
) -> Option<Value> {
    let (status, body) = call(
        router,
        "GetCredits",
        &crate::credits::request(account_id, 300),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {credit_id:?}: the credit read must answer, got {status} {body:?}"
    );
    body["credits"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|reported| {
            reported["creditId"].as_str() == Some(credit_id)
                && reported["accountId"].as_str() == Some(account_id)
        })
}

/// The account the STORE holds the credit `credit_id` for, for the rows whose
/// credit no family read reports.
fn stored_owner(engine: &Arc<engine::InMemoryEngine>, credit_id: &str) -> Option<String> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state
        .credit_of_id(credit_id)
        .map(|credit| credit.account_id.clone())
}

/// An amount in `currency_code`, as the store holds one.
fn money(currency_code: &str, currency_amount: &str) -> CreditAmount {
    CreditAmount {
        currency_code: currency_code.to_string(),
        currency_amount: currency_amount.to_string(),
    }
}

/// `days` after the current instant.
fn days_ahead(days: u64) -> SystemTime {
    SystemTime::now() + Duration::from_secs(days * DAY)
}

/// `days` before the current instant.
fn days_behind(days: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(days * DAY)
}

/// One row of the transfer table: the credit the ledger holds, the id the
/// request spells it with, where it goes, and the available balance the answer
/// must report.
struct Row {
    case: &'static str,
    stored: Credit,
    requested_id: &'static str,
    destination: &'static str,
    client_token: Option<&'static str>,
    amount: &'static str,
}

/// The transfers the rule must perform, spanning the owning account, the
/// destination, the id spelling, how much of the balance is reserved, the
/// optional members the credit records, and whether a client token is given.
fn rows() -> Vec<Row> {
    let mut reserved = credit("4", ACCOUNT_ID);
    reserved.remaining_amount = money("USD", "100.00");
    // "The estimated remaining balance, including in-flight (open) bills that
    // have not yet been finalized" — 60.00 of the balance is reserved for a bill
    // that isn't finalized, so 40.00 is available.
    reserved.estimated_amount = Some(money("USD", "40.00"));

    let mut member_credit = credit("2", MEMBER_A);
    member_credit.remaining_amount = money("EUR", "250.50");
    member_credit.initial_amount = money("EUR", "300.00");

    let mut padded = credit("0042", ACCOUNT_ID);
    padded.remaining_amount = money("USD", "0.01");
    padded.initial_amount = money("USD", "0.01");

    let mut restricted = credit("5", ACCOUNT_ID);
    restricted.end_date = Some(days_ahead(30));
    restricted.applicable_product_names =
        vec!["Amazon EC2".to_string(), "Amazon S3".to_string()];
    restricted.purchase_type_applications = vec!["RESERVED_INSTANCE".to_string()];
    restricted.application_type = Some("AFTER_DISCOUNTS".to_string());
    restricted.credit_status = Some("ENABLED".to_string());

    let mut shared = credit("6", ACCOUNT_ID);
    shared.shareable_accounts = vec![MEMBER_B.to_string()];
    shared.credit_sharing_type = Some("COST_CATEGORY_RULE".to_string());
    shared.cost_category_arn =
        Some("arn:aws:ce::000000000000:costcategory/shared".to_string());
    shared.rule_name = Some("engineering".to_string());
    shared.account_has_credit_sharing_enabled = Some(true);
    shared.credit_console_visibility = Some("VISIBLE".to_string());

    let mut large = credit("7", MEMBER_B);
    large.remaining_amount = money("USD", "99999999.99");
    large.initial_amount = money("USD", "99999999.99");

    vec![
        Row {
            case: "the payer's own credit to a member account",
            stored: credit("1", ACCOUNT_ID),
            requested_id: "1",
            destination: MEMBER_A,
            client_token: None,
            amount: "100.00",
        },
        Row {
            case: "a member account's credit to the payer",
            stored: member_credit,
            requested_id: "2",
            destination: ACCOUNT_ID,
            client_token: Some("token-member-to-payer"),
            amount: "250.50",
        },
        Row {
            case: "one member account's credit to another",
            stored: credit("3", MEMBER_A),
            requested_id: "3",
            destination: MEMBER_B,
            client_token: None,
            amount: "100.00",
        },
        Row {
            case: "a credit with an amount reserved for a bill that isn't finalized",
            stored: reserved,
            requested_id: "4",
            destination: MEMBER_A,
            client_token: None,
            amount: "40.00",
        },
        Row {
            case: "a credit the ledger holds under a padded id, named plainly",
            stored: padded,
            requested_id: "42",
            destination: MEMBER_B,
            client_token: Some("token-padded-id"),
            amount: "0.01",
        },
        Row {
            case: "a credit with an end date in the future and several restrictions",
            stored: restricted,
            requested_id: "5",
            destination: MEMBER_A,
            client_token: None,
            amount: "100.00",
        },
        Row {
            case: "a credit carrying every sharing setting",
            stored: shared,
            requested_id: "6",
            destination: MEMBER_B,
            client_token: None,
            amount: "100.00",
        },
        Row {
            case: "a credit whose balance is the largest the rows hold",
            stored: large,
            requested_id: "7",
            destination: ACCOUNT_ID,
            client_token: None,
            amount: "99999999.99",
        },
    ]
}

#[tokio::test]
async fn a_transfer_moves_the_credit_and_changes_nothing_else() {
    for row in rows() {
        let stored_id = row.stored.credit_id.clone();
        let owner = row.stored.account_id.clone();
        let (router, _engine) = emulator_holding(vec![row.stored.clone()]);

        let before = reported_credit(&router, &owner, &stored_id)
            .await
            .unwrap_or_else(|| panic!("case {:?}: the seeded credit must be reported", row.case));

        let (status, body) = transfer(
            &router,
            row.requested_id,
            row.destination,
            row.client_token,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the transfer to succeed, got {status} {body:?}",
            row.case
        );
        // The credit keeps its id, so both reported ids are the id the ledger
        // holds it under — whichever spelling the request used.
        assert_eq!(
            body["sourceCreditId"].as_str(),
            Some(stored_id.as_str()),
            "case {:?}: expected sourceCreditId {stored_id:?}, got {body:?}",
            row.case
        );
        assert_eq!(
            body["newCreditId"].as_str(),
            Some(stored_id.as_str()),
            "case {:?}: expected newCreditId {stored_id:?}, got {body:?}",
            row.case
        );
        assert_eq!(
            body["destinationAccountId"].as_str(),
            Some(row.destination),
            "case {:?}: expected destinationAccountId {:?}, got {body:?}",
            row.case,
            row.destination
        );
        assert_eq!(
            body["amount"].as_str(),
            Some(row.amount),
            "case {:?}: expected amount {:?}, got {body:?}",
            row.case,
            row.amount
        );
        assert_eq!(
            body["dryRun"].as_bool(),
            Some(false),
            "case {:?}: expected dryRun false, got {body:?}",
            row.case
        );

        // The former owner no longer owns it, and the destination does.
        assert!(
            reported_credit(&router, &owner, &stored_id).await.is_none(),
            "case {:?}: the former owner {owner:?} must no longer own the credit",
            row.case
        );
        let after = reported_credit(&router, row.destination, &stored_id)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the destination {:?} must own the credit",
                    row.case, row.destination
                )
            });

        // Only the owner and the sharing settings may differ: every other
        // member the read reported before the transfer comes back unchanged.
        for (member, was) in before.as_object().expect("the read reports an object") {
            if member == OWNER_MEMBER || SHARING_MEMBERS.contains(&member.as_str()) {
                continue;
            }
            assert_eq!(
                after.get(member),
                Some(was),
                "case {:?}: expected {member} to be kept as {was:?}, got {:?}",
                row.case,
                after.get(member)
            );
        }
        for member in SHARING_MEMBERS {
            assert!(
                after.get(*member).is_none_or(Value::is_null),
                "case {:?}: expected the sharing setting {member} to be removed, got {:?}",
                row.case,
                after.get(*member)
            );
        }
    }
}

#[tokio::test]
async fn a_dry_run_reports_the_transfer_without_performing_it() {
    for row in rows() {
        let stored_id = row.stored.credit_id.clone();
        let owner = row.stored.account_id.clone();
        let (router, _engine) = emulator_holding(vec![row.stored.clone()]);

        let before = reported_credit(&router, &owner, &stored_id)
            .await
            .unwrap_or_else(|| panic!("case {:?}: the seeded credit must be reported", row.case));

        let (status, body) = transfer(
            &router,
            row.requested_id,
            row.destination,
            row.client_token,
            Some(true),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the dry run to answer, got {status} {body:?}",
            row.case
        );
        assert_eq!(
            (
                body["sourceCreditId"].as_str(),
                body["destinationAccountId"].as_str(),
                body["amount"].as_str(),
                body["dryRun"].as_bool(),
            ),
            (
                Some(stored_id.as_str()),
                Some(row.destination),
                Some(row.amount),
                Some(true),
            ),
            "case {:?}: expected the dry run to report the transfer it would make, got {body:?}",
            row.case
        );
        // "A dry run omits this field": no credit was moved, so none is named.
        assert!(
            body.get("newCreditId").is_none_or(Value::is_null),
            "case {:?}: a dry run omits newCreditId, got {body:?}",
            row.case
        );

        // Nothing changed: the credit is still the former owner's, with every
        // member it had — its sharing settings included.
        let after = reported_credit(&router, &owner, &stored_id)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: a dry run must leave the credit with {owner:?}",
                    row.case
                )
            });
        assert_eq!(
            after, before,
            "case {:?}: a dry run must change nothing about the credit",
            row.case
        );

        // And the transfer the dry run validated is still available to make.
        let (status, body) = transfer(
            &router,
            row.requested_id,
            row.destination,
            row.client_token,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: the dry run must not consume the transfer, got {status} {body:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_retry_with_the_same_client_token_performs_nothing_further() {
    let (router, _engine) = emulator_holding(vec![
        credit("1", ACCOUNT_ID),
        credit("2", ACCOUNT_ID),
    ]);
    let token = "token-retried";

    let (status, first) = transfer(&router, "1", MEMBER_A, Some(token), None).await;
    assert_eq!(
        status, 200,
        "case \"the first transfer\": expected it to succeed, got {status} {first:?}"
    );

    // "If you retry a successful request with the same client token and
    // parameters, the retry completes without performing any further actions."
    // The same answer, whichever spelling of the id the retry uses — a creditId
    // is the number its digits denote.
    for (case, requested_id) in [("the same id", "1"), ("the same id, padded", "0001")] {
        let (status, retried) = transfer(&router, requested_id, MEMBER_A, Some(token), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the retry to answer, got {status} {retried:?}"
        );
        assert_eq!(
            retried, first,
            "case {case:?}: expected the retry to repeat the first answer"
        );
    }
    // The credit moved ONCE: it belongs to the destination, and to nobody else.
    assert!(
        reported_credit(&router, MEMBER_A, "1").await.is_some(),
        "case \"after the retries\": the destination must own the credit"
    );

    // "If you reuse a client token with different parameters, the request fails
    // with a ValidationException" — a different credit, and a different
    // destination, are each different parameters.
    for (case, credit_id, destination) in [
        ("a different credit under the same token", "2", MEMBER_A),
        ("a different destination under the same token", "1", MEMBER_B),
    ] {
        let (status, body) = transfer(&router, credit_id, destination, Some(token), None).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the modeled refusal, got {status} {body:?}"
        );
        let stated = message(&body);
        assert!(
            stated.contains("clientToken"),
            "case {case:?}: expected the refusal to name clientToken, got {stated:?}"
        );
    }
    // Neither reuse moved anything: the second credit is still the payer's.
    assert!(
        reported_credit(&router, ACCOUNT_ID, "2").await.is_some(),
        "case \"after the refused reuses\": the second credit must not have moved"
    );

    // "The payer can transfer the credit back" — a transfer of its own, under
    // its own token.
    let (status, back) = transfer(&router, "1", ACCOUNT_ID, Some("token-back"), None).await;
    assert_eq!(
        status, 200,
        "case \"transferred back\": expected the transfer back to succeed, got {status} {back:?}"
    );
    assert!(
        reported_credit(&router, ACCOUNT_ID, "1").await.is_some(),
        "case \"transferred back\": the payer must own the credit again"
    );
}

/// One row of the refusal table: the ledger the world holds, what the request
/// names, and the modeled refusal the rule answers with.
struct Refusal {
    case: &'static str,
    stored: Credit,
    requested_id: &'static str,
    destination: &'static str,
    status: u16,
    code: &'static str,
    /// Text the refusal must state, so the caller learns which rule stopped it.
    states: &'static str,
}

fn refusals() -> Vec<Refusal> {
    let mut ended = credit("20", ACCOUNT_ID);
    ended.end_date = Some(days_behind(1));

    let mut exhausted = credit("21", ACCOUNT_ID);
    exhausted.remaining_amount = money("USD", "0.00");

    let mut fully_reserved = credit("22", ACCOUNT_ID);
    fully_reserved.remaining_amount = money("USD", "100.00");
    // Every unit of the balance is reserved for a bill that isn't finalized, so
    // the credit has a remaining balance but NO available balance.
    fully_reserved.estimated_amount = Some(money("USD", "0.00"));

    vec![
        Refusal {
            case: "an id no credit is held under",
            stored: credit("23", ACCOUNT_ID),
            requested_id: "999",
            destination: MEMBER_A,
            status: 404,
            code: "ResourceNotFoundException",
            states: "999",
        },
        Refusal {
            case: "a destination outside the consolidated billing family",
            stored: credit("24", ACCOUNT_ID),
            requested_id: "24",
            destination: OUTSIDE_ACCOUNT,
            status: 400,
            code: "ValidationException",
            states: "destinationAccountId",
        },
        Refusal {
            case: "a destination that already owns the credit",
            stored: credit("25", MEMBER_A),
            requested_id: "25",
            destination: MEMBER_A,
            status: 400,
            code: "ValidationException",
            states: "destinationAccountId",
        },
        Refusal {
            case: "a credit that has ended",
            stored: ended,
            requested_id: "20",
            destination: MEMBER_A,
            status: 409,
            code: "ConflictException",
            states: "has ended",
        },
        Refusal {
            case: "a credit with no remaining balance",
            stored: exhausted,
            requested_id: "21",
            destination: MEMBER_A,
            status: 409,
            code: "ConflictException",
            states: "no available balance",
        },
        Refusal {
            case: "a credit whose whole balance is reserved for an unfinalized bill",
            stored: fully_reserved,
            requested_id: "22",
            destination: MEMBER_A,
            status: 409,
            code: "ConflictException",
            states: "no available balance",
        },
        Refusal {
            case: "a credit owned by an account outside the family",
            stored: credit("26", OUTSIDE_ACCOUNT),
            requested_id: "26",
            destination: MEMBER_A,
            status: 403,
            code: "AccessDeniedException",
            states: "payer of both accounts",
        },
    ]
}

#[tokio::test]
async fn a_transfer_the_rules_forbid_is_refused_and_moves_nothing() {
    for row in refusals() {
        let stored_id = row.stored.credit_id.clone();
        let owner = row.stored.account_id.clone();
        let (router, engine) = emulator_holding(vec![row.stored.clone()]);

        let (status, body) = transfer(&router, row.requested_id, row.destination, None, None).await;
        assert_eq!(
            status, row.status,
            "case {:?}: expected HTTP {}, got {status} {body:?}",
            row.case, row.status
        );
        assert_eq!(
            error_code(&body),
            row.code,
            "case {:?}: expected {}, got {body:?}",
            row.case,
            row.code
        );
        let stated = message(&body);
        assert!(
            stated.contains(row.states),
            "case {:?}: expected the refusal to state {:?}, got {stated:?}",
            row.case,
            row.states
        );
        assert_eq!(
            stored_owner(&engine, &stored_id).as_deref(),
            Some(owner.as_str()),
            "case {:?}: a refused transfer moves nothing",
            row.case
        );

        // A dry run of the same request is refused the same way: a dry run
        // validates the request, so it answers every rule the transfer does.
        let (dry_status, dry_body) =
            transfer(&router, row.requested_id, row.destination, None, Some(true)).await;
        assert_eq!(
            (dry_status, error_code(&dry_body)),
            (row.status, row.code.to_string()),
            "case {:?}: expected the dry run to be refused the same way, got {dry_status} \
             {dry_body:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn only_the_payer_of_the_billing_family_may_transfer_a_credit() {
    // "You must be the payer of both accounts." The caller pays for the accounts
    // of the consolidated billing family it is the management account of, so a
    // caller that is not that account may move no credit of it — however the
    // request is spelled, and whichever member accounts it names.
    for (case, destination) in [
        ("to a member account", MEMBER_A),
        ("to another member account", MEMBER_B),
    ] {
        let (router, engine) = emulator_holding(vec![credit("1", ACCOUNT_ID)]);
        {
            let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
            // The family is paid for by another account, so the caller is not
            // its payer.
            state.lock().billing_family_management_account_id = MEMBER_B.to_string();
        }

        let (status, body) = transfer(&router, "1", destination, None, None).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected the modeled refusal, got {status} {body:?}"
        );
        assert_eq!(
            message(&body),
            "You must be the payer of both accounts.",
            "case {case:?}: expected the documented sentence for this refusal"
        );
        assert_eq!(
            stored_owner(&engine, "1").as_deref(),
            Some(ACCOUNT_ID),
            "case {case:?}: a refused transfer moves nothing"
        );
    }
}

#[tokio::test]
async fn a_transfer_removes_the_credit_s_stored_sharing_preferences() {
    // The credit's sharing settings are also the `credit/{creditId}/{option}`
    // preferences stored for it, every option but `status` being a sharing key:
    // "the transfer removes the credit's sharing settings. The new owner or the
    // payer can set them again." The credit's own status preference, and the
    // preferences of OTHER credits, are not sharing settings of this credit and
    // stay.
    let (router, _engine) = emulator_holding(vec![
        credit("1", ACCOUNT_ID),
        credit("2", ACCOUNT_ID),
    ]);
    let keys = [
        ("credit/1/sharing", "DISABLED"),
        ("credit/1/status", "ENABLED"),
        ("credit/2/sharing", "DISABLED"),
    ];
    let pairs: Vec<Value> = keys
        .iter()
        .map(|(key, value)| json!({ "key": key, "value": value }))
        .collect();
    for pair in pairs {
        let (status, body) = call(
            &router,
            "UpdateBillingPreferences",
            &json!({
                "feature": "CREDIT_PREFERENCE_OPTIONS",
                "billingPreferencesPerKey": [pair],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"seeding the preferences\": expected the update to succeed, got {status} \
             {body:?}"
        );
    }

    let (status, body) = transfer(&router, "1", MEMBER_A, None, None).await;
    assert_eq!(
        status, 200,
        "case \"the transfer\": expected it to succeed, got {status} {body:?}"
    );

    let (status, body) = call(
        &router,
        "GetBillingPreferences",
        &json!({ "features": ["CREDIT_PREFERENCE_OPTIONS"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"after the transfer\": the preference read must answer, got {status} {body:?}"
    );
    let stored: Vec<(String, String)> = body["billingPreferences"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            let field = |name: &str| entry[name].as_str().unwrap_or_default().to_string();
            (field("key"), field("value"))
        })
        .collect();
    assert_eq!(
        stored,
        vec![
            ("credit/1/status".to_string(), "ENABLED".to_string()),
            ("credit/2/sharing".to_string(), "DISABLED".to_string()),
        ],
        "case \"after the transfer\": expected only the moved credit's sharing preference gone"
    );
}
