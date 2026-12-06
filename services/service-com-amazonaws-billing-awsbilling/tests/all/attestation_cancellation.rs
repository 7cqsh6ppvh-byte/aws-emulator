// SPDX-License-Identifier: CC0-1.0

//! `CancelContractualInvestmentAttestation`, end to end over the awsJson1_0
//! wire.
//!
//! Every assertion here is about ONE rule: a cancellation is admitted by the
//! STATUS the stored attestation carries — one still pending is moved to
//! `PENDING_CANCELLATION` and reaches the terminal `CANCELLED` once the
//! cancellation falls due, releasing the value it claimed against its
//! investment's cap; one whose cancellation this API already took is answered
//! with the same empty success and nothing further is performed; and one whose
//! outcome is already settled is refused.
//!
//! A contract and its investment terms are negotiated with Amazon Web Services
//! outside this API, so nothing in the emulator mints one and the store is
//! empty on a fresh emulator: the tables below put the contract, its investment
//! summary and the attestations in state directly (the same shared engine the
//! router hands every handler) and then drive the API against them. The one
//! case about the released cap drives the whole round trip instead — two
//! submissions through `CreateContractualInvestmentAttestation`, read back
//! through `ListContractualInvestmentAttestations`.
//!
//! The rows differ along everything the rule generalises over: the status the
//! attestation carries when the cancellation is asked for (every value the
//! model's `InvestmentAttestationStatus` enum declares), the length of the
//! cancellation reason (both bounds of the modeled `CancellationReason`), how
//! many times the cancellation is asked for, and which part of the request
//! resolves to nothing.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::INVESTMENT_ATTESTATION_STATUS_VALUES;
use service_com_amazonaws_billing_awsbilling::state::{
    contract_arn, AttestationApprover, AttestedDistribution, ContractualInvestment,
    ContractualInvestmentAttestation, ContractualInvestmentSummary, ContractualInvestmentTerms,
    OutcomeBasedTerms, PrivatePricingContract, ARN_NOT_FOUND_MESSAGE, ATTESTATION_RESOURCE_TYPE,
    ATTESTATION_STATUS_CANCELLED, ATTESTATION_STATUS_DISBURSED,
    ATTESTATION_STATUS_PENDING_CANCELLATION, ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
    ATTESTATION_STATUS_PENDING_REVIEW, ATTESTATION_STATUS_REJECTED, CONTRACT_RESOURCE_TYPE,
    INVESTMENT_TYPE_OUTCOME_BASED,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// The contract whose attestations every case cancels.
const CONTRACT_ID: &str = "ppa-cancellations-2026";

/// The contract id printed on that contract's document, which a submission
/// presents to confirm it has access to the contract.
const DOCUMENT_ID: &str = "CTR-9920144";

/// The investment summary the attested investments are under, and its name.
const SUMMARY_ID: &str = "summary-outcomes-2026";
const SUMMARY_NAME: &str = "2026 modernization outcomes";

/// The investment every seeded attestation claims.
const INVESTMENT_ID: &str = "outcome-migration";

/// The one account the contract makes eligible to receive an investment, so a
/// submission that names no distribution has a single place for the value to
/// go.
const INVESTMENT_ACCOUNT: &str = "111122223333";

/// The instant the seeded attestations were submitted and last updated: a fixed
/// date in the past, so an update the code under test performs is visible as a
/// later instant without any case reading the wall clock.
const SEEDED_ATTESTED_AT_SECS: u64 = 1_767_225_600;
const SEEDED_UPDATED_AT_SECS: u64 = 1_767_312_000;

/// One router over ONE shared engine — what `core/router` builds in
/// production, so every call in a test observes the same state.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Send one awsJson1_0 call and return its HTTP status and decoded body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AWSBilling.{operation}"))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/billing/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

/// One `CancelContractualInvestmentAttestation` call.
async fn cancel(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "CancelContractualInvestmentAttestation", request).await
}

/// One `CancelContractualInvestmentAttestation` call that must succeed.
async fn cancelled(router: &MultiServiceRouter, case: &str, request: &Value) {
    let (status, body) = cancel(router, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
}

/// One `ListContractualInvestmentAttestations` call that must succeed, with its
/// decoded body.
async fn listed(router: &MultiServiceRouter, case: &str, contract: &str) -> Value {
    let request = json!({ "contractArn": contract });
    let (status, body) = call(
        router,
        "ListContractualInvestmentAttestations",
        &request,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    body
}

/// The `__type` an awsJson error body carries, without its namespace prefix.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The attestation `attestation_id` as a read of the contract's attestations
/// reports it, or `Value::Null` when the page carries no such attestation.
fn reported(body: &Value, attestation_id: &str) -> Value {
    body["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["attestationId"].as_str() == Some(attestation_id))
        .cloned()
        .unwrap_or(Value::Null)
}

/// An instant from epoch seconds — a fixed date, never one the code under test
/// computed.
fn at_secs(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

/// An attestation window that is open when the case runs: it opened a day ago
/// and closes a year from now, so no case depends on how fast the host runs.
fn open_window() -> (SystemTime, SystemTime) {
    let now = SystemTime::now();
    (
        now - Duration::from_secs(24 * 60 * 60),
        now + Duration::from_secs(365 * 24 * 60 * 60),
    )
}

/// A contract of the caller's own account with one eligible investment account
/// and no restriction.
fn recorded_contract() -> PrivatePricingContract {
    PrivatePricingContract {
        arn: contract_arn(CONTRACT_ID),
        term_start: at_secs(1_735_689_600),
        term_end: at_secs(1_798_761_600),
        contract_type: Some("Cross-Service".to_string()),
        associated: true,
        last_associated_at: Some(at_secs(1_735_689_600)),
        contract_document_id: DOCUMENT_ID.to_string(),
        investment_accounts: vec![INVESTMENT_ACCOUNT.to_string()],
        contract_restrictions: Vec::new(),
        // The legal entities on the contract document, which a cancellation
        // reports nothing of.
        legal_entities: Vec::new(),
    }
}

/// An outcome-based investment — the kind an attestation claims — capped at
/// `restriction_caps_minor` and attested as a monetary amount, having no
/// multiplier.
fn outcome_investment(restriction_caps_minor: Vec<i64>) -> ContractualInvestment {
    let window = open_window();
    ContractualInvestment {
        investment_id: INVESTMENT_ID.to_string(),
        currency_code: "USD".to_string(),
        terms: ContractualInvestmentTerms::OutcomeBased(OutcomeBasedTerms {
            outcome_description: "complete the migration outcome".to_string(),
            attestation_window_start: window.0,
            attestation_window_end: window.1,
            multipliers: Vec::new(),
            restriction_caps_minor,
            disbursed_value_minor: 0,
        }),
    }
}

/// Record the contract and the investment summary that awards the investment
/// every case attests, asserting both stores took them.
fn seed_contract(engine: &Arc<engine::InMemoryEngine>, caps_minor: Vec<i64>) -> String {
    let contract = recorded_contract();
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_private_pricing_contract(contract.clone()),
        "the store must take the contract {:?}",
        contract.arn
    );
    assert!(
        state.record_contractual_investment_summary(ContractualInvestmentSummary {
            contract_arn: contract.arn.clone(),
            investment_summary_id: SUMMARY_ID.to_string(),
            investment_name: SUMMARY_NAME.to_string(),
            // The summary's recorded type is the kind of investment it awards,
            // and the contract states no ceiling on what it may disburse: the
            // investment's own restriction caps are what these cases turn on.
            investment_type: INVESTMENT_TYPE_OUTCOME_BASED.to_string(),
            max_allowed_disbursement: None,
            investments: vec![outcome_investment(caps_minor)],
        }),
        "the store must take the investment summary of {:?}",
        contract.arn
    );
    contract.arn
}

/// One attestation as the store holds it, carrying `status` and nothing of a
/// cancellation.
fn recorded_attestation(attestation_id: &str, status: &str) -> ContractualInvestmentAttestation {
    ContractualInvestmentAttestation {
        attestation_id: attestation_id.to_string(),
        contract_arn: contract_arn(CONTRACT_ID),
        investment_summary_id: SUMMARY_ID.to_string(),
        investment_id: INVESTMENT_ID.to_string(),
        attested_at: at_secs(SEEDED_ATTESTED_AT_SECS),
        updated_at: at_secs(SEEDED_UPDATED_AT_SECS),
        status: status.to_string(),
        investment_disbursed_at: None,
        currency_code: "USD".to_string(),
        attested_value_minor: 250_000,
        distributions: vec![AttestedDistribution {
            account_id: INVESTMENT_ACCOUNT.to_string(),
            amount_minor: 250_000,
        }],
        rejection_reasons: if status == ATTESTATION_STATUS_REJECTED {
            vec!["the outcome was not evidenced".to_string()]
        } else {
            Vec::new()
        },
        approver: AttestationApprover {
            name: "Dana Reyes".to_string(),
            title: "Chief Financial Officer".to_string(),
            email: "dana.reyes@example.com".to_string(),
        },
        additional_recipients: Vec::new(),
        client_token: None,
        cancellation_reason: None,
        cancellation_completes_at: None,
        // A record put in the store directly, not by a submission, so the clock
        // owes it no lifecycle step: it carries the status its row states for
        // as long as the case runs.
        lifecycle_due_at: None,
    }
}

/// Put `attestations` in the store, asserting it took each one.
fn seed_attestations(
    engine: &Arc<engine::InMemoryEngine>,
    attestations: Vec<ContractualInvestmentAttestation>,
) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for attestation in attestations {
        let id = attestation.attestation_id.clone();
        assert!(
            state.record_investment_attestation(attestation),
            "the store must take the attestation {id:?}"
        );
    }
}

/// The attestation `attestation_id` as the store holds it.
///
/// Read off the store directly, so what it reports is the record as the last
/// write left it — nothing of the clock is settled by reading it this way.
fn held(
    engine: &Arc<engine::InMemoryEngine>,
    attestation_id: &str,
) -> ContractualInvestmentAttestation {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state
        .investment_attestation(&contract_arn(CONTRACT_ID), attestation_id)
        .cloned()
        .unwrap_or_else(|| panic!("the store must hold the attestation {attestation_id:?}"))
}

/// A cancellation request for `attestation_id`, giving `reason`.
fn request(attestation_id: &str, reason: &str) -> Value {
    json!({
        "contractArn": contract_arn(CONTRACT_ID),
        "attestationId": attestation_id,
        "reason": reason,
    })
}

/// Read the contract's attestations through the API until `attestation_id`
/// reports `status`, or a generous deadline passes.
///
/// The CONDITION is waited for rather than a fixed time: the deadline is far
/// longer than the span a cancellation takes to settle, so a loaded or a fast
/// host reaches the same verdict.
async fn await_reported_status(
    router: &MultiServiceRouter,
    case: &str,
    contract: &str,
    attestation_id: &str,
    status: &str,
) -> Value {
    let deadline = SystemTime::now() + Duration::from_secs(120);
    loop {
        let body = listed(router, case, contract).await;
        let item = reported(&body, attestation_id);
        if item["attestationStatus"].as_str() == Some(status) {
            return item;
        }
        assert!(
            SystemTime::now() < deadline,
            "case {case:?}: expected attestation {attestation_id:?} to report the status \
             {status:?}, got {item}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What a cancellation does to an attestation carrying one particular status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// The attestation is still pending, so the cancellation is taken: the
    /// record moves to `PENDING_CANCELLATION` and carries the reason given.
    Taken,
    /// The cancellation was already asked for, so the call performs nothing
    /// further and the record stands as it is.
    AlreadyAsked,
    /// The attestation's outcome is settled, so there is nothing left to
    /// cancel: the modeled 409.
    Refused,
}

/// One row of the status table: the status an attestation carries, the reason
/// the cancellation gives and what the call does to it.
struct Row {
    case: &'static str,
    attestation_id: &'static str,
    status: &'static str,
    reason: String,
    outcome: Outcome,
}

#[tokio::test]
async fn what_a_cancellation_does_is_decided_by_the_status_the_attestation_carries() {
    let (router, engine) = emulator();
    let contract = seed_contract(&engine, Vec::new());

    // One row per value the model's `InvestmentAttestationStatus` enum declares
    // (`smithy_query(query="shape", shape="InvestmentAttestationStatus")`), and
    // the reason lengths span both bounds of the modeled `CancellationReason`
    // (1..80).
    let rows = vec![
        Row {
            case: "an attestation waiting for its executive approval",
            attestation_id: "att-pending-approval",
            status: ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
            reason: "x".to_string(),
            outcome: Outcome::Taken,
        },
        Row {
            case: "an attestation under review",
            attestation_id: "att-pending-review",
            status: ATTESTATION_STATUS_PENDING_REVIEW,
            reason: "o".repeat(80),
            outcome: Outcome::Taken,
        },
        Row {
            case: "an attestation whose cancellation was already asked for",
            attestation_id: "att-pending-cancellation",
            status: ATTESTATION_STATUS_PENDING_CANCELLATION,
            reason: "the outcome was withdrawn".to_string(),
            outcome: Outcome::AlreadyAsked,
        },
        Row {
            case: "an attestation that is already cancelled",
            attestation_id: "att-cancelled",
            status: ATTESTATION_STATUS_CANCELLED,
            reason: "the outcome was withdrawn".to_string(),
            outcome: Outcome::AlreadyAsked,
        },
        Row {
            case: "an attestation whose investment was disbursed",
            attestation_id: "att-disbursed",
            status: ATTESTATION_STATUS_DISBURSED,
            reason: "the outcome was withdrawn".to_string(),
            outcome: Outcome::Refused,
        },
        Row {
            case: "an attestation that was rejected",
            attestation_id: "att-rejected",
            status: ATTESTATION_STATUS_REJECTED,
            reason: "the outcome was withdrawn".to_string(),
            outcome: Outcome::Refused,
        },
    ];
    // The table spans the whole status class, so no value the model declares is
    // left without a case.
    for declared in INVESTMENT_ATTESTATION_STATUS_VALUES {
        assert!(
            rows.iter().any(|row| &row.status == declared),
            "every status the model declares needs a row, {declared:?} has none"
        );
    }
    seed_attestations(
        &engine,
        rows.iter()
            .map(|row| recorded_attestation(row.attestation_id, row.status))
            .collect(),
    );

    for Row {
        case,
        attestation_id,
        status,
        reason,
        outcome,
    } in &rows
    {
        let (http_status, body) = cancel(&router, &request(attestation_id, reason)).await;
        let expected_status = if *outcome == Outcome::Refused { 409 } else { 200 };
        assert_eq!(
            http_status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {http_status} {body}"
        );
        if *outcome == Outcome::Refused {
            assert_eq!(
                error_code(&body),
                "ConflictException",
                "case {case:?}: an attestation that is no longer pending conflicts with a \
                 cancellation, got {body}"
            );
            assert_eq!(
                (
                    body["resourceId"].as_str(),
                    body["resourceType"].as_str(),
                    body["message"].as_str(),
                ),
                (
                    Some(*attestation_id),
                    Some(ATTESTATION_RESOURCE_TYPE),
                    Some(
                        format!(
                            "Attestation {attestation_id} is {status} and is no longer pending, \
                             so it can't be cancelled."
                        )
                        .as_str()
                    ),
                ),
                "case {case:?}: expected the refusal to name the attestation and the status it \
                 carries, got {body}"
            );
        }

        let record = held(&engine, attestation_id);
        let expected_record_status = match outcome {
            Outcome::Taken => ATTESTATION_STATUS_PENDING_CANCELLATION,
            Outcome::AlreadyAsked | Outcome::Refused => status,
        };
        assert_eq!(
            record.status, expected_record_status,
            "case {case:?}: expected the stored status {expected_record_status:?}, got {record:?}"
        );
        match outcome {
            Outcome::Taken => {
                assert_eq!(
                    record.cancellation_reason.as_deref(),
                    Some(reason.as_str()),
                    "case {case:?}: expected the reason the cancellation gave on the record, \
                     got {record:?}"
                );
                assert!(
                    record.cancellation_completes_at.is_some(),
                    "case {case:?}: a cancellation on its way falls due at a recorded instant, \
                     got {record:?}"
                );
                assert!(
                    record.updated_at > at_secs(SEEDED_UPDATED_AT_SECS),
                    "case {case:?}: the cancellation is the record's last update, got {record:?}"
                );
            }
            Outcome::AlreadyAsked | Outcome::Refused => {
                assert_eq!(
                    (
                        record.cancellation_reason.as_deref(),
                        record.cancellation_completes_at,
                        record.updated_at,
                    ),
                    (None, None, at_secs(SEEDED_UPDATED_AT_SECS)),
                    "case {case:?}: a call that performs nothing further leaves the record as it \
                     was, got {record:?}"
                );
            }
        }
        // Whatever the call did, the attestation is not one a further
        // cancellation can take: "you can cancel an attestation only while it
        // is still pending".
        assert!(
            !record.is_cancellable(),
            "case {case:?}: expected the record to be past cancelling, got {record:?}"
        );
        let item = reported(&listed(&router, case, &contract).await, attestation_id);
        assert_eq!(
            item["isCancellable"].as_bool(),
            Some(false),
            "case {case:?}: expected the read to report the attestation as not cancellable, \
             got {item}"
        );
    }
}

#[tokio::test]
async fn a_cancellation_reaches_the_terminal_status_once_it_falls_due() {
    let (router, engine) = emulator();
    let contract = seed_contract(&engine, Vec::new());
    seed_attestations(
        &engine,
        vec![recorded_attestation(
            "att-settling",
            ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
        )],
    );

    let case = "an attestation whose cancellation is on its way";
    cancelled(
        &router,
        case,
        &request("att-settling", "the outcome was withdrawn"),
    )
    .await;
    // The transient status the call leaves the attestation in is what this case
    // is about, so the read follows the call immediately: a cancellation does
    // not land in its terminal status at once.
    let item = reported(&listed(&router, case, &contract).await, "att-settling");
    assert_eq!(
        (
            item["attestationStatus"].as_str(),
            item["isCancellable"].as_bool(),
        ),
        (Some(ATTESTATION_STATUS_PENDING_CANCELLATION), Some(false)),
        "case {case:?}: expected the asked-for cancellation to be on its way, got {item}"
    );

    let settled = await_reported_status(
        &router,
        case,
        &contract,
        "att-settling",
        ATTESTATION_STATUS_CANCELLED,
    )
    .await;
    assert_eq!(
        settled["isCancellable"].as_bool(),
        Some(false),
        "case {case:?}: expected a cancelled attestation to report no cancelling left, \
         got {settled}"
    );
    let record = held(&engine, "att-settling");
    assert_eq!(
        (record.status.as_str(), record.cancellation_completes_at),
        (ATTESTATION_STATUS_CANCELLED, None),
        "case {case:?}: expected the settled record to carry the terminal status and no \
         cancellation still on its way, got {record:?}"
    );
    assert_eq!(
        record.cancellation_reason.as_deref(),
        Some("the outcome was withdrawn"),
        "case {case:?}: expected the reason the cancellation gave to stand, got {record:?}"
    );
    assert!(
        record.is_terminal() && !record.claims_value(),
        "case {case:?}: a cancelled attestation is terminal and claims nothing, got {record:?}"
    );
}

#[tokio::test]
async fn asking_for_the_same_cancellation_again_performs_nothing_further() {
    let (router, engine) = emulator();
    seed_contract(&engine, Vec::new());
    seed_attestations(
        &engine,
        vec![recorded_attestation(
            "att-retried",
            ATTESTATION_STATUS_PENDING_REVIEW,
        )],
    );

    let case = "a cancellation asked for twice";
    cancelled(&router, case, &request("att-retried", "the outcome was withdrawn")).await;
    let first = held(&engine, "att-retried");
    // A retry carrying another reason is still a retry: the operation is
    // idempotent, so the call performs nothing further.
    for (attempt, reason) in [(2, "the outcome was withdrawn"), (3, "a different reason")] {
        cancelled(&router, case, &request("att-retried", reason)).await;
        let again = held(&engine, "att-retried");
        assert_eq!(
            (
                again.status.as_str(),
                again.cancellation_reason.as_deref(),
                again.cancellation_completes_at,
                again.updated_at,
            ),
            (
                first.status.as_str(),
                first.cancellation_reason.as_deref(),
                first.cancellation_completes_at,
                first.updated_at,
            ),
            "case {case:?}: attempt {attempt} must leave the record the first call wrote, \
             got {again:?} after {first:?}"
        );
    }
}

#[tokio::test]
async fn a_cancelled_attestation_releases_the_value_it_claimed_against_the_investments_cap() {
    let (router, engine) = emulator();
    // The investment's restrictions cap what can be disbursed for it at the
    // value of one attestation, so a second submission fits only once the
    // first one's claim is released.
    let contract = seed_contract(&engine, vec![250_000]);
    let submission = json!({
        "contractArn": contract.clone(),
        "contractDocumentId": DOCUMENT_ID,
        "investmentSummaryId": SUMMARY_ID,
        "investmentId": INVESTMENT_ID,
        "approverDetails": {
            "name": "Dana Reyes",
            "title": "Chief Financial Officer",
            "email": "dana.reyes@example.com",
        },
        "attestationDetails": {
            "attestationValue": {
                "attestationAmount": { "currencyCode": "USD", "currencyAmount": "2500.00" },
            },
        },
    });

    let case = "a capped investment attested twice, with the first attestation cancelled";
    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &submission,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the first submission to be taken, got {status} {body}"
    );
    let first_id = body["attestationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an attestationId, got {body}"))
        .to_string();

    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &submission,
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "ConflictException"),
        "case {case:?}: the whole cap is claimed, so a second submission conflicts, \
         got {status} {body}"
    );

    cancelled(&router, case, &request(&first_id, "the outcome was withdrawn")).await;
    await_reported_status(
        &router,
        case,
        &contract,
        &first_id,
        ATTESTATION_STATUS_CANCELLED,
    )
    .await;

    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &submission,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a cancelled attestation claims none of the cap, so the submission fits \
         again, got {status} {body}"
    );
    assert_ne!(
        body["attestationId"].as_str(),
        Some(first_id.as_str()),
        "case {case:?}: expected a second attestation rather than the cancelled one, got {body}"
    );
}

/// One refused cancellation: what the request names and how it is refused.
struct Refusal {
    case: &'static str,
    request: Value,
    status: u16,
    error: &'static str,
    resource: Option<(&'static str, String)>,
}

#[tokio::test]
async fn a_cancellation_naming_something_that_resolves_to_nothing_is_refused() {
    let (router, engine) = emulator();
    seed_contract(&engine, Vec::new());
    seed_attestations(
        &engine,
        vec![recorded_attestation(
            "att-present",
            ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
        )],
    );
    let absent_contract = contract_arn("ppa-never-recorded");
    let foreign_contract = "arn:aws:billing::111122223333:contract/ppa-another-account";

    let cases = vec![
        Refusal {
            case: "a contract ARN of another account",
            request: json!({
                "contractArn": foreign_contract,
                "attestationId": "att-present",
                "reason": "the outcome was withdrawn",
            }),
            status: 403,
            error: "AccessDeniedException",
            resource: None,
        },
        Refusal {
            case: "a contract ARN of this account that no contract answers to",
            request: json!({
                "contractArn": absent_contract,
                "attestationId": "att-present",
                "reason": "the outcome was withdrawn",
            }),
            status: 404,
            error: "ResourceNotFoundException",
            resource: Some((CONTRACT_RESOURCE_TYPE, ARN_NOT_FOUND_MESSAGE.to_string())),
        },
        Refusal {
            case: "an attestation the contract records nothing under",
            request: request("att-never-submitted", "the outcome was withdrawn"),
            status: 404,
            error: "ResourceNotFoundException",
            resource: Some((
                ATTESTATION_RESOURCE_TYPE,
                "The specified attestation in the request doesn't exist.".to_string(),
            )),
        },
        Refusal {
            case: "a reason one character past the modeled 1..80",
            request: request("att-present", &"o".repeat(81)),
            status: 400,
            error: "ValidationException",
            resource: None,
        },
    ];

    for Refusal {
        case,
        request: body,
        status: expected_status,
        error: expected_error,
        resource,
    } in cases
    {
        let (status, response) = cancel(&router, &body).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status} for {body}, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            expected_error,
            "case {case:?}: expected a {expected_error}, got {response}"
        );
        if let Some((resource_type, message)) = resource {
            assert_eq!(
                (
                    response["resourceType"].as_str(),
                    response["message"].as_str(),
                ),
                (Some(resource_type), Some(message.as_str())),
                "case {case:?}: expected the error to name what did not resolve, got {response}"
            );
        }
        // A refused cancellation writes nothing: the attestation the request
        // named, or named instead of, is left as it was.
        let record = held(&engine, "att-present");
        assert_eq!(
            (
                record.status.as_str(),
                record.cancellation_reason.as_deref(),
                record.cancellation_completes_at,
            ),
            (ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL, None, None),
            "case {case:?}: expected a refused call to leave the record untouched, got {record:?}"
        );
    }
}
