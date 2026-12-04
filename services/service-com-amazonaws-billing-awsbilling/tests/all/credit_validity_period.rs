// SPDX-License-Identifier: CC0-1.0

//! A credit whose validity period has closed, through both writers of the credit
//! ledger: `SplitCredit` and `TransferCredit`.
//!
//! Every assertion here is about the RULE both follow: a credit's `endDate` is
//! "the date the credit expires" (the modeled `CreditData$endDate`,
//! `smithy_query(query="doc",shape="CreditData",member="endDate")`), so once that
//! instant has been reached the credit's validity period is closed and the credit
//! can be applied to no bill — an operation that would move its balance out of it
//! is refused with the modeled 409 `ConflictException` and changes nothing. A
//! credit still inside its period, or one with no `endDate` at all ("a credit that
//! does not expire"), is served; and because a split mints its new credits at the
//! instant it cancels the original, which keeps "the original credit's end date",
//! every credit a split creates becomes valid BEFORE it expires —
//! `CreditData$startDate` is "the date the credit becomes valid".
//!
//! The rows span what the rule generalises over: how far behind or ahead of the
//! clock the credit's period closes (from a period closed long ago, through one
//! that closed a second before the call, to one open for a year and one that never
//! closes), which account owns the credit, and which of the two writers is asked.
//!
//! The wire harness (`call`, `error_code`, `now_secs`) and the credit builder are
//! the ones `billing_views.rs`, `rejection_fidelity.rs` and `credits.rs` own.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{Credit, CreditAmount};
use service_com_amazonaws_billing_awsbilling::{
    ComAmazonawsBillingAwsbillingState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, now_secs, ACCOUNT_ID};
use crate::credits::{credit, seed};
use crate::rejection_fidelity::message;

/// A linked account of the same consolidated billing family as the caller: the
/// owner of some rows' credits, and the destination of every transfer here.
const MEMBER_ACCOUNT: &str = "210987654321";

/// Seconds in a day, for placing a credit's validity period.
const DAY: u64 = 24 * 60 * 60;

/// How far back the credit reads in this file look, so that a credit whose period
/// closed long ago is still inside the period the read asks about. `GetCredits`
/// admits a `startDate` no more than a year before the current date, so this is
/// the widest window a read may ask for.
const LOOKBACK_DAYS: u64 = 360;

/// The `CreditStatus` of a credit that participates in no billing run — what the
/// credit a split cancelled records (the modeled `CreditData$creditStatus`).
const CANCELLED_STATUS: &str = "DISABLED";

/// One router over ONE shared engine — what `core/router` builds in production, so
/// every call in a test observes the same state — holding `credits` and a
/// consolidated billing family of the caller plus [`MEMBER_ACCOUNT`].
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

/// `seconds` before the current instant.
fn behind(seconds: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(seconds)
}

/// `seconds` after the current instant.
fn ahead(seconds: u64) -> SystemTime {
    SystemTime::now() + Duration::from_secs(seconds)
}

/// A stored credit of `account_id` with a balance of `remaining` USD, unused and
/// unreserved, whose validity period runs from `start` to `end` (`None` for a
/// credit that does not expire).
fn credit_valid(
    credit_id: &str,
    account_id: &str,
    remaining: &str,
    start: SystemTime,
    end: Option<SystemTime>,
) -> Credit {
    let mut one = credit(credit_id, account_id);
    one.initial_amount = money("USD", remaining);
    one.remaining_amount = money("USD", remaining);
    one.start_date = start;
    one.end_date = end;
    one
}

/// A `SplitCredit` request body for two portions of `portion` each.
fn split_body(credit_id: &str, portion: &str, dry_run: Option<bool>) -> Value {
    let mut body = json!({
        "creditId": credit_id,
        "portions": [{ "amount": portion }, { "amount": portion }],
    });
    if let Some(flag) = dry_run {
        body["dryRun"] = json!(flag);
    }
    body
}

/// A `TransferCredit` request body.
fn transfer_body(credit_id: &str, destination: &str, dry_run: Option<bool>) -> Value {
    let mut body = json!({
        "creditId": credit_id,
        "destinationAccountId": destination,
    });
    if let Some(flag) = dry_run {
        body["dryRun"] = json!(flag);
    }
    body
}

/// Every `CreditData` `GetCredits` reports for `account_id`, read as the payer of
/// the family so a member account's credits are reported too, over a period wide
/// enough to hold a credit whose own period closed long ago.
async fn reported_credits(router: &MultiServiceRouter, account_id: &str) -> Vec<Value> {
    let body = json!({
        "accountId": account_id,
        "startDate": now_secs() - (LOOKBACK_DAYS * DAY) as i64,
        "payerAccountFlag": true,
    });
    let (status, answered) = call(router, "GetCredits", &body).await;
    assert_eq!(
        status, 200,
        "the credit read for {account_id} must answer, got {status} {answered:?}"
    );
    answered["credits"].as_array().cloned().unwrap_or_default()
}

/// The `CreditData` `GetCredits` reports for `credit_id`, or a panic naming the
/// case.
async fn reported_credit(
    router: &MultiServiceRouter,
    case: &str,
    account_id: &str,
    credit_id: &str,
) -> Value {
    reported_credits(router, account_id)
        .await
        .into_iter()
        .find(|reported| reported["creditId"].as_str() == Some(credit_id))
        .unwrap_or_else(|| panic!("case {case:?}: credit {credit_id} must still be reported"))
}

/// A reported timestamp member on the second, the scale the modeled `Timestamp`
/// travels on; `None` for a member the answer leaves out.
fn reported_instant(case: &str, member: &str, reported: &Value) -> Option<f64> {
    let got = &reported[member];
    if got.is_null() {
        return None;
    }
    Some(
        got.as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: {member} must be epoch seconds, got {got:?}")),
    )
}

/// An instant as the epoch seconds a reported `Timestamp` carries.
fn epoch(at: SystemTime) -> f64 {
    at.duration_since(UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs() as f64
}

/// One row of the closed-period table: a credit whose validity period has already
/// closed, and how far behind the clock it closed.
struct Closed {
    case: &'static str,
    stored: Credit,
    /// The account the credit's owner is read under: its own, the payer reading the
    /// whole family.
    owner: &'static str,
}

/// Credits whose validity period has closed, spanning how long ago it closed and
/// who owns them.
fn closed_periods() -> Vec<Closed> {
    vec![
        Closed {
            case: "a period that closed a second before the call",
            stored: credit_valid("1", ACCOUNT_ID, "1000.00", behind(30 * DAY), Some(behind(1))),
            owner: ACCOUNT_ID,
        },
        Closed {
            case: "a period that closed a day before the call",
            stored: credit_valid("2", ACCOUNT_ID, "1000.00", behind(30 * DAY), Some(behind(DAY))),
            owner: ACCOUNT_ID,
        },
        Closed {
            case: "a period that closed long before the call",
            stored: credit_valid(
                "3",
                ACCOUNT_ID,
                "1000.00",
                behind(350 * DAY),
                Some(behind(300 * DAY)),
            ),
            owner: ACCOUNT_ID,
        },
        Closed {
            case: "a member account's credit whose period has closed",
            stored: credit_valid(
                "4",
                MEMBER_ACCOUNT,
                "500.00",
                behind(90 * DAY),
                Some(behind(10 * DAY)),
            ),
            owner: MEMBER_ACCOUNT,
        },
    ]
}

#[tokio::test]
async fn a_credit_whose_validity_period_has_closed_can_no_longer_be_split() {
    for row in closed_periods() {
        let case = row.case;
        let credit_id = row.stored.credit_id.clone();
        let owner = row.owner;
        let (router, _engine) = emulator_holding(vec![row.stored.clone()]);
        let before = reported_credits(&router, owner).await;

        // A split moves the WHOLE available balance into new credits and cancels
        // the original, so the state of a credit that can pay for nothing is what
        // the modeled conflict reports.
        for dry_run in [None, Some(true)] {
            let (status, body) =
                call(&router, "SplitCredit", &split_body(&credit_id, "500.00", dry_run)).await;
            assert_eq!(
                status, 409,
                "case {case:?} (dryRun {dry_run:?}): expected HTTP 409, got {status} {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ConflictException",
                "case {case:?} (dryRun {dry_run:?}): expected ConflictException, got {body:?}"
            );
            assert_eq!(
                message(&body),
                "You can't split a credit that has ended.",
                "case {case:?} (dryRun {dry_run:?}): expected the sentence for this state"
            );
        }

        // Nothing was created and nothing was cancelled: the ledger holds exactly
        // the credit it held, with the balance and the status it had.
        let after = reported_credits(&router, owner).await;
        assert_eq!(
            after.len(),
            before.len(),
            "case {case:?}: a refused split must create no credit, got {after:?}"
        );
        let reported = reported_credit(&router, case, owner, &credit_id).await;
        assert_ne!(
            reported["creditStatus"].as_str(),
            Some(CANCELLED_STATUS),
            "case {case:?}: a refused split must cancel no credit, got {reported:?}"
        );
        assert_eq!(
            reported["remainingAmount"]["currencyAmount"].as_str(),
            Some(row.stored.remaining_amount.currency_amount.as_str()),
            "case {case:?}: a refused split must move no balance, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_credit_whose_validity_period_has_closed_can_no_longer_be_transferred() {
    // The sibling writer of the same ledger answers the same state the same way,
    // so the two agree about which credits may still be written.
    for row in closed_periods() {
        let case = row.case;
        let credit_id = row.stored.credit_id.clone();
        let owner = row.owner;
        // A transfer's destination must be another account of the family, so a
        // credit a member owns goes to the payer and the payer's goes to the member.
        let destination = if owner == ACCOUNT_ID {
            MEMBER_ACCOUNT
        } else {
            ACCOUNT_ID
        };
        let (router, _engine) = emulator_holding(vec![row.stored.clone()]);

        let (status, body) =
            call(&router, "TransferCredit", &transfer_body(&credit_id, destination, None)).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected HTTP 409, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {body:?}"
        );
        assert_eq!(
            message(&body),
            "You can't transfer a credit that has ended.",
            "case {case:?}: expected the sentence for this state"
        );
        let reported = reported_credit(&router, case, owner, &credit_id).await;
        assert_eq!(
            reported["accountId"].as_str(),
            Some(owner),
            "case {case:?}: a refused transfer must move no credit, got {reported:?}"
        );
    }
}

/// One row of the open-period table: a credit still inside its validity period,
/// and the instant that period closes (`None` for a credit that does not expire).
struct Open {
    case: &'static str,
    stored: Credit,
    owner: &'static str,
    /// The amount of each of the two portions the split asks for.
    portion: &'static str,
}

/// Credits whose validity period is still open, spanning how far ahead it closes
/// and who owns them.
fn open_periods() -> Vec<Open> {
    vec![
        Open {
            case: "a period that closes a day after the call",
            stored: credit_valid("1", ACCOUNT_ID, "1000.00", behind(30 * DAY), Some(ahead(DAY))),
            owner: ACCOUNT_ID,
            portion: "500.00",
        },
        Open {
            case: "a period that closes a year after the call",
            stored: credit_valid(
                "2",
                ACCOUNT_ID,
                "600.00",
                behind(DAY),
                Some(ahead(365 * DAY)),
            ),
            owner: ACCOUNT_ID,
            portion: "300.00",
        },
        Open {
            case: "a credit that does not expire",
            stored: credit_valid("3", ACCOUNT_ID, "400.00", behind(10 * DAY), None),
            owner: ACCOUNT_ID,
            portion: "200.00",
        },
        Open {
            case: "a member account's credit still inside its period",
            stored: credit_valid(
                "4",
                MEMBER_ACCOUNT,
                "500.00",
                behind(5 * DAY),
                Some(ahead(60 * DAY)),
            ),
            owner: MEMBER_ACCOUNT,
            portion: "250.00",
        },
    ]
}

#[tokio::test]
async fn a_split_of_a_credit_still_inside_its_period_mints_credits_valid_before_they_expire() {
    for row in open_periods() {
        let case = row.case;
        let credit_id = row.stored.credit_id.clone();
        let owner = row.owner;
        let parent_end = row.stored.end_date;
        let (router, _engine) = emulator_holding(vec![row.stored.clone()]);

        let (status, body) =
            call(&router, "SplitCredit", &split_body(&credit_id, row.portion, None)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a credit inside its period is split, got {status} {body:?}"
        );
        let children: Vec<String> = body["childCredits"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|child| child["creditId"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            children.len(),
            2,
            "case {case:?}: expected the two requested credits, got {body:?}"
        );

        for child_id in &children {
            let reported = reported_credit(&router, case, owner, child_id).await;
            let start = reported_instant(case, "startDate", &reported).unwrap_or_else(|| {
                panic!("case {case:?}: a credit records when it becomes valid, got {reported:?}")
            });
            let end = reported_instant(case, "endDate", &reported);
            // "The new credits keep the original credit's end date."
            match parent_end {
                None => assert!(
                    end.is_none(),
                    "case {case:?}: a credit split from one that does not expire does not \
                     expire either, got {end:?}"
                ),
                Some(at) => {
                    let expected = epoch(at);
                    let got = end.unwrap_or_else(|| {
                        panic!("case {case:?}: expected endDate {expected}, got {reported:?}")
                    });
                    assert!(
                        (got - expected).abs() < 1.0,
                        "case {case:?}: expected endDate {expected}, got {got}"
                    );
                }
            }
            // A credit becomes valid before it expires: "the date the credit
            // becomes valid" is never after "the date the credit expires".
            if let Some(end) = end {
                assert!(
                    start <= end,
                    "case {case:?}: expected credit {child_id} to become valid no later than \
                     it expires, got startDate {start} and endDate {end}"
                );
            }
        }
    }
}
