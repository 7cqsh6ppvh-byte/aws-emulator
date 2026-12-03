// SPDX-License-Identifier: CC0-1.0

//! `SplitCredit`, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about the RULE the operation follows: it divides the
//! AVAILABLE balance of the credit its `creditId` names — the remaining balance
//! minus any amount reserved for a bill that isn't finalized — into one new
//! credit per requested portion, owned by the account that owns the credit, and
//! cancels the original credit, which keeps exactly the amount that was
//! reserved. The new credits keep the original's end date and applicable
//! products, and a portion that carries no description gets the original's
//! description followed by its position in the request. The answer reports the
//! credit that was split, and the new credits with their ids and amounts in the
//! order of the portions. Portions that do not add up to exactly the available
//! balance, a portion below the documented minimum or finer than the credit's
//! currency, a caller that neither owns the credit nor pays for the account that
//! does, an id no credit is held under, a credit a split already cancelled, and
//! a split that would take the credit's split family past its credit limit are
//! each refused with the error the model declares, and nothing is created. A
//! `dryRun` reports the same amounts without ids and changes nothing; a
//! `clientToken` makes a retry perform nothing.
//!
//! The rows span what the rule generalises over: how many portions are
//! requested (two up to the 99 the model admits), how they divide the balance,
//! which precision they are written with, which currency the credit is in, how
//! much of its balance is reserved, which account owns it, how the request
//! spells its id, whether a portion carries its own description, whether a
//! client token is given, and each documented refusal.
//!
//! The wire harness (`call`, `error_code`, `now_secs`) and the credit builder
//! are the ones `billing_views.rs`, `rejection_fidelity.rs` and `credits.rs`
//! own.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{Credit, CreditAmount};
use service_com_amazonaws_billing_awsbilling::{
    ComAmazonawsBillingAwsbillingState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, now_secs, ACCOUNT_ID};
use crate::credits::{credit, seed};
use crate::rejection_fidelity::message;

/// A linked account of the same consolidated billing family as the caller.
const MEMBER_ACCOUNT: &str = "210987654321";

/// A 12-digit account id that is in no consolidated billing family of this
/// emulator.
const OUTSIDE_ACCOUNT: &str = "999999999999";

/// Seconds in a day, for placing a credit's validity period and the period a
/// read asks about.
const DAY: u64 = 24 * 60 * 60;

/// The `CreditStatus` of a credit that participates in no billing run — what a
/// cancelled credit records (the modeled `CreditData$creditStatus`: "whether the
/// credit participates in billing runs. Valid values: `ENABLED`, `DISABLED`").
const CANCELLED_STATUS: &str = "DISABLED";

/// One router over ONE shared engine — what `core/router` builds in production,
/// so every call in a test observes the same state — holding `credits` and a
/// consolidated billing family of the caller plus [`MEMBER_ACCOUNT`].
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
            .insert(MEMBER_ACCOUNT.to_string(), "Linked Account".to_string());
    }
    seed(&engine, credits);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// An amount in `currency_code`, as the store holds one.
fn money(currency_code: &str, currency_amount: &str) -> CreditAmount {
    CreditAmount {
        currency_code: currency_code.to_string(),
        currency_amount: currency_amount.to_string(),
    }
}

/// A stored credit of `account_id` whose whole balance is `remaining` of
/// `currency_code`, unused and unreserved.
fn credit_of(credit_id: &str, account_id: &str, currency_code: &str, remaining: &str) -> Credit {
    let mut one = credit(credit_id, account_id);
    one.initial_amount = money(currency_code, remaining);
    one.remaining_amount = money(currency_code, remaining);
    one
}

/// `days` after the current instant.
fn days_ahead(days: u64) -> SystemTime {
    SystemTime::now() + Duration::from_secs(days * DAY)
}

/// One portion of a split, as a request states it.
#[derive(Debug, Clone)]
struct Portion {
    amount: String,
    description: Option<String>,
}

/// A portion of `amount` that carries no description, so the split generates
/// one.
fn portion(amount: &str) -> Portion {
    Portion {
        amount: amount.to_string(),
        description: None,
    }
}

/// A portion of `amount` carrying its own description.
fn described(amount: &str, description: &str) -> Portion {
    Portion {
        amount: amount.to_string(),
        description: Some(description.to_string()),
    }
}

/// A `SplitCredit` request body.
fn split_body(
    credit_id: &str,
    portions: &[Portion],
    client_token: Option<&str>,
    dry_run: Option<bool>,
) -> Value {
    let portions: Vec<Value> = portions
        .iter()
        .map(|one| match one.description.as_deref() {
            Some(description) => json!({ "amount": one.amount, "description": description }),
            None => json!({ "amount": one.amount }),
        })
        .collect();
    let mut body = json!({ "creditId": credit_id, "portions": portions });
    if let Some(token) = client_token {
        body["clientToken"] = json!(token);
    }
    if let Some(flag) = dry_run {
        body["dryRun"] = json!(flag);
    }
    body
}

/// Send one `SplitCredit` call.
async fn split(
    router: &MultiServiceRouter,
    credit_id: &str,
    portions: &[Portion],
    client_token: Option<&str>,
    dry_run: Option<bool>,
) -> (u16, Value) {
    call(
        router,
        "SplitCredit",
        &split_body(credit_id, portions, client_token, dry_run),
    )
    .await
}

/// Every `CreditData` `GetCredits` reports for `account_id`, read as the payer
/// of the family so a member account's credits are reported too.
///
/// `endDate` is left out of the request, which the operation documents as "the
/// current date" — the instant the read is taken, so a credit a split created
/// moments earlier is inside the period.
async fn reported_credits(router: &MultiServiceRouter, account_id: &str) -> Vec<Value> {
    let body = json!({
        "accountId": account_id,
        "startDate": now_secs() - (30 * DAY) as i64,
        "payerAccountFlag": true,
    });
    let (status, answered) = call(router, "GetCredits", &body).await;
    assert_eq!(
        status, 200,
        "the credit read for {account_id} must answer, got {status} {answered:?}"
    );
    answered["credits"].as_array().cloned().unwrap_or_default()
}

/// The `CreditData` `GetCredits` reports for `credit_id`, or `None` when that
/// account holds no such credit.
async fn reported_credit(
    router: &MultiServiceRouter,
    account_id: &str,
    credit_id: &str,
) -> Option<Value> {
    reported_credits(router, account_id)
        .await
        .into_iter()
        .find(|reported| reported["creditId"].as_str() == Some(credit_id))
}

/// The `creditId`s a `SplitCredit` answer reports, in the order it reported
/// them.
fn child_ids(body: &Value) -> Vec<String> {
    body["childCredits"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|child| child["creditId"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// One row of the split table: the credit the ledger holds, the id the request
/// spells it with, the portions it asks for, and what the answer and the ledger
/// must then report.
struct Row {
    case: &'static str,
    stored: Credit,
    requested_id: String,
    portions: Vec<Portion>,
    /// The amount of each new credit, in the order of the portions.
    amounts: Vec<String>,
    /// The description of each new credit: the portion's own, or the one the
    /// split generates from the original credit's description.
    descriptions: Vec<String>,
    client_token: Option<&'static str>,
    /// The unused balance the original credit is left with: the amount that was
    /// reserved for a bill that isn't finalized.
    reserved: String,
}

/// The splits the rule must perform.
fn rows() -> Vec<Row> {
    let mut restricted = credit_of("3", MEMBER_ACCOUNT, "EUR", "300.00");
    restricted.end_date = Some(days_ahead(30));
    restricted.applicable_product_names =
        vec!["Amazon EC2".to_string(), "Amazon S3".to_string()];
    restricted.purchase_type_applications = vec!["RESERVED_INSTANCE".to_string()];
    restricted.application_type = Some("AFTER_DISCOUNTS".to_string());
    restricted.credit_status = Some("ENABLED".to_string());

    let mut reserved = credit_of("4", ACCOUNT_ID, "USD", "1000.00");
    // "The estimated remaining balance, including in-flight (open) bills that
    // have not yet been finalized" — 400.00 of the balance is reserved for a
    // bill that isn't finalized, so 600.00 is available to split.
    reserved.estimated_amount = Some(money("USD", "600.00"));

    // The most portions one split may take: the modeled `SplitPortions` is
    // `@length` 2..99, and "the limit of 100 credits includes the credit that
    // you split, so a credit with no earlier splits can take at most 99
    // portions".
    let most_portions: Vec<Portion> = (0..99).map(|_| portion("100.00")).collect();
    let most_amounts: Vec<String> = (0..99).map(|_| "100.00".to_string()).collect();
    let most_descriptions: Vec<String> = (1..=99)
        .map(|position| format!("credit 6 - {position}/99"))
        .collect();

    vec![
        Row {
            case: "two equal portions of the payer's own credit",
            stored: credit_of("1", ACCOUNT_ID, "USD", "1000.00"),
            requested_id: "1".to_string(),
            portions: vec![portion("500.00"), portion("500.00")],
            amounts: vec!["500.00".to_string(), "500.00".to_string()],
            descriptions: vec![
                "credit 1 - 1/2".to_string(),
                "credit 1 - 2/2".to_string(),
            ],
            client_token: None,
            reserved: "0.00".to_string(),
        },
        Row {
            case: "three unequal portions, one carrying its own description",
            stored: credit_of("2", ACCOUNT_ID, "USD", "1234.56"),
            requested_id: "2".to_string(),
            portions: vec![
                described("1000.00", "engineering share"),
                portion("100.00"),
                portion("134.56"),
            ],
            amounts: vec![
                "1000.00".to_string(),
                "100.00".to_string(),
                "134.56".to_string(),
            ],
            descriptions: vec![
                "engineering share".to_string(),
                "credit 2 - 2/3".to_string(),
                "credit 2 - 3/3".to_string(),
            ],
            client_token: Some("token-three-portions"),
            reserved: "0.00".to_string(),
        },
        Row {
            case: "a member account's credit, split by the payer of the family",
            stored: restricted,
            requested_id: "3".to_string(),
            portions: vec![portion("150.00"), portion("150.00")],
            amounts: vec!["150.00".to_string(), "150.00".to_string()],
            descriptions: vec![
                "credit 3 - 1/2".to_string(),
                "credit 3 - 2/2".to_string(),
            ],
            client_token: None,
            reserved: "0.00".to_string(),
        },
        Row {
            case: "a credit with an amount reserved for a bill that isn't finalized",
            stored: reserved,
            requested_id: "4".to_string(),
            portions: vec![portion("300.00"), portion("300.00")],
            amounts: vec!["300.00".to_string(), "300.00".to_string()],
            descriptions: vec![
                "credit 4 - 1/2".to_string(),
                "credit 4 - 2/2".to_string(),
            ],
            client_token: None,
            reserved: "400.00".to_string(),
        },
        Row {
            case: "a credit the ledger holds under a padded id, named plainly",
            stored: credit_of("0042", ACCOUNT_ID, "USD", "250.00"),
            requested_id: "42".to_string(),
            portions: vec![portion("125.00"), portion("125.00")],
            amounts: vec!["125.00".to_string(), "125.00".to_string()],
            descriptions: vec![
                "credit 0042 - 1/2".to_string(),
                "credit 0042 - 2/2".to_string(),
            ],
            client_token: Some("token-padded-id"),
            reserved: "0.00".to_string(),
        },
        Row {
            case: "portions at the documented minimum, in the finest precision the model admits",
            stored: credit_of("5", ACCOUNT_ID, "GBP", "200.00"),
            requested_id: "5".to_string(),
            // The modeled `DecimalAmountString` is "a decimal string with at
            // most six decimal places", and the minimum is "at least 100.00 in
            // the currency of the credit" — so both spellings state a portion
            // exactly at that bound.
            portions: vec![portion("100.000000"), portion("100")],
            amounts: vec!["100.00".to_string(), "100.00".to_string()],
            descriptions: vec![
                "credit 5 - 1/2".to_string(),
                "credit 5 - 2/2".to_string(),
            ],
            client_token: None,
            reserved: "0.00".to_string(),
        },
        Row {
            case: "the most portions one split may take",
            stored: credit_of("6", ACCOUNT_ID, "USD", "9900.00"),
            requested_id: "6".to_string(),
            portions: most_portions,
            amounts: most_amounts,
            descriptions: most_descriptions,
            client_token: None,
            reserved: "0.00".to_string(),
        },
    ]
}

#[tokio::test]
async fn a_split_divides_the_available_balance_into_the_requested_credits() {
    for row in rows() {
        let case = row.case;
        let stored_id = row.stored.credit_id.clone();
        let owner = row.stored.account_id.clone();
        let currency = row.stored.remaining_amount.currency_code.clone();
        let (router, _engine) = emulator_holding(vec![row.stored.clone()]);

        let before = reported_credit(&router, &owner, &stored_id)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the seeded credit must be reported"));

        let (status, body) = split(
            &router,
            &row.requested_id,
            &row.portions,
            row.client_token,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the split must answer 200, got {status} {body:?}"
        );
        assert_eq!(
            body["parentCreditId"].as_str(),
            Some(stored_id.as_str()),
            "case {case:?}: parentCreditId must be the id the ledger holds the credit \
             under, got {body:?}"
        );
        assert_eq!(
            body["dryRun"].as_bool(),
            Some(false),
            "case {case:?}: a performed split must report dryRun false, got {body:?}"
        );

        let children = body["childCredits"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            children.len(),
            row.amounts.len(),
            "case {case:?}: one new credit per portion, got {body:?}"
        );
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for (index, (child, expected)) in children.iter().zip(&row.amounts).enumerate() {
            assert_eq!(
                child["amount"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: new credit {index} must report amount {expected}, got {child:?}"
            );
            let id = child["creditId"].as_str().unwrap_or_default().to_string();
            assert!(
                !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()),
                "case {case:?}: new credit {index} must report a creditId, got {child:?}"
            );
            assert_ne!(
                id, stored_id,
                "case {case:?}: a split creates new credits, so none of them is the credit \
                 it split"
            );
            assert!(
                ids.insert(id.clone()),
                "case {case:?}: creditId {id} was reported for two new credits"
            );

            let reported = reported_credit(&router, &owner, &id)
                .await
                .unwrap_or_else(|| {
                    panic!("case {case:?}: new credit {id} must be read back, index {index}")
                });
            assert_eq!(
                reported["accountId"].as_str(),
                Some(owner.as_str()),
                "case {case:?}: the new credits are in the same account, got {reported:?}"
            );
            assert_eq!(
                reported["remainingAmount"],
                json!({ "currencyCode": currency, "currencyAmount": expected }),
                "case {case:?}: new credit {id} must hold its portion, got {reported:?}"
            );
            assert_eq!(
                reported["initialAmount"], reported["remainingAmount"],
                "case {case:?}: nothing has been applied out of new credit {id}, got \
                 {reported:?}"
            );
            assert!(
                reported["estimatedAmount"].is_null() && reported["exhaustDate"].is_null(),
                "case {case:?}: new credit {id} has no in-flight application and is not \
                 exhausted, got {reported:?}"
            );
            assert_eq!(
                reported["endDate"], before["endDate"],
                "case {case:?}: new credit {id} keeps the original's end date, got {reported:?}"
            );
            assert_eq!(
                reported["applicableProductNames"], before["applicableProductNames"],
                "case {case:?}: new credit {id} keeps the original's applicable products, \
                 got {reported:?}"
            );
            assert_eq!(
                reported["creditType"], before["creditType"],
                "case {case:?}: new credit {id} is the same kind of credit, got {reported:?}"
            );
            assert_eq!(
                reported["applicationType"], before["applicationType"],
                "case {case:?}: new credit {id} keeps the original's place in bill \
                 computation, got {reported:?}"
            );
            assert_eq!(
                reported["purchaseTypeApplications"], before["purchaseTypeApplications"],
                "case {case:?}: new credit {id} keeps the original's purchase types, got \
                 {reported:?}"
            );
            assert_eq!(
                reported["creditStatus"], before["creditStatus"],
                "case {case:?}: new credit {id} participates in billing runs as the \
                 original did, got {reported:?}"
            );
            assert_eq!(
                reported["description"].as_str(),
                Some(row.descriptions[index].as_str()),
                "case {case:?}: new credit {id} must carry description {:?}, got {reported:?}",
                row.descriptions[index]
            );
        }

        let parent = reported_credit(&router, &owner, &stored_id)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the credit that was split must be reported"));
        assert_eq!(
            parent["remainingAmount"]["currencyAmount"].as_str(),
            Some(row.reserved.as_str()),
            "case {case:?}: the original keeps only the reserved amount, got {parent:?}"
        );
        assert_eq!(
            parent["creditStatus"].as_str(),
            Some(CANCELLED_STATUS),
            "case {case:?}: the split cancels the original credit, got {parent:?}"
        );
        if row.reserved == "0.00" {
            assert!(
                parent["exhaustDate"].is_number(),
                "case {case:?}: the original's balance reached zero at the split, got {parent:?}"
            );
        } else {
            assert_eq!(
                parent["estimatedAmount"]["currencyAmount"].as_str(),
                Some("0.00"),
                "case {case:?}: the original has no available balance left, got {parent:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_dry_run_reports_the_credits_it_would_create_and_changes_nothing() {
    let (router, _engine) = emulator_holding(vec![credit_of("1", ACCOUNT_ID, "USD", "500.00")]);
    let before = reported_credits(&router, ACCOUNT_ID).await;

    let portions = [portion("200.00"), portion("300.00")];
    let (status, body) = split(&router, "1", &portions, Some("token-dry-run"), Some(true)).await;
    assert_eq!(
        status, 200,
        "case \"dry run\": the split must answer 200, got {status} {body:?}"
    );
    assert_eq!(
        body["dryRun"].as_bool(),
        Some(true),
        "case \"dry run\": the answer must state it was a dry run, got {body:?}"
    );
    let children = body["childCredits"].as_array().cloned().unwrap_or_default();
    let amounts: Vec<&str> = children
        .iter()
        .map(|child| child["amount"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        amounts,
        vec!["200.00", "300.00"],
        "case \"dry run\": the amounts it would create, in the order of the portions, got \
         {body:?}"
    );
    assert!(
        children.iter().all(|child| child["creditId"].is_null()),
        "case \"dry run\": a dry run creates no credit, so it reports no creditId, got {body:?}"
    );

    assert_eq!(
        reported_credits(&router, ACCOUNT_ID).await,
        before,
        "case \"dry run\": a dry run must leave every credit exactly as it stood"
    );

    // Nothing was recorded for the token either, so the same request without the
    // dry run performs the split it reported.
    let (status, performed) = split(&router, "1", &portions, Some("token-dry-run"), None).await;
    assert_eq!(
        status, 200,
        "case \"dry run then perform\": the split must answer 200, got {status} {performed:?}"
    );
    assert_eq!(
        performed["dryRun"].as_bool(),
        Some(false),
        "case \"dry run then perform\": the performed split must report dryRun false, got \
         {performed:?}"
    );
    assert_eq!(
        child_ids(&performed).len(),
        2,
        "case \"dry run then perform\": the performed split must report both new credits' \
         ids, got {performed:?}"
    );
}

#[tokio::test]
async fn a_retry_with_the_same_client_token_performs_no_further_split() {
    let (router, _engine) = emulator_holding(vec![credit_of("1", ACCOUNT_ID, "USD", "600.00")]);
    let portions = [portion("300.00"), portion("300.00")];

    let (status, first) = split(&router, "1", &portions, Some("token-retry"), None).await;
    assert_eq!(
        status, 200,
        "case \"first call\": the split must answer 200, got {status} {first:?}"
    );
    let after_first = reported_credits(&router, ACCOUNT_ID).await;

    let (status, retry) = split(&router, "1", &portions, Some("token-retry"), None).await;
    assert_eq!(
        status, 200,
        "case \"retry\": the retry must answer 200, got {status} {retry:?}"
    );
    assert_eq!(
        retry, first,
        "case \"retry\": a retry must answer with the split it already performed"
    );
    assert_eq!(
        reported_credits(&router, ACCOUNT_ID).await,
        after_first,
        "case \"retry\": a retry must create no further credit"
    );

    // "If you reuse a client token with different parameters, the request fails
    // with a ValidationException."
    let (status, reused) = split(
        &router,
        "1",
        &[portion("200.00"), portion("200.00"), portion("200.00")],
        Some("token-retry"),
        None,
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"token reused with other parameters\": got {status} {reused:?}"
    );
    assert_eq!(
        error_code(&reused),
        "ValidationException",
        "case \"token reused with other parameters\": got {reused:?}"
    );
    assert_eq!(
        message(&reused),
        "clientToken was already used for a request with different parameters",
        "case \"token reused with other parameters\": got {reused:?}"
    );
    assert_eq!(
        reused["fieldList"][0]["name"].as_str(),
        Some("clientToken"),
        "case \"token reused with other parameters\": the refusal must name the member that \
         failed, got {reused:?}"
    );
    assert_eq!(
        reported_credits(&router, ACCOUNT_ID).await,
        after_first,
        "case \"token reused with other parameters\": a refused split must create nothing"
    );
}

/// One row of the refusal table: the ledger it is decided against, the request,
/// and the answer the model declares for it.
struct Refusal {
    case: &'static str,
    stored: Vec<Credit>,
    requested_id: &'static str,
    portions: Vec<Portion>,
    status: u16,
    code: &'static str,
    message: String,
}

/// Every documented refusal of a split, each with the sentence the operation
/// answers it with.
fn refusals() -> Vec<Refusal> {
    let mut all_reserved = credit_of("8", ACCOUNT_ID, "USD", "1000.00");
    all_reserved.estimated_amount = Some(money("USD", "0.00"));

    vec![
        Refusal {
            case: "a creditId no credit is held under",
            stored: vec![credit_of("1", ACCOUNT_ID, "USD", "400.00")],
            requested_id: "7",
            portions: vec![portion("200.00"), portion("200.00")],
            status: 404,
            code: "ResourceNotFoundException",
            message: "credit 7 does not exist".to_string(),
        },
        Refusal {
            case: "a credit owned by an account outside the consolidated billing family",
            stored: vec![credit_of("2", OUTSIDE_ACCOUNT, "USD", "400.00")],
            requested_id: "2",
            portions: vec![portion("200.00"), portion("200.00")],
            status: 403,
            code: "AccessDeniedException",
            message: "You must own the credit or be the payer of the account that owns it."
                .to_string(),
        },
        Refusal {
            case: "portions adding up to less than the available balance",
            stored: vec![credit_of("3", ACCOUNT_ID, "USD", "1000.00")],
            requested_id: "3",
            portions: vec![portion("400.00"), portion("400.00")],
            status: 400,
            code: "ValidationException",
            message: "The portions must add up to exactly the available balance.".to_string(),
        },
        Refusal {
            case: "portions adding up to more than the available balance",
            stored: vec![credit_of("4", ACCOUNT_ID, "USD", "1000.00")],
            requested_id: "4",
            portions: vec![portion("600.00"), portion("600.00")],
            status: 400,
            code: "ValidationException",
            message: "The portions must add up to exactly the available balance.".to_string(),
        },
        Refusal {
            case: "portions adding up to the remaining balance rather than the available one",
            stored: vec![all_reserved],
            requested_id: "8",
            portions: vec![portion("500.00"), portion("500.00")],
            status: 400,
            code: "ValidationException",
            message: "The portions must add up to exactly the available balance.".to_string(),
        },
        Refusal {
            case: "a portion just below the documented minimum",
            stored: vec![credit_of("5", ACCOUNT_ID, "USD", "250.00")],
            requested_id: "5",
            portions: vec![portion("99.99"), portion("150.01")],
            status: 400,
            code: "ValidationException",
            message: "Each portion must be at least 100.00 in the currency of the credit."
                .to_string(),
        },
        Refusal {
            case: "a portion finer than the smallest unit of the credit's currency",
            stored: vec![credit_of("6", ACCOUNT_ID, "USD", "300.00")],
            requested_id: "6",
            portions: vec![portion("100.000001"), portion("199.999999")],
            status: 400,
            code: "ValidationException",
            message: "Each portion must be an amount in the currency of the credit.".to_string(),
        },
    ]
}

#[tokio::test]
async fn a_refused_split_answers_the_modeled_error_and_creates_nothing() {
    for row in refusals() {
        let case = row.case;
        let (router, _engine) = emulator_holding(row.stored.clone());
        let before: Vec<Vec<Value>> = vec![
            reported_credits(&router, ACCOUNT_ID).await,
            reported_credits(&router, OUTSIDE_ACCOUNT).await,
        ];

        let (status, body) = split(&router, row.requested_id, &row.portions, None, None).await;
        assert_eq!(
            status, row.status,
            "case {case:?}: expected HTTP {}, got {status} {body:?}",
            row.status
        );
        assert_eq!(
            error_code(&body),
            row.code,
            "case {case:?}: expected {}, got {body:?}",
            row.code
        );
        assert_eq!(
            message(&body),
            row.message,
            "case {case:?}: expected the documented sentence, got {body:?}"
        );

        let after: Vec<Vec<Value>> = vec![
            reported_credits(&router, ACCOUNT_ID).await,
            reported_credits(&router, OUTSIDE_ACCOUNT).await,
        ];
        assert_eq!(
            after, before,
            "case {case:?}: a refused split must leave every credit exactly as it stood"
        );
    }
}

#[tokio::test]
async fn a_new_credit_can_be_split_again_and_the_original_can_no_longer_be() {
    let (router, _engine) = emulator_holding(vec![credit_of("1", ACCOUNT_ID, "USD", "1000.00")]);
    let (status, body) = split(
        &router,
        "1",
        &[portion("500.00"), portion("500.00")],
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"first split\": the split must answer 200, got {status} {body:?}"
    );
    let children = child_ids(&body);

    // "After a split, you can't split or transfer the original credit."
    let (status, again) = split(
        &router,
        "1",
        &[portion("250.00"), portion("250.00")],
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 409,
        "case \"split the original again\": got {status} {again:?}"
    );
    assert_eq!(
        error_code(&again),
        "ConflictException",
        "case \"split the original again\": got {again:?}"
    );
    assert_eq!(
        message(&again),
        "You can't split a credit that is the original credit of a split.",
        "case \"split the original again\": got {again:?}"
    );

    let (status, transferred) = call(
        &router,
        "TransferCredit",
        &json!({ "creditId": "1", "destinationAccountId": MEMBER_ACCOUNT }),
    )
    .await;
    assert_eq!(
        status, 409,
        "case \"transfer the original\": got {status} {transferred:?}"
    );
    assert_eq!(
        message(&transferred),
        "You can't transfer a credit that is the original credit of a split.",
        "case \"transfer the original\": got {transferred:?}"
    );

    // "You can split or transfer its new credits."
    let (status, split_again) = split(
        &router,
        &children[0],
        &[portion("250.00"), portion("250.00")],
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"split a new credit\": got {status} {split_again:?}"
    );
    // "If you split that credit again, the name extends, for example `MAP credit
    // - 1/3 - 2/2`."
    let grandchild = reported_credit(&router, ACCOUNT_ID, &child_ids(&split_again)[1])
        .await
        .unwrap_or_else(|| panic!("case \"split a new credit\": its new credit must be reported"));
    assert_eq!(
        grandchild["description"].as_str(),
        Some("credit 1 - 1/2 - 2/2"),
        "case \"split a new credit\": the generated name extends the one it was split from, \
         got {grandchild:?}"
    );

    let (status, moved) = call(
        &router,
        "TransferCredit",
        &json!({ "creditId": children[1], "destinationAccountId": MEMBER_ACCOUNT }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"transfer a new credit\": got {status} {moved:?}"
    );
}

#[tokio::test]
async fn one_split_familys_credits_count_toward_one_limit() {
    let (router, _engine) = emulator_holding(vec![credit_of("1", ACCOUNT_ID, "USD", "20000.00")]);
    // "The limit of 100 credits includes the credit that you split, so a credit
    // with no earlier splits can take at most 99 portions": the last portion
    // takes the rest of the balance.
    let mut portions: Vec<Portion> = (0..98).map(|_| portion("100.00")).collect();
    portions.push(portion("10200.00"));

    let (status, body) = split(&router, "1", &portions, None, None).await;
    assert_eq!(
        status, 200,
        "case \"99 portions\": the split must answer 200, got {status} {body:?}"
    );
    let children = child_ids(&body);
    assert_eq!(
        children.len(),
        99,
        "case \"99 portions\": one new credit per portion, got {body:?}"
    );

    // The family now holds 100 credits, so splitting any of them would take it
    // past the limit, however much balance that credit still has.
    let last = children.last().expect("the last new credit").clone();
    let (status, refused) = split(
        &router,
        &last,
        &[portion("5100.00"), portion("5100.00")],
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 402,
        "case \"past the split limit\": got {status} {refused:?}"
    );
    assert_eq!(
        error_code(&refused),
        "ServiceQuotaExceededException",
        "case \"past the split limit\": got {refused:?}"
    );
    assert_eq!(
        message(&refused),
        "A credit and every credit split from it count toward a limit of 100 credits.",
        "case \"past the split limit\": got {refused:?}"
    );
    assert_eq!(
        reported_credits(&router, ACCOUNT_ID).await.len(),
        100,
        "case \"past the split limit\": the refused split must create nothing"
    );
}

#[tokio::test]
async fn a_generated_description_keeps_the_beginning_of_the_original() {
    // Source: the modeled `SplitPortion$description` — "a generated name is at
    // most 93 characters. If it would be longer, the name keeps only the
    // beginning of the original description."
    const GENERATED_MAX_CHARS: usize = 93;
    let original = format!("{}{}", "A".repeat(40), "B".repeat(80));
    let mut stored = credit_of("1", ACCOUNT_ID, "USD", "400.00");
    stored.description = original.clone();
    let (router, _engine) = emulator_holding(vec![stored]);

    let (status, body) = split(
        &router,
        "1",
        &[portion("200.00"), portion("200.00")],
        None,
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"long original description\": got {status} {body:?}"
    );

    for (index, id) in child_ids(&body).iter().enumerate() {
        let reported = reported_credit(&router, ACCOUNT_ID, id)
            .await
            .unwrap_or_else(|| panic!("case \"long original description\": {id} must be reported"));
        let description = reported["description"].as_str().unwrap_or_default();
        let suffix = format!(" - {}/2", index + 1);
        assert!(
            description.ends_with(&suffix),
            "case \"long original description\": the name must end in its position in the \
             request, got {description:?}"
        );
        assert_eq!(
            description.chars().count(),
            GENERATED_MAX_CHARS,
            "case \"long original description\": a generated name is at most \
             {GENERATED_MAX_CHARS} characters, got {description:?}"
        );
        let kept = description
            .strip_suffix(&suffix)
            .expect("the name ends in the position just asserted");
        assert!(
            original.starts_with(kept) && !kept.is_empty(),
            "case \"long original description\": the name keeps only the beginning of the \
             original description, got {description:?}"
        );
    }
}
