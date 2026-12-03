// SPDX-License-Identifier: CC0-1.0

//! `AssociateContract`, end to end over the awsJson1_0 wire.
//!
//! One rule: `AssociateContract` records the caller account's association with the
//! private pricing contract its `contractArn` names and dates it with the instant
//! the association was taken, so a later read reports that contract as one the
//! account holds associated and reports that instant as the time the contract was
//! last associated with the account. The contract document id the request carries
//! is what confirms the caller has access to the contract document, so a request
//! presenting another id is refused and records nothing. The call is repeatable: a
//! contract the account already holds associated is answered the same success and
//! left exactly as it was, instant included. An own-account ARN this store holds no
//! contract under is refused with the modeled 404, and an ARN of another account is
//! refused before the store is consulted at all.
//!
//! The reader is `ListContracts`, the implemented read of the very same records, so
//! what the association wrote is asserted through the API rather than through the
//! store. The rows differ along everything the rule generalises over: the
//! classification of the contract, the width of its term, whether the record holds
//! an association and whether it ever did, the length of the contract document id,
//! how many contracts the store holds, the account the ARN names, and the form of
//! the ARN and of the document id the request carries.
//!
//! The harness (the router over one shared engine, the `ListContracts` call, the
//! contract constructor and the store writer) is the one `private_pricing_contracts.rs`
//! owns, so this suite and the removal suite read and write the same records the
//! same way.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::CONTRACT_TYPE_VALUES;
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

/// How far either side of a call the instant it recorded may sit for the window
/// below to accept it. Generous on purpose: the assertion is that the association
/// is dated by the clock at the call rather than by a fixed or a replayed value,
/// not that the call was fast.
const CLOCK_WINDOW_SECONDS: f64 = 60.0;

/// Now, in epoch seconds, as the modeled `Timestamp` carries an instant on the
/// awsJson wire.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64()
}

/// One `AssociateContract` call for the ARN and document id under test.
async fn associate(router: &MultiServiceRouter, arn: &str, document_id: &str) -> (u16, Value) {
    call(
        router,
        "AssociateContract",
        &json!({ "contractArn": arn, "contractDocumentId": document_id }),
    )
    .await
}

/// The `ListContracts` item reported for `arn`, or `None` when the read reports no
/// contract under it.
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

/// The `associationStatus` and `lastUpdatedAt` the read reports for `arn`.
async fn reported_association(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
) -> (String, Option<f64>) {
    let item = reported(router, case, arn)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected {arn} among the reported contracts"));
    (
        item["associationStatus"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the read reports a status, got {item}"))
            .to_string(),
        item["lastUpdatedAt"].as_f64(),
    )
}

/// Assert that a successful association answered the modeled response, which
/// carries no member at all (`AssociateContractResponse` is an empty structure).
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

/// One contract the store holds before the association: its classification, the
/// width of its term, the id printed on its document, and whether the account holds
/// an association and when it last took one.
struct Row {
    case: &'static str,
    contract_id: &'static str,
    term_start: &'static str,
    term_end: &'static str,
    contract_type: Option<&'static str>,
    document_id: &'static str,
    associated: bool,
    last_associated_at: Option<&'static str>,
}

/// The longest contract document id the modeled `ContractDocumentId` admits: its
/// length bound is 1..36 (`smithy_query(query="operation",
/// operation="AssociateContract")`).
const LONGEST_DOCUMENT_ID: &str = "CTR-1750318-012345678901234567890123";

/// The rows every case below starts from: each classification the model's
/// `ContractType` enum declares (`smithy_query(query="shape",
/// shape="ContractType")`) and one the model leaves unrecorded, over terms a day, a
/// year and a decade wide, with document ids at both ends of the modeled length
/// bound, and in all three association states a record can be in — never
/// associated, associated, and associated once and then disassociated.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cross-service contract the account never associated",
            contract_id: "cross-service-fresh",
            term_start: "2024-01-01T00:00:00Z",
            term_end: "2024-12-31T23:59:59Z",
            contract_type: Some("Cross-Service"),
            document_id: "CTR-1750318",
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "a one-day service-specific contract whose document id is one character",
            contract_id: "service-specific-one-day",
            term_start: "2025-07-01T00:00:00Z",
            term_end: "2025-07-01T23:59:59Z",
            contract_type: Some("Service-Specific"),
            document_id: "7",
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "a decade-long contract whose classification is not recorded",
            contract_id: "untyped-decade",
            term_start: "2019-03-01T00:00:00Z",
            term_end: "2029-02-28T23:59:59Z",
            contract_type: None,
            document_id: LONGEST_DOCUMENT_ID,
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "an other-arrangement contract associated once and then disassociated",
            contract_id: "other-disassociated",
            term_start: "2026-06-15T12:00:00Z",
            term_end: "2027-06-14T12:00:00Z",
            contract_type: Some("Other"),
            document_id: "CTR-1750320",
            associated: false,
            last_associated_at: Some("2026-06-16T09:30:00Z"),
        },
        Row {
            case: "a contract the account already holds associated",
            contract_id: "already-associated",
            term_start: "2023-01-01T00:00:00Z",
            term_end: "2023-12-31T23:59:59Z",
            contract_type: Some("Cross-Service"),
            document_id: "CTR-1750321",
            associated: true,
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
    contract.contract_document_id = row.document_id.to_string();
    contract.associated = row.associated;
    contract.last_associated_at = row.last_associated_at.map(at);
    contract
}

/// The status the read reports for a row before anything associated it.
fn status_before(row: &Row) -> &'static str {
    if row.associated {
        ASSOCIATION_STATUS_ASSOCIATED
    } else {
        ASSOCIATION_STATUS_NOT_ASSOCIATED
    }
}

#[tokio::test]
async fn the_named_contract_reports_the_association_it_took_and_no_other_contract_moves() {
    let (router, engine) = emulator();
    let rows = rows();
    let contracts: Vec<PrivatePricingContract> = rows.iter().map(stored).collect();
    record(&engine, &contracts);

    // The classifications and the document-id lengths the rows cover.
    for declared in CONTRACT_TYPE_VALUES {
        assert!(
            rows.iter().any(|row| row.contract_type == Some(*declared)),
            "the table must cover the modelled contract type {declared:?}"
        );
    }
    assert_eq!(
        LONGEST_DOCUMENT_ID.len(),
        36,
        "the longest document id the table records must sit on the modeled length bound, got {}",
        LONGEST_DOCUMENT_ID.len()
    );

    // Each row is associated in turn, so every case runs against a store that
    // holds the other contracts too: a write that reached another record would
    // show up as a row whose reported association changed before its own turn
    // came.
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let arn = contract_arn(row.contract_id);
        let before = now_secs();
        let (status, body) = associate(&router, &arn, row.document_id).await;
        assert_empty_success(case, status, &body);
        let after = now_secs();

        let (status, last_updated_at) = reported_association(&router, case, &arn).await;
        assert_eq!(
            status, ASSOCIATION_STATUS_ASSOCIATED,
            "case {case:?}: expected the contract to report the association it took, \
             got {status:?}"
        );
        let dated = last_updated_at.unwrap_or_else(|| {
            panic!("case {case:?}: an associated contract reports when it was associated")
        });
        if row.associated {
            // A contract the account already held associated is left exactly as
            // it was: the instant that association was taken still dates it.
            assert_eq!(
                Some(dated),
                row.last_associated_at.map(secs),
                "case {case:?}: expected the instant the held association was taken, got {dated}"
            );
        } else {
            assert!(
                dated >= before - CLOCK_WINDOW_SECONDS && dated <= after + CLOCK_WINDOW_SECONDS,
                "case {case:?}: expected the association to be dated by the clock at the call, \
                 between {before} and {after}, got {dated}"
            );
            // A record that had been associated before reports the NEW
            // association, not the one it had.
            if let Some(previous) = row.last_associated_at.map(secs) {
                assert!(
                    dated > previous,
                    "case {case:?}: expected the association just taken to be later than the \
                     one the record had at {previous}, got {dated}"
                );
            }
        }

        for (other_index, other) in rows.iter().enumerate() {
            if other_index == index {
                continue;
            }
            let other_case = format!("{case}, then {}", other.case);
            // A row whose turn has passed is associated; a row whose turn has not
            // come still reports exactly what it was recorded with.
            let (other_status, other_dated) = reported_association(
                &router,
                &other_case,
                &contract_arn(other.contract_id),
            )
            .await;
            let expected = if other_index < index {
                ASSOCIATION_STATUS_ASSOCIATED
            } else {
                status_before(other)
            };
            assert_eq!(
                other_status, expected,
                "case {other_case:?}: expected the association the record holds, \
                 got {other_status:?}"
            );
            if other_index >= index {
                assert_eq!(
                    other_dated,
                    other.last_associated_at.map(secs),
                    "case {other_case:?}: a contract this call did not name keeps the instant it \
                     was recorded with, got {other_dated:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn repeating_the_association_answers_the_same_success_and_changes_nothing_further() {
    let (router, engine) = emulator();
    let rows = rows();
    record(&engine, &rows.iter().map(stored).collect::<Vec<_>>());

    for row in &rows {
        let arn = contract_arn(row.contract_id);
        let mut answers: Vec<(u16, Value)> = Vec::new();
        let mut dates: Vec<Option<f64>> = Vec::new();
        // Three calls: the first may have an association to take, the second and
        // third find the one it took, which is the state a retry of a call that
        // already succeeded sees.
        for attempt in 1..=3 {
            let case = format!("{}, attempt {attempt}", row.case);
            let (status, body) = associate(&router, &arn, row.document_id).await;
            assert_empty_success(&case, status, &body);
            answers.push((status, body));
            let (status, dated) = reported_association(&router, &case, &arn).await;
            assert_eq!(
                status, ASSOCIATION_STATUS_ASSOCIATED,
                "case {case:?}: expected the contract to still report the association, \
                 got {status:?}"
            );
            dates.push(dated);
        }
        assert!(
            answers.windows(2).all(|pair| pair[0] == pair[1]),
            "case {:?}: every repeat answers what the first call answered, got {answers:?}",
            row.case
        );
        assert!(
            dates.windows(2).all(|pair| pair[0] == pair[1]),
            "case {:?}: a retry performs no further action, so the instant the association was \
             taken does not move, got {dates:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_document_id_that_is_not_the_contracts_is_refused_and_records_nothing() {
    let (router, engine) = emulator();
    let rows = rows();
    record(&engine, &rows.iter().map(stored).collect::<Vec<_>>());

    // The row under test is one the account has never associated, so a write that
    // slipped through a refusal below would be visible as an association.
    let subject = &rows[0];
    let arn = contract_arn(subject.contract_id);
    let other_rows_document_id = rows[2].document_id;
    let presented = [
        ("an id nothing records", "CTR-0000000".to_string()),
        (
            "the contract's own id with one more character",
            format!("{}0", subject.document_id),
        ),
        (
            "the contract's own id one character short",
            subject.document_id[..subject.document_id.len() - 1].to_string(),
        ),
        (
            "the contract's own id in another case",
            subject.document_id.to_lowercase(),
        ),
        (
            "the id printed on ANOTHER contract this account holds",
            other_rows_document_id.to_string(),
        ),
        (
            "the longest id the model admits, which this contract does not carry",
            LONGEST_DOCUMENT_ID.to_string(),
        ),
    ];

    for (case, document_id) in &presented {
        let (status, body) = associate(&router, &arn, document_id).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected 403 AccessDeniedException for a document id that is not the \
             contract's, got {status} {body}"
        );
        let stated = message(&body);
        assert!(
            stated.contains(arn.as_str()) && stated.contains("billing:AssociateContract"),
            "case {case:?}: the refusal names the requested ARN and the denied action, \
             got {stated:?}"
        );
        // Both ids are `@sensitive`: the refusal discloses neither the one the
        // request presented nor the one the contract carries.
        assert!(
            !stated.contains(document_id.as_str()) && !stated.contains(subject.document_id),
            "case {case:?}: the refusal discloses no contract document id, got {stated:?}"
        );
        let (reported_status, dated) = reported_association(&router, case, &arn).await;
        assert_eq!(
            (reported_status.as_str(), dated),
            (ASSOCIATION_STATUS_NOT_ASSOCIATED, None),
            "case {case:?}: a refused call records no association, got {reported_status:?} \
             and {dated:?}"
        );
    }

    // What the refusals kept: the contract's OWN document id still associates it.
    let (status, body) = associate(&router, &arn, subject.document_id).await;
    assert_empty_success("the contract's own document id", status, &body);
    let (reported_status, _) =
        reported_association(&router, "the contract's own document id", &arn).await;
    assert_eq!(
        reported_status, ASSOCIATION_STATUS_ASSOCIATED,
        "case \"the contract's own document id\": expected the association to be recorded, \
         got {reported_status:?}"
    );
}

#[tokio::test]
async fn an_own_account_arn_no_contract_is_stored_under_is_refused_as_not_found() {
    let (router, engine) = emulator();
    let row = &rows()[0];
    let held = stored(row);
    record(&engine, std::slice::from_ref(&held));

    // The longest contract id the modeled pattern admits:
    // `[a-zA-Z0-9_\+=\.\@-]{0,70}[a-zA-Z0-9]`, so 71 characters. The member's
    // length bound (1..500) cannot be reached through a well-formed contract ARN,
    // because the pattern caps the resource segment far below it.
    let longest_id = format!("{}z", "a".repeat(70));
    let absent = [
        (
            "a contract id nothing is stored under",
            "no-such-contract".to_string(),
        ),
        (
            "a contract id that is a prefix of a stored one",
            row.contract_id.chars().take(4).collect::<String>(),
        ),
        (
            "a stored contract id with one more character",
            format!("{}x", row.contract_id),
        ),
        ("the longest contract id the pattern admits", longest_id),
    ];

    for (case, contract_id) in &absent {
        let arn = contract_arn(contract_id);
        // The document id of the contract the store DOES hold: an ARN that
        // resolves to nothing is refused as not found whatever the request
        // presents.
        let (status, body) = associate(&router, &arn, row.document_id).await;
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
            (body["resourceId"].as_str(), body["resourceType"].as_str()),
            (Some(arn.as_str()), Some(CONTRACT_RESOURCE_TYPE)),
            "case {case:?}: expected the error to report which ARN resolved to nothing, got {body}"
        );
        assert!(
            reported(&router, case, &arn).await.is_none(),
            "case {case:?}: a refused association mints no contract under {arn}"
        );
    }

    // What the refusals kept: the contract the store does hold is untouched.
    let (reported_status, dated) =
        reported_association(&router, "after the refusals", &held.arn).await;
    assert_eq!(
        (reported_status.as_str(), dated),
        (status_before(row), row.last_associated_at.map(secs)),
        "case \"after the refusals\": expected the stored contract exactly as it was, \
         got {reported_status:?} and {dated:?}"
    );
}

#[tokio::test]
async fn an_arn_of_another_account_is_refused_before_the_store_is_consulted() {
    let (router, engine) = emulator();

    // A contract recorded under an ARN of ANOTHER account: the refusal below
    // cannot be coming from a lookup, and it must leave that record as it found
    // it.
    let foreign_id = "another-accounts-contract";
    let foreign = PrivatePricingContract {
        arn: contract_arn_of(OTHER_ACCOUNT_ID, foreign_id),
        contract_document_id: "CTR-9900001".to_string(),
        ..eligible(
            foreign_id,
            "2024-01-01T00:00:00Z",
            "2024-12-31T23:59:59Z",
            Some("Cross-Service"),
        )
    };
    record(&engine, std::slice::from_ref(&foreign));

    // The rows vary the foreign account id, the partition the ARN names and the
    // contract id — including the one that IS recorded in the other account — and
    // the document id presented, which for the first row is that contract's own.
    let foreign_arns = [
        (
            "a contract recorded in the other account, with its own document id",
            foreign.arn.clone(),
            foreign.contract_document_id.clone(),
        ),
        (
            "a contract id nothing is stored under, in another account",
            contract_arn_of("111122223333", "does-not-exist"),
            "CTR-1750318".to_string(),
        ),
        (
            "another partition's contract",
            "arn:aws-us-gov:billing::111122223333:contract/ppa-cross-service".to_string(),
            "CTR-1750319".to_string(),
        ),
        (
            "yet another partition's contract",
            "arn:aws-cn:billing::999999999999:contract/ppa-other".to_string(),
            "7".to_string(),
        ),
    ];

    for (case, arn, document_id) in &foreign_arns {
        let (status, body) = associate(&router, arn, document_id).await;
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
            stated.contains("billing:AssociateContract"),
            "case {case:?}: the refusal names the denied action, got {stated:?}"
        );
    }

    // The other account's record holds no association: the call never reached the
    // store. `ListContracts` reports contracts of the caller's own account only,
    // so this one is read where it lives.
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    let held = state
        .private_pricing_contracts
        .get(&foreign.arn)
        .expect("the other account's contract is still stored");
    assert_eq!(
        (held.associated, held.last_associated_at),
        (false, None),
        "case \"after the cross-account refusals\": a refused call records no association, \
         got {held:?}"
    );
}

#[tokio::test]
async fn a_request_outside_the_modeled_input_form_is_refused() {
    let (router, engine) = emulator();
    let row = &rows()[0];
    record(&engine, std::slice::from_ref(&stored(row)));
    let held_arn = contract_arn(row.contract_id);

    // Source: the `contractArn` and `contractDocumentId` members of
    // `AssociateContract`, `smithy_query(query="operation",
    // operation="AssociateContract")` — the ARN of length 1..500 and pattern
    // `^arn:aws[a-z-]*:billing::[0-9]{12}:contract/[a-zA-Z0-9_\+=\.\@-]{0,70}[a-zA-Z0-9]$`,
    // the document id of length 1..36.
    let too_long_id = format!("{}z", "a".repeat(71));
    let malformed = [
        (
            "the empty ARN, one below the length bound",
            json!({ "contractArn": "", "contractDocumentId": row.document_id }),
        ),
        (
            "text that is not an ARN at all",
            json!({ "contractArn": "not-an-arn", "contractDocumentId": row.document_id }),
        ),
        (
            "another service's resource",
            json!({
                "contractArn": "arn:aws:s3:::contract/ppa-cross-service",
                "contractDocumentId": row.document_id,
            }),
        ),
        (
            "a billing resource that is not a contract",
            json!({
                "contractArn": "arn:aws:billing::000000000000:billingview/primary",
                "contractDocumentId": row.document_id,
            }),
        ),
        (
            "an account segment that is not 12 digits",
            json!({
                "contractArn": "arn:aws:billing::12345:contract/ppa-cross-service",
                "contractDocumentId": row.document_id,
            }),
        ),
        (
            "a contract id one character past the pattern",
            json!({
                "contractArn": contract_arn(&too_long_id),
                "contractDocumentId": row.document_id,
            }),
        ),
        (
            "a contract id ending outside the pattern's final class",
            json!({
                "contractArn": contract_arn("trailing-"),
                "contractDocumentId": row.document_id,
            }),
        ),
        (
            "an empty document id, one below its length bound",
            json!({ "contractArn": held_arn, "contractDocumentId": "" }),
        ),
        (
            "a document id one character past its length bound",
            json!({
                "contractArn": held_arn,
                "contractDocumentId": format!("{LONGEST_DOCUMENT_ID}0"),
            }),
        ),
        (
            "no contractDocumentId at all",
            json!({ "contractArn": held_arn }),
        ),
        (
            "no contractArn at all",
            json!({ "contractDocumentId": row.document_id }),
        ),
        ("neither member", json!({})),
    ];

    for (case, request) in &malformed {
        let (status, body) = call(&router, "AssociateContract", request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException for {request}, got {status} {body}"
        );
    }

    // What the refusals kept: the stored contract holds no association.
    let (reported_status, dated) =
        reported_association(&router, "after the malformed requests", &held_arn).await;
    assert_eq!(
        (reported_status.as_str(), dated),
        (ASSOCIATION_STATUS_NOT_ASSOCIATED, None),
        "case \"after the malformed requests\": a refused request records no association, \
         got {reported_status:?} and {dated:?}"
    );
}
