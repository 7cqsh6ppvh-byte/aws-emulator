// SPDX-License-Identifier: CC0-1.0

//! `DisassociateContract`, end to end over the awsJson1_0 wire.
//!
//! One rule: `DisassociateContract` removes the caller account's association with
//! the private pricing contract its `contractArn` names — the stored record stops
//! reporting the association, while the instant the account last took one is kept,
//! because that association did happen — so a later read reports that contract as
//! not associated and every other contract exactly as it was. It answers the same
//! success however often it is repeated against a contract the account DID
//! associate, refuses an own-account ARN this store holds no contract under with
//! the modeled 404, and refuses an ARN of another account before consulting the
//! store at all. A contract the account never associated is refused instead of
//! answered a success; that precondition is the subject of
//! `contract_association_precondition.rs`, and the rows here assert only that such
//! a request is not a success and moves nothing.
//!
//! The reader is `ListContracts`, the implemented read of the very same records,
//! so what the removal wrote is asserted through the API rather than through the
//! store. The rows differ along everything the rule generalises over: whether the
//! record holds the association and whether it ever did, the contract's
//! classification, the width of its term, how many contracts the store holds, the
//! account the ARN names, and the form of the ARN the request carries.
//!
//! The harness (the router over one shared engine, the `ListContracts` call, the
//! contract constructor and the store writer) is the one `private_pricing_contracts.rs`
//! owns, so both suites read and write the same records the same way.

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    contract_arn, PrivatePricingContract, ASSOCIATION_STATUS_ASSOCIATED,
    ASSOCIATION_STATUS_NOT_ASSOCIATED,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code};
use crate::private_pricing_contracts::{
    at, contract_arn_of, eligible, emulator, list, record, secs, OTHER_ACCOUNT_ID,
};
use crate::rejection_fidelity::message;

/// The sentence the model documents for this service's `ResourceNotFoundException`:
/// "The specified ARN in the request doesn't exist." Fixed for the error class, so
/// it names nothing of the request.
const ARN_NOT_FOUND_MESSAGE: &str = "The specified ARN in the request doesn't exist.";

/// The `resourceType` an error reports for a private pricing contract — the
/// resource segment the modeled `contractArn` pattern carries
/// (`^arn:aws[a-z-]*:billing::[0-9]{12}:contract/…$`).
const CONTRACT_RESOURCE_TYPE: &str = "contract";

/// One `DisassociateContract` call for the ARN under test.
async fn disassociate(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    call(
        router,
        "DisassociateContract",
        &json!({ "contractArn": arn }),
    )
    .await
}

/// The `ListContracts` item reported for `arn`, or `None` when the read reports
/// no contract under it.
async fn reported(router: &MultiServiceRouter, case: &str, arn: &str) -> Option<Value> {
    let (status, body) = list(router, &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the harness read must answer 200, got {status} {body}"
    );
    body["items"].as_array().and_then(|items| {
        items
            .iter()
            .find(|item| item["contractArn"].as_str() == Some(arn))
            .cloned()
    })
}

/// Assert that the read reports `arn` with `status` and the last-association
/// instant `last_associated_at`.
async fn assert_reported(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    status: &str,
    last_associated_at: Option<&str>,
) {
    let item = reported(router, case, arn)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected {arn} among the reported contracts"));
    assert_eq!(
        item["associationStatus"].as_str(),
        Some(status),
        "case {case:?}: expected the association the record holds, got {item}"
    );
    assert_eq!(
        item["lastUpdatedAt"].as_f64(),
        last_associated_at.map(secs),
        "case {case:?}: expected the instant the account last associated the contract, got {item}"
    );
}

/// Assert that a successful removal answered the modeled response, which carries
/// no member at all (`DisassociateContractResponse` is an empty structure).
fn assert_empty_success(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} {body}"
    );
    assert!(
        body.is_null() || body == &json!({}),
        "case {case:?}: the modeled response carries no member, got {body}"
    );
}

/// One contract the store holds before the removal: its classification, the width
/// of its term, whether the account holds the association and when it last took
/// one.
struct Row {
    case: &'static str,
    contract_id: &'static str,
    term_start: &'static str,
    term_end: &'static str,
    contract_type: Option<&'static str>,
    associated: bool,
    last_associated_at: Option<&'static str>,
}

/// The rows every case below starts from: both association states, with and
/// without an association in the record's past, each classification the model's
/// `ContractType` enum declares (`smithy_query(query="shape",
/// shape="ContractType")`) and one the model leaves unrecorded, over terms a day,
/// a year and a decade wide.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cross-service contract the account holds associated",
            contract_id: "cross-service-held",
            term_start: "2024-01-01T00:00:00Z",
            term_end: "2024-12-31T23:59:59Z",
            contract_type: Some("Cross-Service"),
            associated: true,
            last_associated_at: Some("2024-02-03T04:05:06Z"),
        },
        Row {
            case: "a one-day service-specific contract associated the day it began",
            contract_id: "service-specific-one-day",
            term_start: "2025-07-01T00:00:00Z",
            term_end: "2025-07-01T23:59:59Z",
            contract_type: Some("Service-Specific"),
            associated: true,
            last_associated_at: Some("2025-07-01T00:00:01Z"),
        },
        Row {
            case: "a decade-long contract whose classification is not recorded",
            contract_id: "untyped-decade",
            term_start: "2019-03-01T00:00:00Z",
            term_end: "2029-02-28T23:59:59Z",
            contract_type: None,
            associated: true,
            last_associated_at: Some("2020-01-01T00:00:00Z"),
        },
        Row {
            case: "an other-arrangement contract the account never associated",
            contract_id: "other-never-associated",
            term_start: "2026-06-15T12:00:00Z",
            term_end: "2027-06-14T12:00:00Z",
            contract_type: Some("Other"),
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "a contract already disassociated once, the association it had still dated",
            contract_id: "already-disassociated",
            term_start: "2023-01-01T00:00:00Z",
            term_end: "2023-12-31T23:59:59Z",
            contract_type: Some("Cross-Service"),
            associated: false,
            last_associated_at: Some("2023-02-02T02:02:02Z"),
        },
    ]
}

/// The row as the store holds it.
fn stored(row: &Row) -> PrivatePricingContract {
    let mut contract = eligible(
        row.contract_id,
        row.term_start,
        row.term_end,
        row.contract_type,
    );
    contract.associated = row.associated;
    contract.last_associated_at = row.last_associated_at.map(at);
    contract
}

/// Whether the account ever took the association the row's record carries: the
/// record holds one now, or it dates one the account took and has given up. It is
/// what the operation's documented precondition ("the account must have been
/// associated with the contract previously") is decided from, so it is what tells
/// a removal this operation performs from a request it refuses.
fn ever_associated(row: &Row) -> bool {
    row.associated || row.last_associated_at.is_some()
}

/// Assert that a row the account never associated was refused, naming the case.
fn assert_refused(case: &str, status: u16, body: &Value) {
    assert_eq!(
        (status, error_code(body).as_str()),
        (400, "ValidationException"),
        "case {case:?}: a contract the account never associated is refused, got {status} {body}"
    );
}

/// The status the read reports for a row before anything removed its association.
fn status_before(row: &Row) -> &'static str {
    if row.associated {
        ASSOCIATION_STATUS_ASSOCIATED
    } else {
        ASSOCIATION_STATUS_NOT_ASSOCIATED
    }
}

#[tokio::test]
async fn the_named_contract_stops_reporting_its_association_and_no_other_contract_moves() {
    let (router, engine) = emulator();
    let rows = rows();
    let contracts: Vec<PrivatePricingContract> = rows.iter().map(stored).collect();
    record(&engine, &contracts);

    // Each row is removed in turn, so every case runs against a store that holds
    // the other contracts too: a removal that reached another record would show up
    // as a row whose reported association changed before its own turn came.
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let arn = contract_arn(row.contract_id);
        let (status, body) = disassociate(&router, &arn).await;
        if ever_associated(row) {
            assert_empty_success(case, status, &body);
        } else {
            assert_refused(case, status, &body);
        }

        assert_reported(
            &router,
            case,
            &arn,
            ASSOCIATION_STATUS_NOT_ASSOCIATED,
            row.last_associated_at,
        )
        .await;

        for (other_index, other) in rows.iter().enumerate() {
            if other_index == index {
                continue;
            }
            let other_case = format!("{case}, then {}", other.case);
            // A row whose turn has passed is still removed; a row whose turn has
            // not come still reports exactly what it was recorded with.
            let expected = if other_index < index {
                ASSOCIATION_STATUS_NOT_ASSOCIATED
            } else {
                status_before(other)
            };
            assert_reported(
                &router,
                &other_case,
                &contract_arn(other.contract_id),
                expected,
                other.last_associated_at,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn repeating_the_call_answers_what_the_first_answered_and_changes_nothing_further() {
    let (router, engine) = emulator();
    let rows = rows();
    record(&engine, &rows.iter().map(stored).collect::<Vec<_>>());

    for row in &rows {
        let arn = contract_arn(row.contract_id);
        let mut answers: Vec<(u16, Value)> = Vec::new();
        // Three calls: the first may have an association to remove, the second and
        // third have none, which is the state a retry of a call that already
        // succeeded finds. A row the account never associated is refused on every
        // attempt, there being no call for a retry to be a retry of.
        for attempt in 1..=3 {
            let case = format!("{}, attempt {attempt}", row.case);
            let (status, body) = disassociate(&router, &arn).await;
            if ever_associated(row) {
                assert_empty_success(&case, status, &body);
            } else {
                assert_refused(&case, status, &body);
            }
            answers.push((status, body));
            assert_reported(
                &router,
                &case,
                &arn,
                ASSOCIATION_STATUS_NOT_ASSOCIATED,
                row.last_associated_at,
            )
            .await;
        }
        assert!(
            answers.windows(2).all(|pair| pair[0] == pair[1]),
            "case {:?}: every repeat answers what the first call answered, got {answers:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn an_own_account_arn_no_contract_is_stored_under_is_refused_as_not_found() {
    let (router, engine) = emulator();
    let held = stored(&rows()[0]);
    record(&engine, std::slice::from_ref(&held));

    // The longest contract id the modeled pattern admits:
    // `[a-zA-Z0-9_\+=\.\@-]{0,70}[a-zA-Z0-9]`, so 71 characters. The member's
    // length bound (1..500) cannot be reached through a well-formed contract ARN,
    // because the pattern caps the resource segment far below it.
    let longest_id = format!("{}z", "a".repeat(70));
    let absent = [
        ("a contract id nothing is stored under", "no-such-contract".to_string()),
        (
            "a contract id that is a prefix of a stored one",
            held.arn
                .rsplit('/')
                .next()
                .expect("a contract ARN carries a resource id")
                .chars()
                .take(4)
                .collect::<String>(),
        ),
        (
            "a stored contract id with one more character",
            format!(
                "{}x",
                held.arn
                    .rsplit('/')
                    .next()
                    .expect("a contract ARN carries a resource id")
            ),
        ),
        ("the longest contract id the pattern admits", longest_id),
    ];

    for (case, contract_id) in &absent {
        let arn = contract_arn(contract_id);
        let (status, body) = disassociate(&router, &arn).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException for {arn}, got {status} {body}"
        );
        assert_eq!(
            message(&body),
            ARN_NOT_FOUND_MESSAGE,
            "case {case:?}: expected the sentence the model documents for the error class, \
             got {body}"
        );
        assert_eq!(
            (
                body["resourceId"].as_str(),
                body["resourceType"].as_str()
            ),
            (Some(arn.as_str()), Some(CONTRACT_RESOURCE_TYPE)),
            "case {case:?}: expected the error to report which ARN resolved to nothing, got {body}"
        );
    }

    // What the refusals kept: the contract the store does hold is untouched.
    assert_reported(
        &router,
        "after the refusals",
        &held.arn,
        ASSOCIATION_STATUS_ASSOCIATED,
        rows()[0].last_associated_at,
    )
    .await;
}

#[tokio::test]
async fn an_arn_of_another_account_is_refused_before_the_store_is_consulted() {
    let (router, engine) = emulator();

    // A contract recorded under an ARN of ANOTHER account, and associated there:
    // the refusal below cannot be coming from a lookup, and it must leave that
    // record as it found it.
    let foreign_id = "another-accounts-contract";
    let foreign = PrivatePricingContract {
        arn: contract_arn_of(OTHER_ACCOUNT_ID, foreign_id),
        associated: true,
        last_associated_at: Some(at("2024-05-06T07:08:09Z")),
        ..eligible(
            foreign_id,
            "2024-01-01T00:00:00Z",
            "2024-12-31T23:59:59Z",
            Some("Cross-Service"),
        )
    };
    record(&engine, std::slice::from_ref(&foreign));

    // The rows vary the foreign account id, the partition the ARN names and the
    // contract id — including the one that IS recorded in the other account.
    let foreign_arns = [
        ("a contract recorded in the other account", foreign.arn.clone()),
        (
            "a contract id nothing is stored under, in another account",
            contract_arn_of("111122223333", "does-not-exist"),
        ),
        (
            "another partition's contract",
            "arn:aws-us-gov:billing::111122223333:contract/ppa-cross-service".to_string(),
        ),
        (
            "yet another partition's contract",
            "arn:aws-cn:billing::999999999999:contract/ppa-other".to_string(),
        ),
    ];

    for (case, arn) in &foreign_arns {
        let (status, body) = disassociate(&router, arn).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected 403 AccessDeniedException for {arn}, got {status} {body}"
        );
        let stated = message(&body);
        assert!(
            stated.contains(arn.as_str()),
            "case {case:?}: the refusal names the requested ARN, got {stated:?}"
        );
        assert!(
            stated.contains("billing:DisassociateContract"),
            "case {case:?}: the refusal names the denied action, got {stated:?}"
        );
    }

    // The other account's record still holds its association: the removal never
    // reached the store. `ListContracts` reports contracts of the caller's own
    // account only, so this one is read where it lives.
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    let held = state
        .private_pricing_contracts
        .get(&foreign.arn)
        .expect("the other account's contract is still stored");
    assert_eq!(
        (held.associated, held.last_associated_at),
        (true, foreign.last_associated_at),
        "case \"after the cross-account refusals\": a refused call moves no association, \
         got {held:?}"
    );
}

#[tokio::test]
async fn a_contract_arn_outside_the_modeled_form_is_refused() {
    let (router, engine) = emulator();
    record(&engine, std::slice::from_ref(&stored(&rows()[0])));

    // Source: the `contractArn` member of `DisassociateContract`,
    // `smithy_query(query="operation", operation="DisassociateContract")` — length
    // 1..500 and pattern
    // `^arn:aws[a-z-]*:billing::[0-9]{12}:contract/[a-zA-Z0-9_\+=\.\@-]{0,70}[a-zA-Z0-9]$`.
    let too_long_id = format!("{}z", "a".repeat(71));
    let malformed = [
        ("the empty ARN, one below the length bound", String::new()),
        ("text that is not an ARN at all", "not-an-arn".to_string()),
        (
            "another service's resource",
            "arn:aws:s3:::contract/ppa-cross-service".to_string(),
        ),
        (
            "a billing resource that is not a contract",
            "arn:aws:billing::000000000000:billingview/primary".to_string(),
        ),
        (
            "an account segment that is not 12 digits",
            "arn:aws:billing::12345:contract/ppa-cross-service".to_string(),
        ),
        (
            "a contract id one character past the pattern",
            contract_arn(&too_long_id),
        ),
        (
            "a contract id ending outside the pattern's final class",
            contract_arn("trailing-"),
        ),
    ];

    for (case, arn) in &malformed {
        let (status, body) = disassociate(&router, arn).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException for {arn:?}, got {status} {body}"
        );
    }

    // A request that omits the required member is refused the same way.
    let (status, body) = call(&router, "DisassociateContract", &json!({})).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case \"no contractArn at all\": expected 400 ValidationException, got {status} {body}"
    );

    // What the refusals kept: the stored contract still holds its association.
    assert_reported(
        &router,
        "after the malformed requests",
        &contract_arn(rows()[0].contract_id),
        ASSOCIATION_STATUS_ASSOCIATED,
        rows()[0].last_associated_at,
    )
    .await;
}
