// SPDX-License-Identifier: CC0-1.0

//! The precondition `DisassociateContract` documents on its request, end to end
//! over the awsJson1_0 wire.
//!
//! One rule: an operation that removes a state its modelled documentation says the
//! request's target must previously have been in refuses a target that was never in
//! it with the modelled client validation error, and lets its documented
//! idempotency cover only a repeat of a call that did succeed. For
//! `DisassociateContract` that reads: "The account must have been associated with
//! the contract previously. This operation is idempotent, so retrying is safe"
//! (`smithy_query(query="doc", shape="DisassociateContract")`), so a contract the
//! account has associated at some instant is removed and removable again, while a
//! contract it never associated is refused 400 `ValidationException` and left
//! exactly as the store held it.
//!
//! The rows differ along what the rule generalises over: whether the record shows
//! the account ever took the association and whether it holds one now, the
//! contract's classification, the width of its term, how many contracts the store
//! holds, and whether the association was taken through `AssociateContract` in the
//! same run or seeded on the record. The reader is `ListContracts` and the writer
//! `AssociateContract`, both implemented reads and writes of the very same records,
//! so what a refusal did or did not change is asserted through the API.
//!
//! The harness (the router over one shared engine, the `ListContracts` call, the
//! contract constructor and the store writer) is the one `private_pricing_contracts.rs`
//! owns, so every suite over these records reads and writes them the same way.

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::state::{
    contract_arn, PrivatePricingContract, ASSOCIATION_STATUS_ASSOCIATED,
    ASSOCIATION_STATUS_NOT_ASSOCIATED,
};

use crate::billing_views::{call, error_code};
use crate::private_pricing_contracts::{at, eligible, emulator, list, record, secs};
use crate::rejection_fidelity::message;

/// The sentence the operation's own modelled documentation states the
/// precondition in: "The account must have been associated with the contract
/// previously." (`smithy_query(query="doc", shape="DisassociateContract")`).
const NEVER_ASSOCIATED_MESSAGE: &str =
    "The account must have been associated with the contract previously.";

/// The `ValidationExceptionReason` a refusal decided from one request member
/// carries, of the values the modelled `ValidationExceptionReason` enum declares
/// (`unknownOperation | cannotParse | fieldValidationFailed | other`).
const VALIDATION_REASON_FIELD: &str = "fieldValidationFailed";

/// The one member `DisassociateContractRequest` carries, which a refusal decided
/// from the contract the request named reports in its `fieldList`.
const CONTRACT_ARN_MEMBER: &str = "contractArn";

/// One `DisassociateContract` call for the ARN under test.
async fn disassociate(router: &smithy_server_runtime::MultiServiceRouter, arn: &str) -> (u16, Value) {
    call(
        router,
        "DisassociateContract",
        &json!({ "contractArn": arn }),
    )
    .await
}

/// One `AssociateContract` call presenting the id printed on the contract's own
/// document, which is what the operation requires to confirm access to it.
async fn associate(
    router: &smithy_server_runtime::MultiServiceRouter,
    contract: &PrivatePricingContract,
) -> (u16, Value) {
    call(
        router,
        "AssociateContract",
        &json!({
            "contractArn": contract.arn,
            "contractDocumentId": contract.contract_document_id,
        }),
    )
    .await
}

/// The `ListContracts` item reported for `arn`, asserting the read succeeded.
async fn reported(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    arn: &str,
) -> Value {
    let (status, body) = list(router, &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the harness read must answer 200, got {status} {body}"
    );
    body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["contractArn"].as_str() == Some(arn))
                .cloned()
        })
        .unwrap_or_else(|| panic!("case {case:?}: expected {arn} among the reported contracts"))
}

/// Assert the read reports `arn` with `status` and the last-association instant
/// `last_associated_at`.
async fn assert_reported(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    arn: &str,
    status: &str,
    last_associated_at: Option<&str>,
) {
    let item = reported(router, case, arn).await;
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

/// Assert the answer is the modelled refusal of a contract the account never
/// associated: the status and code the model gives the error class, the sentence
/// the precondition is documented in, and the member the decision was made from.
fn assert_precondition_refusal(case: &str, status: u16, body: &Value) {
    assert_eq!(
        (status, error_code(body).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} {body}"
    );
    assert_eq!(
        message(body),
        NEVER_ASSOCIATED_MESSAGE,
        "case {case:?}: expected the sentence the precondition is documented in, got {body}"
    );
    assert_eq!(
        body["reason"].as_str(),
        Some(VALIDATION_REASON_FIELD),
        "case {case:?}: expected the modelled reason for a member-level refusal, got {body}"
    );
    assert_eq!(
        body["fieldList"]
            .as_array()
            .map(|fields| fields
                .iter()
                .map(|field| field["name"].as_str().unwrap_or_default().to_string())
                .collect::<Vec<String>>()),
        Some(vec![CONTRACT_ARN_MEMBER.to_string()]),
        "case {case:?}: expected the refusal to name the member it was decided from, got {body}"
    );
}

/// Assert a successful removal answered the modelled response, which carries no
/// member at all (`DisassociateContractResponse` is an empty structure).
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

/// One contract the store holds before the call: its classification, the width of
/// its term, and what the record shows the account did with it.
struct Row {
    case: &'static str,
    contract_id: &'static str,
    term_start: &'static str,
    term_end: &'static str,
    /// One of the values the modelled `ContractType` enum declares
    /// (`smithy_query(query="shape", shape="ContractType")`), or `None` for a
    /// contract whose classification the model leaves unrecorded.
    contract_type: Option<&'static str>,
    associated: bool,
    last_associated_at: Option<&'static str>,
}

/// The rows: contracts the account never associated and contracts it did, over
/// every classification the model declares and one it leaves unrecorded, across
/// terms a day, a year and a decade wide.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cross-service contract the account never associated",
            contract_id: "never-cross-service",
            term_start: "2024-01-01T00:00:00Z",
            term_end: "2024-12-31T23:59:59Z",
            contract_type: Some("Cross-Service"),
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "a one-day service-specific contract the account never associated",
            contract_id: "never-service-specific-one-day",
            term_start: "2025-07-01T00:00:00Z",
            term_end: "2025-07-01T23:59:59Z",
            contract_type: Some("Service-Specific"),
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "an other-arrangement contract the account never associated",
            contract_id: "never-other-arrangement",
            term_start: "2026-06-15T12:00:00Z",
            term_end: "2027-06-14T12:00:00Z",
            contract_type: Some("Other"),
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "a decade-long contract of unrecorded classification, never associated",
            contract_id: "never-untyped-decade",
            term_start: "2019-03-01T00:00:00Z",
            term_end: "2029-02-28T23:59:59Z",
            contract_type: None,
            associated: false,
            last_associated_at: None,
        },
        Row {
            case: "a contract the account holds associated",
            contract_id: "held",
            term_start: "2023-01-01T00:00:00Z",
            term_end: "2023-12-31T23:59:59Z",
            contract_type: Some("Cross-Service"),
            associated: true,
            last_associated_at: Some("2023-02-02T02:02:02Z"),
        },
        Row {
            case: "a contract associated once and already given up",
            contract_id: "given-up",
            term_start: "2022-05-01T00:00:00Z",
            term_end: "2024-04-30T23:59:59Z",
            contract_type: Some("Other"),
            associated: false,
            last_associated_at: Some("2022-06-07T08:09:10Z"),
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

#[tokio::test]
async fn a_contract_the_account_never_associated_is_refused_and_one_it_did_is_removed() {
    let (router, engine) = emulator();
    let rows = rows();
    let contracts: Vec<PrivatePricingContract> = rows.iter().map(stored).collect();
    record(&engine, &contracts);

    for row in &rows {
        let case = row.case;
        let arn = contract_arn(row.contract_id);
        let (status, body) = disassociate(&router, &arn).await;
        let ever_associated = row.associated || row.last_associated_at.is_some();
        if ever_associated {
            assert_empty_success(case, status, &body);
        } else {
            assert_precondition_refusal(case, status, &body);
        }
        // Either way the record now reports no association held — the removal
        // cleared it, the refusal never took one — and the instant the account
        // last associated the contract is untouched, so a refused request is
        // visible as having written nothing at all.
        assert_reported(
            &router,
            case,
            &arn,
            ASSOCIATION_STATUS_NOT_ASSOCIATED,
            row.last_associated_at,
        )
        .await;
    }
}

#[tokio::test]
async fn a_refusal_is_answered_however_often_it_is_repeated_and_whatever_else_the_store_holds() {
    let (router, engine) = emulator();
    let rows = rows();
    record(&engine, &rows.iter().map(stored).collect::<Vec<_>>());

    // A store holding every row at once: a refusal is decided from the contract
    // the request names, so neither the contracts beside it nor the number of
    // them changes the answer, and repeating the request is not a retry of a call
    // that succeeded.
    for row in rows.iter().filter(|row| row.last_associated_at.is_none()) {
        let arn = contract_arn(row.contract_id);
        let mut answers: Vec<(u16, Value)> = Vec::new();
        for attempt in 1..=3 {
            let case = format!("{}, attempt {attempt}", row.case);
            let (status, body) = disassociate(&router, &arn).await;
            assert_precondition_refusal(&case, status, &body);
            answers.push((status, body));
        }
        assert!(
            answers.windows(2).all(|pair| pair[0] == pair[1]),
            "case {:?}: every repeat answers what the first call answered, got {answers:?}",
            row.case
        );
    }

    // Nothing the refusals touched: every row still reports exactly what it was
    // recorded with.
    for row in &rows {
        let expected = if row.associated {
            ASSOCIATION_STATUS_ASSOCIATED
        } else {
            ASSOCIATION_STATUS_NOT_ASSOCIATED
        };
        assert_reported(
            &router,
            &format!("{}, after the refusals", row.case),
            &contract_arn(row.contract_id),
            expected,
            row.last_associated_at,
        )
        .await;
    }
}

#[tokio::test]
async fn taking_the_association_through_the_api_is_what_makes_the_removal_and_its_retry_succeed() {
    let (router, engine) = emulator();
    let rows = rows();
    let contracts: Vec<PrivatePricingContract> = rows.iter().map(stored).collect();
    record(&engine, &contracts);

    // The rows the account never associated: refused first, then associated
    // through `AssociateContract` — the implemented writer of the same record —
    // after which the removal succeeds and every repeat of it succeeds too,
    // which is the retry the documented idempotency covers.
    for (row, contract) in rows.iter().zip(&contracts) {
        if row.last_associated_at.is_some() || row.associated {
            continue;
        }
        let case = row.case;
        let (status, body) = disassociate(&router, &contract.arn).await;
        assert_precondition_refusal(&format!("{case}, before associating"), status, &body);

        let (status, body) = associate(&router, contract).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the harness association must answer 200, got {status} {body}"
        );
        let item = reported(&router, case, &contract.arn).await;
        assert_eq!(
            item["associationStatus"].as_str(),
            Some(ASSOCIATION_STATUS_ASSOCIATED),
            "case {case:?}: the association the call took must be reported, got {item}"
        );
        let taken_at = item["lastUpdatedAt"].as_f64();
        assert!(
            taken_at.is_some(),
            "case {case:?}: the instant the association was taken must be reported, got {item}"
        );

        for attempt in 1..=3 {
            let repeat = format!("{case}, removal attempt {attempt}");
            let (status, body) = disassociate(&router, &contract.arn).await;
            assert_empty_success(&repeat, status, &body);
            let item = reported(&router, &repeat, &contract.arn).await;
            assert_eq!(
                (
                    item["associationStatus"].as_str(),
                    item["lastUpdatedAt"].as_f64()
                ),
                (Some(ASSOCIATION_STATUS_NOT_ASSOCIATED), taken_at),
                "case {repeat:?}: the removal clears the association and keeps the instant \
                 the account took it, got {item}"
            );
        }
    }
}
