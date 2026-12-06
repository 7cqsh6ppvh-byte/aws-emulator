// SPDX-License-Identifier: CC0-1.0

//! The lifecycle a submitted investment attestation runs through, end to end
//! over the awsJson1_0 wire.
//!
//! Every assertion here is about ONE rule: a submission STARTS a lifecycle no
//! further call of this API drives, so each step of it is owed by the clock —
//! the attestation waits for the executive's click-to-accept, then for the
//! review that approval starts, and that review concludes in the terminal
//! `DISBURSED` when the ceilings the contract records still leave room to
//! disburse the attested value (growing the investment's recorded
//! `disbursedValue` by it) and in the terminal `REJECTED`, carrying the reasons,
//! when they do not (releasing the value the attestation claimed).
//!
//! An investment is a TERM of a private pricing contract, negotiated with
//! Amazon Web Services outside this API, so nothing in the emulator mints one:
//! each case puts the contract and its investment summary in state directly (the
//! same shared engine the router hands every handler) and then drives the API
//! against them.
//!
//! The walk is driven by the CLOCK the store is settled against rather than by
//! waiting for time to pass, so every case reaches the same verdict however fast
//! the host runs: the cases below hand the store the instant each step fell due
//! and read what that step left, and one case runs the whole lifecycle on the
//! real clock to show that nothing in the emulator waits to be asked.
//!
//! The rows differ along everything the rule generalises over: the form of the
//! attested value (an amount, quantities under each kind of multiplier the
//! model's `MultiplierType` declares), the currency the investment is
//! denominated in, how much the contract records as already disbursed against
//! it, which ceiling bounds it (its own restriction cap, the ceiling on its
//! summary, neither), and why a review cannot disburse it.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::INVESTMENT_ATTESTATION_STATUS_VALUES;
use service_com_amazonaws_billing_awsbilling::state::{
    contract_arn, ContractualInvestment, ContractualInvestmentAttestation,
    ContractualInvestmentSummary, ContractualInvestmentTerms, InvestmentDisbursementCeiling,
    InvestmentMultiplierTerm, MultiplierKind, OutcomeBasedTerms, PrivatePricingContract,
    ATTESTATION_REVIEW, ATTESTATION_STATUS_DISBURSED,
    ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL, ATTESTATION_STATUS_PENDING_REVIEW,
    ATTESTATION_STATUS_REJECTED, EXECUTIVE_APPROVAL, INVESTMENT_TYPE_OUTCOME_BASED,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// The contract every case attests an investment of.
const CONTRACT_ID: &str = "ppa-lifecycle-2026";

/// The contract id printed on that contract's document, which a submission
/// presents to confirm it has access to the contract.
const DOCUMENT_ID: &str = "CTR-4410883";

/// The investment summary the attested investments are under, and its name.
const SUMMARY_ID: &str = "summary-outcomes-2026";
const SUMMARY_NAME: &str = "2026 modernization outcomes";

/// The investment every case attests, and a sibling under the same summary for
/// the cases about the ceiling the contract records on the summary.
const INVESTMENT_ID: &str = "outcome-migration";
const SIBLING_INVESTMENT_ID: &str = "outcome-training";

/// The one account the contract makes eligible to receive an investment, so a
/// submission that names no distribution has a single place for the value to
/// go.
const INVESTMENT_ACCOUNT: &str = "111122223333";

/// One router over ONE shared engine — what `core/router` builds in
/// production, so every call in a case observes the same state.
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

/// A contract of the caller's own account with one eligible investment account.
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
        legal_entities: Vec::new(),
    }
}

/// An outcome-based investment with the terms the case needs.
fn outcome_investment(
    investment_id: &str,
    currency_code: &str,
    multipliers: Vec<InvestmentMultiplierTerm>,
    restriction_caps_minor: Vec<i64>,
    disbursed_value_minor: i64,
) -> ContractualInvestment {
    let (window_start, window_end) = open_window();
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: currency_code.to_string(),
        terms: ContractualInvestmentTerms::OutcomeBased(OutcomeBasedTerms {
            outcome_description: format!("complete the {investment_id} outcome"),
            attestation_window_start: window_start,
            attestation_window_end: window_end,
            multipliers,
            restriction_caps_minor,
            disbursed_value_minor,
        }),
    }
}

/// A multiplier of `value_minor` hundredths for the attestation input unit
/// `unit`.
fn multiplier(unit: &str, kind: MultiplierKind, value_minor: i64) -> InvestmentMultiplierTerm {
    InvestmentMultiplierTerm {
        attestation_input_unit: unit.to_string(),
        kind,
        value_minor,
    }
}

/// Record the investment summary that holds `investments` under the contract,
/// replacing the one the store already holds for it: the terms of a contract are
/// negotiated outside this API, so a term that changes while an attestation is
/// pending changes the same way it was recorded in the first place.
fn record_summary(
    engine: &Arc<engine::InMemoryEngine>,
    investments: Vec<ContractualInvestment>,
    ceiling: Option<(&str, i64)>,
) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_contractual_investment_summary(ContractualInvestmentSummary {
            contract_arn: contract_arn(CONTRACT_ID),
            investment_summary_id: SUMMARY_ID.to_string(),
            investment_name: SUMMARY_NAME.to_string(),
            investment_type: INVESTMENT_TYPE_OUTCOME_BASED.to_string(),
            max_allowed_disbursement: ceiling.map(|(currency_code, value_minor)| {
                InvestmentDisbursementCeiling {
                    currency_code: currency_code.to_string(),
                    value_minor,
                }
            }),
            investments,
        }),
        "the store must take the investment summary of the contract"
    );
}

/// Record the contract and the investment summary that holds `investments`.
fn seed(
    engine: &Arc<engine::InMemoryEngine>,
    investments: Vec<ContractualInvestment>,
    ceiling: Option<(&str, i64)>,
) -> String {
    let contract = recorded_contract();
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_private_pricing_contract(contract.clone()),
        "the store must take the contract {:?}",
        contract.arn
    );
    drop(state);
    record_summary(engine, investments, ceiling);
    contract.arn
}

/// Settle everything this store's attestations are owed by `at`.
///
/// The clock is DRIVEN rather than waited for: the instant a lifecycle step fell
/// due is handed to the store, so the case reads what that step left without
/// depending on how fast the host runs. The emulator settles the same way for
/// every request it serves, at the instant the request arrives.
fn settle_at(engine: &Arc<engine::InMemoryEngine>, at: SystemTime) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    state.lock().settle_due_attestations(at);
}

/// The attestation `attestation_id` as the store holds it.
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

/// The executive approver every submission names.
fn approver() -> Value {
    json!({
        "name": "Dana Reyes",
        "title": "Chief Financial Officer",
        "email": "dana.reyes@example.com",
    })
}

/// A submission of the investment `investment_id`, attesting `value`.
fn submission(investment_id: &str, value: Value) -> Value {
    json!({
        "contractArn": contract_arn(CONTRACT_ID),
        "contractDocumentId": DOCUMENT_ID,
        "investmentSummaryId": SUMMARY_ID,
        "investmentId": investment_id,
        "approverDetails": approver(),
        "attestationDetails": { "attestationValue": value },
    })
}

/// The attested value form of a monetary amount: the modeled
/// `AttestationValue$attestationAmount`, valid for an investment with no
/// multiplier.
fn attested_amount(currency_code: &str, currency_amount: &str) -> Value {
    json!({
        "attestationAmount": {
            "currencyCode": currency_code,
            "currencyAmount": currency_amount,
        }
    })
}

/// The attested value form of quantities: the modeled
/// `AttestationValue$attestationQuantities`, which the investment's own
/// multipliers work out to a value.
fn attested_quantities(unit: &str, volume: &str) -> Value {
    json!({
        "attestationQuantities": [
            { "attestationUnit": unit, "attestationVolume": volume }
        ]
    })
}

/// The `attestationId` a successful submission reported, asserting the call
/// succeeded.
async fn submitted(router: &MultiServiceRouter, case: &str, request: &Value) -> String {
    let (status, body) = call(router, "CreateContractualInvestmentAttestation", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    body["attestationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an attestationId, got {body}"))
        .to_string()
}

/// The attestation `attestation_id` as `ListContractualInvestmentAttestations`
/// reports it, or `Value::Null` when the read reports it not at all.
async fn reported(router: &MultiServiceRouter, case: &str, attestation_id: &str) -> Value {
    let (status, body) = call(
        router,
        "ListContractualInvestmentAttestations",
        &json!({ "contractArn": contract_arn(CONTRACT_ID) }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the attestations to be readable, got {status} {body}"
    );
    body["items"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .find(|item| item["attestationId"].as_str() == Some(attestation_id))
        .cloned()
        .unwrap_or(Value::Null)
}

/// The `disbursedValue` `ListContractualInvestments` reports for the investment
/// `investment_id`: its currency code and its decimal string.
async fn reported_disbursed_value(
    router: &MultiServiceRouter,
    case: &str,
    investment_id: &str,
) -> (String, String) {
    let (status, body) = call(
        router,
        "ListContractualInvestments",
        &json!({
            "contractArn": contract_arn(CONTRACT_ID),
            "investmentSummaryId": SUMMARY_ID,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the investments to be readable, got {status} {body}"
    );
    let member = body["items"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|item| item["outcomeBasedInvestment"].clone())
        .find(|member| member["investmentId"].as_str() == Some(investment_id))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the investment {investment_id:?} to be reported")
        });
    (
        member["disbursedValue"]["currencyCode"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        member["disbursedValue"]["currencyAmount"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    )
}

/// One row of the lifecycle table: the investment the contract records, what a
/// submission attests against it, and the value its terms work that out to.
struct Walk {
    case: &'static str,
    investment: ContractualInvestment,
    ceiling: Option<(&'static str, i64)>,
    value: Value,
    /// The decimal string the investment's recorded disbursed value must carry
    /// once the attestation has been disbursed, in the investment's currency.
    disbursed_after: &'static str,
}

#[tokio::test]
async fn a_submitted_attestation_runs_its_lifecycle_to_a_disbursement_on_the_clock() {
    // The rows span the forms an attested value takes and the ceilings it is
    // weighed against: an amount with no cap at all, quantities under each kind
    // of multiplier the model's `MultiplierType` declares, an investment with
    // value already disbursed against it, a cap the value fills exactly, a
    // summary ceiling, and a currency other than the first row's.
    let rows = vec![
        Walk {
            case: "an amount attested against an uncapped investment",
            investment: outcome_investment(INVESTMENT_ID, "USD", Vec::new(), Vec::new(), 0),
            ceiling: None,
            value: attested_amount("USD", "2500.00"),
            disbursed_after: "2500.00",
        },
        Walk {
            case: "quantities a per-unit multiplier works out, filling the cap exactly",
            investment: outcome_investment(
                INVESTMENT_ID,
                "USD",
                vec![multiplier(
                    "workloads migrated",
                    MultiplierKind::CurrencyAmountPerUnit,
                    50_000,
                )],
                vec![150_000],
                0,
            ),
            ceiling: None,
            value: attested_quantities("workloads migrated", "3.00"),
            disbursed_after: "1500.00",
        },
        Walk {
            case: "a percentage multiplier, against an investment with value already disbursed",
            investment: outcome_investment(
                INVESTMENT_ID,
                "USD",
                vec![multiplier("eligible spend", MultiplierKind::Percentage, 1_200)],
                vec![1_000_000],
                300_000,
            ),
            ceiling: Some(("USD", 2_000_000)),
            value: attested_quantities("eligible spend", "1000.00"),
            disbursed_after: "3120.00",
        },
        Walk {
            case: "an investment denominated in another currency, under a summary ceiling",
            investment: outcome_investment(INVESTMENT_ID, "EUR", Vec::new(), Vec::new(), 40_000),
            ceiling: Some(("EUR", 1_000_000)),
            value: attested_amount("EUR", "750.50"),
            disbursed_after: "1150.50",
        },
    ];

    for Walk {
        case,
        investment,
        ceiling,
        value,
        disbursed_after,
    } in rows
    {
        let (router, engine) = emulator();
        let currency_code = investment.currency_code.clone();
        seed(&engine, vec![investment], ceiling);
        let attestation_id = submitted(&router, case, &submission(INVESTMENT_ID, value)).await;

        // What the submission leaves: the attestation waits for the executive's
        // click-to-accept, and the instant that approval falls due is on the
        // record, so nothing waits for the clock to pass.
        let submitted_record = held(&engine, &attestation_id);
        let approval_due = submitted_record.attested_at + EXECUTIVE_APPROVAL;
        assert_eq!(
            (
                submitted_record.status.as_str(),
                submitted_record.updated_at,
                submitted_record.lifecycle_due_at,
            ),
            (
                ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
                submitted_record.attested_at,
                Some(approval_due),
            ),
            "case {case:?}: expected a submission to start the lifecycle at the approval it asks \
             for, got {submitted_record:?}"
        );

        // A step that has NOT fallen due moves nothing, however often the store
        // is read.
        settle_at(&engine, approval_due - Duration::from_millis(1));
        let waiting = held(&engine, &attestation_id);
        assert_eq!(
            waiting.status, submitted_record.status,
            "case {case:?}: expected the attestation to still wait for an approval that is not \
             due, got {waiting:?}"
        );

        settle_at(&engine, approval_due);
        let reviewing = held(&engine, &attestation_id);
        assert_eq!(
            (
                reviewing.status.as_str(),
                reviewing.updated_at,
                reviewing.lifecycle_due_at,
                reviewing.rejection_reasons.as_slice(),
            ),
            (
                ATTESTATION_STATUS_PENDING_REVIEW,
                approval_due,
                Some(approval_due + ATTESTATION_REVIEW),
                [].as_slice(),
            ),
            "case {case:?}: expected the approval to start the review, dated when it fell due, \
             got {reviewing:?}"
        );
        assert!(
            reviewing.is_cancellable() && !reviewing.is_terminal(),
            "case {case:?}: an attestation under review is still pending, got {reviewing:?}"
        );
        // Convergent: settling again at the same instant owes nothing further.
        settle_at(&engine, approval_due);
        assert_eq!(
            held(&engine, &attestation_id),
            reviewing,
            "case {case:?}: expected a second settling at the same instant to move nothing"
        );

        let review_due = approval_due + ATTESTATION_REVIEW;
        settle_at(&engine, review_due);
        let disbursed = held(&engine, &attestation_id);
        assert_eq!(
            (
                disbursed.status.as_str(),
                disbursed.updated_at,
                disbursed.lifecycle_due_at,
                disbursed.rejection_reasons.as_slice(),
            ),
            (
                ATTESTATION_STATUS_DISBURSED,
                review_due,
                None,
                [].as_slice(),
            ),
            "case {case:?}: expected the review to disburse the attestation, dated when it \
             concluded, got {disbursed:?}"
        );
        assert!(
            disbursed.is_terminal() && !disbursed.is_cancellable(),
            "case {case:?}: a disbursed attestation is terminal and cannot be cancelled, \
             got {disbursed:?}"
        );
        for status in [
            submitted_record.status.as_str(),
            reviewing.status.as_str(),
            disbursed.status.as_str(),
        ] {
            assert!(
                INVESTMENT_ATTESTATION_STATUS_VALUES.contains(&status),
                "case {case:?}: every status the lifecycle walks must be one the model declares, \
                 got {status:?}"
            );
        }

        // What the wire reports of the concluded lifecycle, and what it did to
        // the investment: "the total value already disbursed against the
        // investment" grew by the attested value.
        let item = reported(&router, case, &attestation_id).await;
        assert_eq!(
            (
                item["attestationStatus"].as_str(),
                item["isCancellable"].as_bool(),
                item.get("rejectionReasons").cloned(),
            ),
            (Some(ATTESTATION_STATUS_DISBURSED), Some(false), None),
            "case {case:?}: expected the read to report the terminal status and no rejection \
             reasons, got {item}"
        );
        assert_eq!(
            reported_disbursed_value(&router, case, INVESTMENT_ID).await,
            (currency_code.clone(), disbursed_after.to_string()),
            "case {case:?}: expected the disbursement to grow the investment's disbursed value"
        );
    }
}

/// The investments an investment summary holds and the ceiling the contract
/// records on it: what a case records before a submission and after it.
type RecordedSummary = (Vec<ContractualInvestment>, Option<(&'static str, i64)>);

/// One rejection row: how the contract's recorded terms changed while the
/// attestation was pending, and the reason the review must then record.
struct Rejection {
    case: &'static str,
    /// The investments and ceiling the summary holds when the attestation is
    /// submitted.
    before: fn() -> RecordedSummary,
    /// The investments and ceiling it holds by the time the review concludes.
    after: fn() -> RecordedSummary,
    reason: &'static str,
    /// The decimal string the attested investment's disbursed value must still
    /// carry: a rejected attestation disburses nothing.
    disbursed_after: &'static str,
}

#[tokio::test]
async fn a_review_rejects_an_attestation_the_contracts_ceilings_leave_no_room_for() {
    // One row per ceiling an attested value is weighed against: the restriction
    // cap on the investment itself, and the ceiling the contract records on the
    // investment summary, "inclusive of all outcomes combined under the
    // summary".
    let rows = vec![
        Rejection {
            case: "an investment whose recorded disbursed value grew past the room left",
            before: || {
                (
                    vec![outcome_investment(
                        INVESTMENT_ID,
                        "USD",
                        Vec::new(),
                        vec![250_000],
                        0,
                    )],
                    None,
                )
            },
            after: || {
                (
                    vec![outcome_investment(
                        INVESTMENT_ID,
                        "USD",
                        Vec::new(),
                        vec![250_000],
                        50_000,
                    )],
                    None,
                )
            },
            reason: "The attested value of USD 2500.00 exceeds the USD 2000.00 still available \
                     under the USD 2500.00 cap on investment outcome-migration for this \
                     attestation window.",
            disbursed_after: "500.00",
        },
        Rejection {
            case: "a sibling outcome of the same summary that consumed the summary's ceiling",
            before: || {
                (
                    vec![
                        outcome_investment(INVESTMENT_ID, "USD", Vec::new(), Vec::new(), 0),
                        outcome_investment(
                            SIBLING_INVESTMENT_ID,
                            "USD",
                            Vec::new(),
                            Vec::new(),
                            0,
                        ),
                    ],
                    Some(("USD", 300_000)),
                )
            },
            after: || {
                (
                    vec![
                        outcome_investment(INVESTMENT_ID, "USD", Vec::new(), Vec::new(), 0),
                        outcome_investment(
                            SIBLING_INVESTMENT_ID,
                            "USD",
                            Vec::new(),
                            Vec::new(),
                            100_000,
                        ),
                    ],
                    Some(("USD", 300_000)),
                )
            },
            reason: "The attested value of USD 2500.00 exceeds the USD 2000.00 still available \
                     under the USD 3000.00 cap on investment summary summary-outcomes-2026.",
            disbursed_after: "0.00",
        },
    ];

    for Rejection {
        case,
        before,
        after,
        reason,
        disbursed_after,
    } in rows
    {
        let (router, engine) = emulator();
        let (investments, ceiling) = before();
        seed(&engine, investments, ceiling);
        let attestation_id = submitted(
            &router,
            case,
            &submission(INVESTMENT_ID, attested_amount("USD", "2500.00")),
        )
        .await;

        // The terms change while the attestation is pending, exactly as they
        // were recorded in the first place — negotiated outside this API.
        let (investments, ceiling) = after();
        record_summary(&engine, investments, ceiling);

        let record = held(&engine, &attestation_id);
        let review_due = record.attested_at + EXECUTIVE_APPROVAL + ATTESTATION_REVIEW;
        settle_at(&engine, review_due);
        let rejected = held(&engine, &attestation_id);
        assert_eq!(
            (
                rejected.status.as_str(),
                rejected.updated_at,
                rejected.lifecycle_due_at,
                rejected.rejection_reasons.as_slice(),
            ),
            (
                ATTESTATION_STATUS_REJECTED,
                review_due,
                None,
                [reason.to_string()].as_slice(),
            ),
            "case {case:?}: expected the review to reject the attestation naming the ceiling it \
             exceeds, got {rejected:?}"
        );
        assert!(
            rejected.is_terminal() && !rejected.claims_value() && !rejected.is_cancellable(),
            "case {case:?}: a rejected attestation is terminal, cancels nothing and claims \
             nothing, got {rejected:?}"
        );

        let item = reported(&router, case, &attestation_id).await;
        assert_eq!(
            (
                item["attestationStatus"].as_str(),
                item["isCancellable"].as_bool(),
                item["rejectionReasons"].as_array().cloned(),
            ),
            (
                Some(ATTESTATION_STATUS_REJECTED),
                Some(false),
                Some(vec![json!(reason)]),
            ),
            "case {case:?}: expected the read to report the reasons, which the model reports only \
             for a rejected attestation, got {item}"
        );
        assert_eq!(
            reported_disbursed_value(&router, case, INVESTMENT_ID).await,
            ("USD".to_string(), disbursed_after.to_string()),
            "case {case:?}: a rejected attestation disburses nothing, so the investment's \
             disbursed value is the one the contract records"
        );
    }
}

#[tokio::test]
async fn a_review_rejects_an_attestation_whose_investment_the_contract_no_longer_records() {
    let (router, engine) = emulator();
    seed(
        &engine,
        vec![outcome_investment(
            INVESTMENT_ID,
            "USD",
            Vec::new(),
            Vec::new(),
            0,
        )],
        None,
    );
    let case = "an investment the contract no longer records";
    let attestation_id = submitted(
        &router,
        case,
        &submission(INVESTMENT_ID, attested_amount("USD", "2500.00")),
    )
    .await;

    // The summary is re-recorded without the attested investment, so there is
    // no term left to disburse the attestation under.
    record_summary(
        &engine,
        vec![outcome_investment(
            SIBLING_INVESTMENT_ID,
            "USD",
            Vec::new(),
            Vec::new(),
            0,
        )],
        None,
    );

    let record = held(&engine, &attestation_id);
    settle_at(
        &engine,
        record.attested_at + EXECUTIVE_APPROVAL + ATTESTATION_REVIEW,
    );
    let rejected = held(&engine, &attestation_id);
    assert_eq!(
        (
            rejected.status.as_str(),
            rejected.rejection_reasons.as_slice(),
        ),
        (
            ATTESTATION_STATUS_REJECTED,
            ["The investment the attestation was submitted against is no longer recorded on the \
              contract."
                .to_string()]
            .as_slice(),
        ),
        "case {case:?}: expected the review to reject what it cannot disburse, got {rejected:?}"
    );
    // The read reports an attestation only while the contract still records the
    // investment it names, which carries the name and the outcome description
    // the modeled `InvestmentAttestation` requires.
    assert_eq!(
        reported(&router, case, &attestation_id).await,
        Value::Null,
        "case {case:?}: expected the read to report no attestation of a withdrawn investment"
    );
}

#[tokio::test]
async fn a_rejected_attestation_releases_the_value_it_claimed_against_the_investments_cap() {
    let (router, engine) = emulator();
    // The investment's restrictions cap what can be disbursed for it at the
    // value of one attestation, so a second submission fits only once the first
    // one's claim is released.
    seed(
        &engine,
        vec![outcome_investment(
            INVESTMENT_ID,
            "USD",
            Vec::new(),
            vec![250_000],
            0,
        )],
        None,
    );
    let case = "a capped investment whose first attestation the review rejected";
    let attestation_id = submitted(
        &router,
        case,
        &submission(INVESTMENT_ID, attested_amount("USD", "2500.00")),
    )
    .await;

    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &submission(INVESTMENT_ID, attested_amount("USD", "2000.00")),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "ConflictException"),
        "case {case:?}: the whole cap is claimed while the first attestation is pending, \
         got {status} {body}"
    );

    // 500.00 is recorded as disbursed against the investment while the
    // attestation is pending, so the review cannot disburse the 2500.00 it
    // attested and rejects it instead.
    record_summary(
        &engine,
        vec![outcome_investment(
            INVESTMENT_ID,
            "USD",
            Vec::new(),
            vec![250_000],
            50_000,
        )],
        None,
    );
    let record = held(&engine, &attestation_id);
    settle_at(
        &engine,
        record.attested_at + EXECUTIVE_APPROVAL + ATTESTATION_REVIEW,
    );

    let second_id = submitted(
        &router,
        case,
        &submission(INVESTMENT_ID, attested_amount("USD", "2000.00")),
    )
    .await;
    assert_ne!(
        second_id, attestation_id,
        "case {case:?}: expected a second attestation rather than the rejected one"
    );
    assert_eq!(
        held(&engine, &second_id).status,
        ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
        "case {case:?}: expected the second submission to start its own lifecycle"
    );
}

#[tokio::test]
async fn a_disbursement_keeps_claiming_the_cap_as_the_investments_disbursed_value() {
    let (router, engine) = emulator();
    // A cap of 2500.00 with nothing disbursed against it yet.
    seed(
        &engine,
        vec![outcome_investment(
            INVESTMENT_ID,
            "USD",
            Vec::new(),
            vec![250_000],
            0,
        )],
        None,
    );
    let case = "a capped investment whose first attestation was disbursed";
    let attestation_id = submitted(
        &router,
        case,
        &submission(INVESTMENT_ID, attested_amount("USD", "1500.00")),
    )
    .await;
    let record = held(&engine, &attestation_id);
    settle_at(
        &engine,
        record.attested_at + EXECUTIVE_APPROVAL + ATTESTATION_REVIEW,
    );
    assert_eq!(
        held(&engine, &attestation_id).status,
        ATTESTATION_STATUS_DISBURSED,
        "case {case:?}: expected the review to disburse the attestation"
    );
    assert_eq!(
        reported_disbursed_value(&router, case, INVESTMENT_ID).await,
        ("USD".to_string(), "1500.00".to_string()),
        "case {case:?}: expected the disbursement to be recorded against the investment"
    );

    // A disbursement neither frees the cap nor is counted twice: what is left
    // under the 2500.00 cap is the 1000.00 the disbursement did not take.
    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &submission(INVESTMENT_ID, attested_amount("USD", "1500.00")),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "ConflictException"),
        "case {case:?}: a value past what the disbursement left under the cap is refused, \
         got {status} {body}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(
            "The attested value of USD 1500.00 exceeds the USD 1000.00 still available under the \
             USD 2500.00 cap on investment outcome-migration for this attestation window."
        ),
        "case {case:?}: expected the refusal to state the room the disbursement left, got {body}"
    );
    submitted(
        &router,
        case,
        &submission(INVESTMENT_ID, attested_amount("USD", "1000.00")),
    )
    .await;
}

#[tokio::test]
async fn the_lifecycle_runs_without_anything_asking_it_to() {
    let (router, engine) = emulator();
    seed(
        &engine,
        vec![outcome_investment(
            INVESTMENT_ID,
            "USD",
            Vec::new(),
            Vec::new(),
            100_000,
        )],
        None,
    );
    let case = "an attestation nobody drives";
    let attestation_id = submitted(
        &router,
        case,
        &submission(INVESTMENT_ID, attested_amount("USD", "250.00")),
    )
    .await;

    // The CONDITION is waited for rather than a fixed time: the deadline is far
    // longer than the spans the lifecycle takes, so a loaded or a fast host
    // reaches the same verdict. Nothing in the case settles the store — every
    // step it observes is one the emulator owed the attestation itself.
    let deadline = SystemTime::now() + Duration::from_secs(120);
    let mut observed: Vec<String> = Vec::new();
    loop {
        let item = reported(&router, case, &attestation_id).await;
        let status = item["attestationStatus"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a reported status, got {item}"))
            .to_string();
        if observed.last() != Some(&status) {
            observed.push(status.clone());
        }
        if status == ATTESTATION_STATUS_DISBURSED {
            break;
        }
        assert!(
            SystemTime::now() < deadline,
            "case {case:?}: expected the lifecycle to reach {ATTESTATION_STATUS_DISBURSED:?} on \
             its own, observed {observed:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // The statuses it walked, in the order the modeled lifecycle puts them in:
    // every one observed is a step of it, none repeats after the next, and the
    // walk ends in the terminal disbursement. An intermediate step a slow host
    // did not catch sight of is not asserted into existence.
    let lifecycle = [
        ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
        ATTESTATION_STATUS_PENDING_REVIEW,
        ATTESTATION_STATUS_DISBURSED,
    ];
    let mut walked: Vec<usize> = Vec::new();
    for status in &observed {
        let step = lifecycle.iter().position(|step| step == status);
        walked.push(step.unwrap_or_else(|| {
            panic!("case {case:?}: {status:?} is no step of the lifecycle, observed {observed:?}")
        }));
    }
    assert!(
        walked.windows(2).all(|pair| pair[0] < pair[1]),
        "case {case:?}: expected the lifecycle to advance in the modelled order, \
         observed {observed:?}"
    );
    assert_eq!(
        observed.first().map(String::as_str),
        Some(ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL),
        "case {case:?}: expected the submission to be read back pending its approval, \
         observed {observed:?}"
    );
    assert_eq!(
        reported_disbursed_value(&router, case, INVESTMENT_ID).await,
        ("USD".to_string(), "1250.00".to_string()),
        "case {case:?}: expected the disbursement to grow the value recorded against the \
         investment"
    );
}
