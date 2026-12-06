// SPDX-License-Identifier: CC0-1.0

//! `ListContractualInvestmentAttestations`, end to end over the awsJson1_0
//! wire.
//!
//! Every assertion here is about ONE rule: the read reports the attestations
//! PERSISTED under the contract the request names — narrowed to one investment
//! summary when the request names one, over every summary of the contract when
//! it does not — each one carrying the record's own facts (status, submission
//! and update instants, attested value, distribution, rejection reasons) beside
//! the two the contract's recorded investment terms carry about what was
//! attested (the summary's name, the attested outcome's description), in a
//! stable order a `nextToken` resumes, and refusing an identifier that resolves
//! to nothing.
//!
//! A contract and its investment terms are negotiated with Amazon Web Services
//! outside this API, so nothing in the emulator mints one and the store is
//! empty on a fresh emulator: the tables below put the contract, its investment
//! summaries and the attestations in state directly (the same shared engine the
//! router hands every handler) and then drive the API against them. One case
//! drives the whole round trip instead — a submission through
//! `CreateContractualInvestmentAttestation` read back through this operation.
//!
//! The rows differ along everything the rule generalises over: the status of
//! the attestation (each value the model's `InvestmentAttestationStatus` enum
//! declares), whether a disbursement date was submitted with it, how many
//! accounts the value is distributed across, whether it was rejected and with
//! how many reasons, which summary it is under, whether the request narrows to
//! a summary, the page size the walk takes, and which identifier does not
//! resolve.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::INVESTMENT_ATTESTATION_STATUS_VALUES;
use service_com_amazonaws_billing_awsbilling::state::{
    amount as amount_text, contract_arn, AttestationApprover, AttestedDistribution,
    ContractualInvestment, ContractualInvestmentAttestation, ContractualInvestmentSummary,
    ContractualInvestmentTerms, MilestoneBasedTerms, OutcomeBasedTerms, PrivatePricingContract,
    ARN_NOT_FOUND_MESSAGE, ATTESTATION_STATUS_CANCELLED, ATTESTATION_STATUS_DISBURSED,
    ATTESTATION_STATUS_PENDING_CANCELLATION, ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
    ATTESTATION_STATUS_PENDING_REVIEW, ATTESTATION_STATUS_REJECTED, CONTRACT_RESOURCE_TYPE,
    INVESTMENT_SUMMARY_RESOURCE_TYPE, INVESTMENT_TYPE_OUTCOME_BASED,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// The contract whose attestations every case reads.
const CONTRACT_ID: &str = "ppa-attestations-2026";

/// The contract id printed on that contract's document, which a submission
/// presents to confirm it has access to the contract.
const DOCUMENT_ID: &str = "CTR-5540311";

/// The two investment summaries the contract records, and the names it records
/// them under — the `investmentName` an attestation of one of their investments
/// reports.
const SUMMARY_A: &str = "summary-outcomes-a";
const SUMMARY_A_NAME: &str = "2026 modernization outcomes";
const SUMMARY_B: &str = "summary-outcomes-b";
const SUMMARY_B_NAME: &str = "2026 analytics outcomes";

/// A summary id the contract records nothing under.
const ABSENT_SUMMARY: &str = "summary-never-recorded";

/// The accounts the contract makes eligible to receive an investment.
const INVESTMENT_ACCOUNT: &str = "111122223333";
const SECOND_INVESTMENT_ACCOUNT: &str = "444455556666";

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

/// One `ListContractualInvestmentAttestations` call.
async fn list(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "ListContractualInvestmentAttestations", request).await
}

/// One `ListContractualInvestmentAttestations` call that must succeed, with its
/// decoded body.
async fn listed(router: &MultiServiceRouter, case: &str, request: &Value) -> Value {
    let (status, body) = list(router, request).await;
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

/// A contract of the caller's own account, eligible to invest in both accounts
/// above and carrying no restriction.
fn recorded_contract(contract_id: &str) -> PrivatePricingContract {
    PrivatePricingContract {
        arn: contract_arn(contract_id),
        term_start: at_secs(1_735_689_600),
        term_end: at_secs(1_798_761_600),
        contract_type: Some("Cross-Service".to_string()),
        associated: true,
        last_associated_at: Some(at_secs(1_735_689_600)),
        contract_document_id: DOCUMENT_ID.to_string(),
        investment_accounts: vec![
            INVESTMENT_ACCOUNT.to_string(),
            SECOND_INVESTMENT_ACCOUNT.to_string(),
        ],
        contract_restrictions: Vec::new(),
        // The legal entities on the contract document, which an attestation
        // listing reports nothing of.
        legal_entities: Vec::new(),
    }
}

/// An outcome-based investment: the kind an attestation claims, whose recorded
/// terms carry the outcome description this read reports.
fn outcome_investment(investment_id: &str) -> ContractualInvestment {
    let window = open_window();
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: "USD".to_string(),
        terms: ContractualInvestmentTerms::OutcomeBased(OutcomeBasedTerms {
            outcome_description: format!("complete the {investment_id} outcome"),
            attestation_window_start: window.0,
            attestation_window_end: window.1,
            multipliers: Vec::new(),
            restriction_caps_minor: Vec::new(),
            disbursed_value_minor: 0,
        }),
    }
}

/// A milestone-based investment: one Amazon Web Services disburses on the
/// contract's schedule, so no attestation of this contract is against it.
fn milestone_investment(investment_id: &str) -> ContractualInvestment {
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: "USD".to_string(),
        terms: ContractualInvestmentTerms::MilestoneBased(MilestoneBasedTerms {
            investment_value_minor: 500_000,
            disbursed_at: at_secs(1_767_225_600),
        }),
    }
}

/// Record a contract and the investment summaries it awards investments under.
fn seed_contract(
    engine: &Arc<engine::InMemoryEngine>,
    contract: &PrivatePricingContract,
    summaries: Vec<(&str, &str, Vec<ContractualInvestment>)>,
) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_private_pricing_contract(contract.clone()),
        "the store must take the contract {:?}",
        contract.arn
    );
    for (summary_id, investment_name, investments) in summaries {
        assert!(
            state.record_contractual_investment_summary(ContractualInvestmentSummary {
                contract_arn: contract.arn.clone(),
                investment_summary_id: summary_id.to_string(),
                investment_name: investment_name.to_string(),
                // Attestations are submitted against outcome-based
                // investments, so that is the type the contract records for
                // these summaries. No assertion here is about a summary's own
                // type; its own read covers that.
                investment_type: INVESTMENT_TYPE_OUTCOME_BASED.to_string(),
                max_allowed_disbursement: None,
                investments,
            }),
            "the store must take the investment summary {summary_id:?}"
        );
    }
}

/// One attestation as the store holds it: everything about it is a recorded
/// fact, so a read of it reports the record rather than anything of the request
/// that read it.
#[allow(clippy::too_many_arguments)]
fn recorded_attestation(
    attestation_id: &str,
    summary_id: &str,
    investment_id: &str,
    status: &str,
    attested_value_minor: i64,
    distributions: &[(&str, i64)],
    rejection_reasons: &[&str],
    investment_disbursed_at: Option<SystemTime>,
) -> ContractualInvestmentAttestation {
    ContractualInvestmentAttestation {
        attestation_id: attestation_id.to_string(),
        contract_arn: contract_arn(CONTRACT_ID),
        investment_summary_id: summary_id.to_string(),
        investment_id: investment_id.to_string(),
        attested_at: at_secs(1_767_225_600),
        updated_at: at_secs(1_767_312_000),
        status: status.to_string(),
        investment_disbursed_at,
        currency_code: "USD".to_string(),
        attested_value_minor,
        distributions: distributions
            .iter()
            .map(|(account_id, amount_minor)| AttestedDistribution {
                account_id: account_id.to_string(),
                amount_minor: *amount_minor,
            })
            .collect(),
        rejection_reasons: rejection_reasons
            .iter()
            .map(|reason| reason.to_string())
            .collect(),
        approver: AttestationApprover {
            name: "Dana Reyes".to_string(),
            title: "Chief Financial Officer".to_string(),
            email: "dana.reyes@example.com".to_string(),
        },
        additional_recipients: Vec::new(),
        client_token: None,
        // Nothing has asked for these records to be cancelled, so none carries
        // a reason or a cancellation on its way, and none was put there by a
        // submission, so the clock owes none of them a lifecycle step: each
        // carries the status its row states for as long as the case runs.
        cancellation_reason: None,
        cancellation_completes_at: None,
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

/// The attestations every case but the round-trip one reads: one row per status
/// the model declares, differing in how many accounts the value is distributed
/// across, whether a disbursement date was submitted, how many rejection
/// reasons are recorded, and which summary the attested investment is under.
fn seeded_attestations() -> Vec<ContractualInvestmentAttestation> {
    vec![
        recorded_attestation(
            "att-a1",
            SUMMARY_A,
            "outcome-alpha",
            ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
            250_000,
            &[(INVESTMENT_ACCOUNT, 250_000)],
            &[],
            None,
        ),
        recorded_attestation(
            "att-a2",
            SUMMARY_A,
            "outcome-beta",
            ATTESTATION_STATUS_PENDING_REVIEW,
            400_000,
            &[
                (INVESTMENT_ACCOUNT, 150_000),
                (SECOND_INVESTMENT_ACCOUNT, 250_000),
            ],
            &[],
            Some(at_secs(1_780_272_000)),
        ),
        recorded_attestation(
            "att-a3",
            SUMMARY_A,
            "outcome-alpha",
            ATTESTATION_STATUS_REJECTED,
            100_050,
            &[(INVESTMENT_ACCOUNT, 100_050)],
            &[
                "the outcome evidence was incomplete",
                "the attested quantity could not be verified",
            ],
            None,
        ),
        recorded_attestation(
            "att-b1",
            SUMMARY_B,
            "outcome-gamma",
            ATTESTATION_STATUS_DISBURSED,
            75_050,
            &[(SECOND_INVESTMENT_ACCOUNT, 75_050)],
            &[],
            Some(at_secs(1_775_001_600)),
        ),
        recorded_attestation(
            "att-b2",
            SUMMARY_B,
            "outcome-gamma",
            ATTESTATION_STATUS_CANCELLED,
            1_000,
            &[(SECOND_INVESTMENT_ACCOUNT, 1_000)],
            &[],
            None,
        ),
        recorded_attestation(
            "att-b3",
            SUMMARY_B,
            "outcome-gamma",
            ATTESTATION_STATUS_PENDING_CANCELLATION,
            2_500,
            &[(SECOND_INVESTMENT_ACCOUNT, 2_500)],
            &[],
            None,
        ),
    ]
}

/// The contract, its two summaries and the attestations above, in state.
fn seed_everything(engine: &Arc<engine::InMemoryEngine>) -> PrivatePricingContract {
    let contract = recorded_contract(CONTRACT_ID);
    seed_contract(
        engine,
        &contract,
        vec![
            (
                SUMMARY_A,
                SUMMARY_A_NAME,
                vec![
                    outcome_investment("outcome-alpha"),
                    outcome_investment("outcome-beta"),
                    milestone_investment("milestone-delta"),
                ],
            ),
            (
                SUMMARY_B,
                SUMMARY_B_NAME,
                vec![outcome_investment("outcome-gamma")],
            ),
        ],
    );
    seed_attestations(engine, seeded_attestations());
    contract
}

/// One row of the projection table: a stored attestation, and every fact the
/// read must report for it.
struct Expected {
    attestation_id: &'static str,
    summary_id: &'static str,
    summary_name: &'static str,
    investment_id: &'static str,
    status: &'static str,
    attested_value_minor: i64,
    distributions: Vec<(&'static str, i64)>,
    rejection_reasons: Vec<&'static str>,
    investment_disbursed_at: Option<f64>,
}

/// One row of the refusal table: a request naming something that resolves to
/// nothing, the status and error it is refused with, and — for a
/// `ResourceNotFoundException` — the resource type and sentence that error
/// reports.
struct Refusal {
    case: &'static str,
    request: Value,
    status: u16,
    error: &'static str,
    resource: Option<(&'static str, String)>,
}

/// The `attestationId`s a response reports, in the order it reported them.
fn reported_ids(body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            item["attestationId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The one item of `body` whose `attestationId` is `attestation_id`.
fn reported_item(body: &Value, attestation_id: &str) -> Value {
    body["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|item| item["attestationId"].as_str() == Some(attestation_id))
        .unwrap_or_else(|| panic!("expected an item for {attestation_id:?}, got {body}"))
}

/// A whole walk of `request`, page by page: every page's ids in order, and how
/// many pages it took. Bounded well above the seeded count, so a walk that
/// never ends fails instead of running forever.
async fn walk(router: &MultiServiceRouter, case: &str, request: &Value) -> (Vec<String>, usize) {
    let mut ids = Vec::new();
    let mut pages = 0;
    let mut next_token: Option<String> = None;
    loop {
        let mut page_request = request.clone();
        if let Some(token) = &next_token {
            page_request["nextToken"] = json!(token);
        }
        let body = listed(router, case, &page_request).await;
        pages += 1;
        ids.extend(reported_ids(&body));
        next_token = body["nextToken"].as_str().map(str::to_string);
        if next_token.is_none() {
            return (ids, pages);
        }
        assert!(
            pages <= 64,
            "case {case:?}: the walk of {request} did not end after {pages} pages, ids {ids:?}"
        );
    }
}

#[tokio::test]
async fn every_recorded_attestation_is_reported_with_the_contracts_recorded_investment_terms() {
    let (router, engine) = emulator();
    let contract = seed_everything(&engine);

    let case = "every attestation of the contract, with no page size";
    let body = listed(
        &router,
        case,
        &json!({ "contractArn": contract.arn.clone() }),
    )
    .await;
    assert_eq!(
        reported_ids(&body),
        vec!["att-a1", "att-a2", "att-a3", "att-b1", "att-b2", "att-b3"],
        "case {case:?}: expected every seeded attestation, got {body}"
    );
    assert!(
        body["nextToken"].is_null(),
        "case {case:?}: a page that reported every attestation ends the walk, got {body}"
    );

    let expected = vec![
        Expected {
            attestation_id: "att-a1",
            summary_id: SUMMARY_A,
            summary_name: SUMMARY_A_NAME,
            investment_id: "outcome-alpha",
            status: ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
            attested_value_minor: 250_000,
            distributions: vec![(INVESTMENT_ACCOUNT, 250_000)],
            rejection_reasons: vec![],
            investment_disbursed_at: None,
        },
        Expected {
            attestation_id: "att-a2",
            summary_id: SUMMARY_A,
            summary_name: SUMMARY_A_NAME,
            investment_id: "outcome-beta",
            status: ATTESTATION_STATUS_PENDING_REVIEW,
            attested_value_minor: 400_000,
            distributions: vec![
                (INVESTMENT_ACCOUNT, 150_000),
                (SECOND_INVESTMENT_ACCOUNT, 250_000),
            ],
            rejection_reasons: vec![],
            investment_disbursed_at: Some(1_780_272_000.0),
        },
        Expected {
            attestation_id: "att-a3",
            summary_id: SUMMARY_A,
            summary_name: SUMMARY_A_NAME,
            investment_id: "outcome-alpha",
            status: ATTESTATION_STATUS_REJECTED,
            attested_value_minor: 100_050,
            distributions: vec![(INVESTMENT_ACCOUNT, 100_050)],
            rejection_reasons: vec![
                "the outcome evidence was incomplete",
                "the attested quantity could not be verified",
            ],
            investment_disbursed_at: None,
        },
        Expected {
            attestation_id: "att-b1",
            summary_id: SUMMARY_B,
            summary_name: SUMMARY_B_NAME,
            investment_id: "outcome-gamma",
            status: ATTESTATION_STATUS_DISBURSED,
            attested_value_minor: 75_050,
            distributions: vec![(SECOND_INVESTMENT_ACCOUNT, 75_050)],
            rejection_reasons: vec![],
            investment_disbursed_at: Some(1_775_001_600.0),
        },
        Expected {
            attestation_id: "att-b2",
            summary_id: SUMMARY_B,
            summary_name: SUMMARY_B_NAME,
            investment_id: "outcome-gamma",
            status: ATTESTATION_STATUS_CANCELLED,
            attested_value_minor: 1_000,
            distributions: vec![(SECOND_INVESTMENT_ACCOUNT, 1_000)],
            rejection_reasons: vec![],
            investment_disbursed_at: None,
        },
        Expected {
            attestation_id: "att-b3",
            summary_id: SUMMARY_B,
            summary_name: SUMMARY_B_NAME,
            investment_id: "outcome-gamma",
            status: ATTESTATION_STATUS_PENDING_CANCELLATION,
            attested_value_minor: 2_500,
            distributions: vec![(SECOND_INVESTMENT_ACCOUNT, 2_500)],
            rejection_reasons: vec![],
            investment_disbursed_at: None,
        },
    ];

    for Expected {
        attestation_id,
        summary_id,
        summary_name,
        investment_id,
        status,
        attested_value_minor,
        distributions,
        rejection_reasons,
        investment_disbursed_at,
    } in expected
    {
        let case = format!("the recorded attestation {attestation_id:?}");
        let item = reported_item(&body, attestation_id);
        // The status values are the model's own enum
        // (`INVESTMENT_ATTESTATION_STATUS_VALUES`, from
        // `smithy_query(query="shape",shape="InvestmentAttestationStatus")`).
        assert!(
            INVESTMENT_ATTESTATION_STATUS_VALUES.contains(&status),
            "case {case:?}: {status:?} is no modelled InvestmentAttestationStatus"
        );
        assert_eq!(
            item["investmentSummaryId"].as_str(),
            Some(summary_id),
            "case {case:?}: expected the summary {summary_id:?}, got {item}"
        );
        assert_eq!(
            item["investmentName"].as_str(),
            Some(summary_name),
            "case {case:?}: investmentName is the recorded summary's name \
             {summary_name:?}, got {item}"
        );
        assert_eq!(
            item["investmentId"].as_str(),
            Some(investment_id),
            "case {case:?}: expected the investment {investment_id:?}, got {item}"
        );
        assert_eq!(
            item["outcomeDescription"].as_str(),
            Some(format!("complete the {investment_id} outcome").as_str()),
            "case {case:?}: outcomeDescription is the recorded outcome of \
             {investment_id:?}, got {item}"
        );
        assert_eq!(
            item["attestationStatus"].as_str(),
            Some(status),
            "case {case:?}: expected the recorded status {status:?}, got {item}"
        );
        assert_eq!(
            item["attestedAt"].as_f64(),
            Some(1_767_225_600.0),
            "case {case:?}: expected the recorded submission instant, got {item}"
        );
        assert_eq!(
            item["updatedAt"].as_f64(),
            Some(1_767_312_000.0),
            "case {case:?}: expected the recorded update instant, got {item}"
        );
        assert_eq!(
            item["investmentDisbursedAt"].as_f64(),
            investment_disbursed_at,
            "case {case:?}: expected the recorded disbursement date \
             {investment_disbursed_at:?}, got {item}"
        );
        assert_eq!(
            item["attestedValue"],
            json!({
                "currencyCode": "USD",
                "currencyAmount": amount_text(attested_value_minor),
            }),
            "case {case:?}: expected the recorded value of \
             {attested_value_minor} minor units, got {item}"
        );
        assert_eq!(
            item["investmentDistributions"],
            Value::Array(
                distributions
                    .iter()
                    .map(|(account_id, amount_minor)| json!({
                        "accountId": account_id,
                        "investmentAmount": {
                            "currencyCode": "USD",
                            "currencyAmount": amount_text(*amount_minor),
                        },
                    }))
                    .collect()
            ),
            "case {case:?}: expected the recorded distributions \
             {distributions:?}, got {item}"
        );
        // "The reasons the attestation was rejected. This value is present only
        // when attestationStatus is REJECTED."
        if rejection_reasons.is_empty() {
            assert!(
                item["rejectionReasons"].is_null(),
                "case {case:?}: an attestation nothing rejected carries no \
                 rejectionReasons, got {item}"
            );
        } else {
            assert_eq!(
                item["rejectionReasons"],
                json!(rejection_reasons),
                "case {case:?}: expected the recorded rejection reasons, got {item}"
            );
        }
        // "You can cancel an attestation only while it is still pending."
        let cancellable = matches!(
            status,
            ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL | ATTESTATION_STATUS_PENDING_REVIEW
        );
        assert_eq!(
            item["isCancellable"].as_bool(),
            Some(cancellable),
            "case {case:?}: a {status:?} attestation is cancellable: \
             {cancellable}, got {item}"
        );
    }
}

#[tokio::test]
async fn an_investment_summary_id_narrows_the_attestations_to_that_summarys() {
    let (router, engine) = emulator();
    let contract = seed_everything(&engine);

    // (what the request narrows to, the attestations it selects)
    let cases: Vec<(Option<&str>, Vec<&str>)> = vec![
        (
            None,
            vec!["att-a1", "att-a2", "att-a3", "att-b1", "att-b2", "att-b3"],
        ),
        (Some(SUMMARY_A), vec!["att-a1", "att-a2", "att-a3"]),
        (Some(SUMMARY_B), vec!["att-b1", "att-b2", "att-b3"]),
    ];

    for (investment_summary_id, expected) in cases {
        let case = format!("narrowed to the summary {investment_summary_id:?}");
        let mut request = json!({ "contractArn": contract.arn.clone() });
        if let Some(investment_summary_id) = investment_summary_id {
            request["investmentSummaryId"] = json!(investment_summary_id);
        }
        let body = listed(&router, &case, &request).await;
        assert_eq!(
            reported_ids(&body),
            expected,
            "case {case:?}: expected {expected:?}, got {body}"
        );
    }
}

#[tokio::test]
async fn a_walk_of_any_page_size_reports_each_attestation_exactly_once_in_one_order() {
    let (router, engine) = emulator();
    let contract = seed_everything(&engine);

    let case = "the whole walk in one page";
    let whole = reported_ids(
        &listed(
            &router,
            case,
            &json!({ "contractArn": contract.arn.clone(), "maxResults": 100 }),
        )
        .await,
    );
    assert_eq!(
        whole.len(),
        6,
        "case {case:?}: expected the six seeded attestations, got {whole:?}"
    );

    // (the page size the walk takes, how many pages that takes over six
    //  attestations)
    let cases: Vec<(Option<i64>, usize)> = vec![
        (Some(1), 6),
        (Some(2), 3),
        (Some(4), 2),
        (Some(6), 1),
        (Some(100), 1),
        (None, 1),
    ];

    for (max_results, expected_pages) in cases {
        let case = format!("a walk with maxResults {max_results:?}");
        let mut request = json!({ "contractArn": contract.arn.clone() });
        if let Some(max_results) = max_results {
            request["maxResults"] = json!(max_results);
        }
        let (ids, pages) = walk(&router, &case, &request).await;
        assert_eq!(
            ids, whole,
            "case {case:?}: a walk reports the same attestations in the same \
             order as one page, got {ids:?}"
        );
        assert_eq!(
            ids.iter().collect::<BTreeSet<&String>>().len(),
            ids.len(),
            "case {case:?}: no attestation is reported twice, got {ids:?}"
        );
        assert_eq!(
            pages, expected_pages,
            "case {case:?}: expected {expected_pages} pages, took {pages}"
        );
    }

    // A narrowed walk is its own sequence, resumable the same way.
    let case = "a walk of one summary, one attestation at a time";
    let (ids, pages) = walk(
        &router,
        case,
        &json!({
            "contractArn": contract.arn.clone(),
            "investmentSummaryId": SUMMARY_A,
            "maxResults": 1,
        }),
    )
    .await;
    assert_eq!(
        ids,
        vec!["att-a1", "att-a2", "att-a3"],
        "case {case:?}: expected that summary's attestations, got {ids:?}"
    );
    assert_eq!(
        pages, 3,
        "case {case:?}: expected three pages, took {pages}"
    );
}

#[tokio::test]
async fn a_pagination_token_is_refused_by_a_request_that_selects_other_attestations() {
    let (router, engine) = emulator();
    let contract = seed_everything(&engine);

    let case = "the first page of the whole contract";
    let body = listed(
        &router,
        case,
        &json!({ "contractArn": contract.arn.clone(), "maxResults": 1 }),
    )
    .await;
    let token = body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a nextToken, got {body}"))
        .to_string();
    assert!(
        token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-+=/_".contains(&byte))
            && !token.is_empty()
            && token.len() <= 4095,
        "case {case:?}: the modelled PageToken is 1..4095 of \
         ^[-a-zA-Z0-9+=/_]+$, got {token:?}"
    );

    // (what the token is offered to, the member the refusal blames)
    let second_contract = recorded_contract("ppa-attestations-other");
    seed_contract(
        &engine,
        &second_contract,
        vec![(SUMMARY_A, SUMMARY_A_NAME, vec![outcome_investment("outcome-alpha")])],
    );

    let cases: Vec<(&str, Value)> = vec![
        (
            "a token of the whole contract, offered to one narrowed to a summary",
            json!({
                "contractArn": contract.arn.clone(),
                "investmentSummaryId": SUMMARY_A,
                "nextToken": token.clone(),
            }),
        ),
        (
            "a token of one contract, offered to a read of another",
            json!({
                "contractArn": second_contract.arn.clone(),
                "nextToken": token.clone(),
            }),
        ),
        (
            "a token no read of this service minted",
            json!({
                "contractArn": contract.arn.clone(),
                "nextToken": "not-a-token-this-service-minted",
            }),
        ),
    ];

    for (case, request) in cases {
        let (status, body) = list(&router, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for {request}, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {body}"
        );
        assert_eq!(
            body["fieldList"][0]["name"].as_str(),
            Some("nextToken"),
            "case {case:?}: the refusal blames nextToken, got {body}"
        );
    }

    // The token the first page minted is still usable by the very request that
    // minted it, so the refusals above are about the SEQUENCE and not the token.
    let case = "the token offered to the request that minted it";
    let resumed = listed(
        &router,
        case,
        &json!({
            "contractArn": contract.arn.clone(),
            "maxResults": 1,
            "nextToken": token,
        }),
    )
    .await;
    assert_eq!(
        reported_ids(&resumed),
        vec!["att-a2"],
        "case {case:?}: expected the attestation after the first, got {resumed}"
    );
}

#[tokio::test]
async fn an_identifier_that_resolves_to_nothing_is_refused_rather_than_answered_with_a_page() {
    let (router, engine) = emulator();
    let contract = seed_everything(&engine);
    let absent_contract = contract_arn("ppa-never-recorded");
    let foreign_contract = "arn:aws:billing::111122223333:contract/ppa-another-account";

    let cases = vec![
        Refusal {
            case: "a contract ARN of another account",
            request: json!({ "contractArn": foreign_contract }),
            status: 403,
            error: "AccessDeniedException",
            resource: None,
        },
        Refusal {
            case: "a contract ARN of this account that no contract answers to",
            request: json!({ "contractArn": absent_contract.clone() }),
            status: 404,
            error: "ResourceNotFoundException",
            resource: Some((CONTRACT_RESOURCE_TYPE, ARN_NOT_FOUND_MESSAGE.to_string())),
        },
        Refusal {
            case: "an investment summary the contract records nothing under",
            request: json!({
                "contractArn": contract.arn.clone(),
                "investmentSummaryId": ABSENT_SUMMARY,
            }),
            status: 404,
            error: "ResourceNotFoundException",
            resource: Some((
                INVESTMENT_SUMMARY_RESOURCE_TYPE,
                "The specified investment summary in the request doesn't exist.".to_string(),
            )),
        },
    ];

    for Refusal {
        case,
        request,
        status: expected_status,
        error: expected_error,
        resource,
    } in cases
    {
        let (status, body) = list(&router, &request).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status} for {request}, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_error,
            "case {case:?}: expected a {expected_error}, got {body}"
        );
        if let Some((resource_type, message)) = resource {
            assert_eq!(
                body["resourceType"].as_str(),
                Some(resource_type),
                "case {case:?}: expected the resourceType {resource_type:?}, got {body}"
            );
            assert_eq!(
                body["message"].as_str(),
                Some(message.as_str()),
                "case {case:?}: expected the message {message:?}, got {body}"
            );
        }
    }

    // A recorded contract and summary nobody has attested an investment of is
    // the empty list the required `items` member still carries, not a refusal.
    let (router, engine) = emulator();
    let quiet = recorded_contract("ppa-attestations-quiet");
    seed_contract(
        &engine,
        &quiet,
        vec![(SUMMARY_A, SUMMARY_A_NAME, vec![outcome_investment("outcome-alpha")])],
    );
    let case = "a contract no investment of which has been attested";
    let body = listed(&router, case, &json!({ "contractArn": quiet.arn.clone() })).await;
    assert_eq!(
        body["items"],
        json!([]),
        "case {case:?}: expected an empty items list, got {body}"
    );
    assert!(
        body["nextToken"].is_null(),
        "case {case:?}: an empty page ends the walk, got {body}"
    );
}

#[tokio::test]
async fn a_submitted_attestation_is_read_back_by_this_operation_and_reading_changes_nothing() {
    let (router, engine) = emulator();
    let contract = recorded_contract("ppa-attestations-round-trip");
    seed_contract(
        &engine,
        &contract,
        vec![(
            SUMMARY_A,
            SUMMARY_A_NAME,
            // An investment with no multiplier is attested as a monetary amount
            // directly.
            vec![outcome_investment("outcome-roundtrip")],
        )],
    );

    let case = "an attestation submitted through the API";
    let (status, submitted) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &json!({
            "contractArn": contract.arn.clone(),
            "contractDocumentId": DOCUMENT_ID,
            "investmentSummaryId": SUMMARY_A,
            "investmentId": "outcome-roundtrip",
            "approverDetails": {
                "name": "Dana Reyes",
                "title": "Chief Financial Officer",
                "email": "dana.reyes@example.com",
            },
            "attestationDetails": {
                "attestationValue": {
                    "attestationAmount": { "currencyCode": "USD", "currencyAmount": "1250.75" },
                },
                "investmentDistributions": [{
                    "accountId": INVESTMENT_ACCOUNT,
                    "investmentAmount": { "currencyCode": "USD", "currencyAmount": "1250.75" },
                }],
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the submission, got {status} {submitted}"
    );
    let attestation_id = submitted["attestationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an attestationId, got {submitted}"))
        .to_string();

    let body = listed(
        &router,
        case,
        &json!({
            "contractArn": contract.arn.clone(),
            "investmentSummaryId": SUMMARY_A,
        }),
    )
    .await;
    assert_eq!(
        reported_ids(&body),
        vec![attestation_id.clone()],
        "case {case:?}: expected the submitted attestation, got {body}"
    );
    let item = reported_item(&body, &attestation_id);
    assert_eq!(
        item["attestationStatus"].as_str(),
        Some(ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL),
        "case {case:?}: a fresh submission waits for its executive approval, got {item}"
    );
    assert_eq!(
        item["isCancellable"].as_bool(),
        Some(true),
        "case {case:?}: an attestation still pending can be cancelled, got {item}"
    );
    assert_eq!(
        item["attestedValue"],
        json!({ "currencyCode": "USD", "currencyAmount": "1250.75" }),
        "case {case:?}: expected the submitted value, got {item}"
    );
    assert_eq!(
        item["investmentDistributions"],
        json!([{
            "accountId": INVESTMENT_ACCOUNT,
            "investmentAmount": { "currencyCode": "USD", "currencyAmount": "1250.75" },
        }]),
        "case {case:?}: expected the submitted distribution, got {item}"
    );
    assert_eq!(
        item["investmentName"].as_str(),
        Some(SUMMARY_A_NAME),
        "case {case:?}: expected the recorded summary's name, got {item}"
    );
    assert_eq!(
        item["outcomeDescription"].as_str(),
        Some("complete the outcome-roundtrip outcome"),
        "case {case:?}: expected the recorded outcome description, got {item}"
    );
    assert!(
        item["investmentDisbursedAt"].is_null(),
        "case {case:?}: a submission that named no disbursement date reports none, got {item}"
    );
    assert!(
        item["rejectionReasons"].is_null(),
        "case {case:?}: nothing has rejected the submission, got {item}"
    );

    // The read reports; it does not move the record on. A second read of the
    // same store answers exactly what the first did.
    let again = listed(
        &router,
        case,
        &json!({
            "contractArn": contract.arn.clone(),
            "investmentSummaryId": SUMMARY_A,
        }),
    )
    .await;
    assert_eq!(
        again, body,
        "case {case:?}: reading the attestations twice answers the same, got {again} then {body}"
    );
}
