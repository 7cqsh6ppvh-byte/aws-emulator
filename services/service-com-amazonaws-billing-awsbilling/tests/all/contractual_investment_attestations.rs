// SPDX-License-Identifier: CC0-1.0

//! `CreateContractualInvestmentAttestation`, end to end over the awsJson1_0
//! wire.
//!
//! Every assertion here is about ONE rule: a submitted attestation is computed
//! from the investment TERMS the contract records and persisted — the attested
//! monetary value is the attested amount, or what the investment's own
//! multipliers work the attested quantities out to; the distribution of that
//! value is the submission's, or the contract's single eligible investment
//! account when the submission names none; and a submission the contract, the
//! investment's attestation window or the investment's caps do not admit
//! stores nothing at all.
//!
//! An investment is a TERM of a private pricing contract, negotiated with
//! Amazon Web Services outside this API, so nothing in the emulator mints one
//! and the store is empty on a fresh emulator: like the contract suite, the
//! tables below put the contract and its investments in state directly (the
//! same shared engine the router hands every handler) and then drive the API
//! against them. The attestation a submission mints is read back out of that
//! same store, since the only API read of an attestation
//! (`ListContractualInvestmentAttestations`) is still a scaffold stub with an
//! issue of its own.
//!
//! The rows differ along everything the rule generalises over: the form of the
//! attested value (an amount, one quantity, several), the kind of multiplier
//! (every value the model's `MultiplierType` enum declares), the shape of the
//! volume (whole and fractional), how many investment accounts are eligible,
//! whether the submission distributes the value itself, whether it carries a
//! client token, which identifier does not resolve, and what the recorded
//! window and caps allow.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::{
    CONTRACT_RESTRICTION_VALUES, INVESTMENT_ATTESTATION_STATUS_VALUES, INVESTMENT_TYPE_VALUES,
    MULTIPLIER_TYPE_VALUES,
};
use service_com_amazonaws_billing_awsbilling::state::{
    amount as amount_text, caller_account_id, contract_arn, ContractualInvestment,
    ContractualInvestmentAttestation, ContractualInvestmentSummary, ContractualInvestmentTerms,
    InvestmentDisbursementCeiling, InvestmentMultiplierTerm, MilestoneBasedTerms, MultiplierKind,
    OutcomeBasedTerms, PrivatePricingContract, ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
    CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED, INVESTMENT_SUMMARY_RESOURCE_TYPE,
    INVESTMENT_TYPE_MILESTONE_BASED, INVESTMENT_TYPE_OUTCOME_BASED,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// The contract every case attests an investment of.
const CONTRACT_ID: &str = "ppa-pricing-2026";

/// The contract id printed on that contract's document, which a submission
/// presents to confirm it has access to the contract.
const DOCUMENT_ID: &str = "CTR-7781002";

/// An account eligible to receive investments under the contract, and a second
/// one for the cases about several eligible accounts. Neither is the caller:
/// a distribution targets "the target account that receives the investment, not
/// your account".
const INVESTMENT_ACCOUNT: &str = "111122223333";
const SECOND_INVESTMENT_ACCOUNT: &str = "444455556666";

/// An account the contract does NOT make eligible.
const OUTSIDE_ACCOUNT: &str = "999988887777";

/// The investment summary the attested investments are under, and its name.
const SUMMARY_ID: &str = "summary-outcomes-2026";
const SUMMARY_NAME: &str = "2026 modernization outcomes";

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

/// One `CreateContractualInvestmentAttestation` call.
async fn submit(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "CreateContractualInvestmentAttestation", request).await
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

/// A monetary amount as the modeled `Amount` carries it on the wire.
fn money(currency_amount: &str) -> Value {
    json!({ "currencyCode": "USD", "currencyAmount": currency_amount })
}

/// The executive approver every submission names.
fn approver() -> Value {
    json!({
        "name": "Dana Reyes",
        "title": "Chief Financial Officer",
        "email": "dana.reyes@example.com",
    })
}

/// A submission of the investment `investment_id`, attesting `value` and
/// distributing it as `distributions` says (`None` leaves the member out).
fn submission(investment_id: &str, value: Value, distributions: Option<Value>) -> Value {
    let mut details = json!({ "attestationValue": value });
    if let Some(distributions) = distributions {
        details["investmentDistributions"] = distributions;
    }
    json!({
        "contractArn": contract_arn(CONTRACT_ID),
        "contractDocumentId": DOCUMENT_ID,
        "investmentSummaryId": SUMMARY_ID,
        "investmentId": investment_id,
        "approverDetails": approver(),
        "attestationDetails": details,
    })
}

/// A contract of the caller's own account, with the eligible investment
/// accounts and restrictions the case needs.
fn recorded_contract(
    contract_id: &str,
    investment_accounts: &[&str],
    contract_restrictions: &[&str],
) -> PrivatePricingContract {
    PrivatePricingContract {
        arn: contract_arn(contract_id),
        term_start: at_secs(1_735_689_600),
        term_end: at_secs(1_798_761_600),
        contract_type: Some("Cross-Service".to_string()),
        associated: true,
        last_associated_at: Some(at_secs(1_735_689_600)),
        contract_document_id: DOCUMENT_ID.to_string(),
        investment_accounts: investment_accounts
            .iter()
            .map(|account| account.to_string())
            .collect(),
        contract_restrictions: contract_restrictions
            .iter()
            .map(|restriction| restriction.to_string())
            .collect(),
        // The legal entities on the contract document, which a submission
        // reports nothing of.
        legal_entities: Vec::new(),
    }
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

/// An outcome-based investment with the terms the case needs.
fn outcome_investment(
    investment_id: &str,
    multipliers: Vec<InvestmentMultiplierTerm>,
    restriction_caps_minor: Vec<i64>,
    disbursed_value_minor: i64,
    window: (SystemTime, SystemTime),
) -> ContractualInvestment {
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: "USD".to_string(),
        terms: ContractualInvestmentTerms::OutcomeBased(OutcomeBasedTerms {
            outcome_description: format!("complete the {investment_id} outcome"),
            attestation_window_start: window.0,
            attestation_window_end: window.1,
            multipliers,
            restriction_caps_minor,
            disbursed_value_minor,
        }),
    }
}

/// A milestone-based investment: one Amazon Web Services disburses on the
/// contract's schedule, so no caller attests it.
fn milestone_investment(investment_id: &str) -> ContractualInvestment {
    scheduled_investment(investment_id, 500_000, at_secs(1_767_225_600))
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

/// An outcome-based investment denominated in `currency_code`, with the caps
/// the case needs and `disbursed_value_minor` already disbursed against it.
fn outcome_investment_in(
    currency_code: &str,
    investment_id: &str,
    restriction_caps_minor: Vec<i64>,
    disbursed_value_minor: i64,
) -> ContractualInvestment {
    ContractualInvestment {
        currency_code: currency_code.to_string(),
        ..outcome_investment(
            investment_id,
            Vec::new(),
            restriction_caps_minor,
            disbursed_value_minor,
            open_window(),
        )
    }
}

/// A milestone-based investment of `value_minor` that the contract schedules
/// for `disbursed_at` — a value Amazon Web Services disburses itself, with no
/// attestation.
fn scheduled_investment(
    investment_id: &str,
    value_minor: i64,
    disbursed_at: SystemTime,
) -> ContractualInvestment {
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: "USD".to_string(),
        terms: ContractualInvestmentTerms::MilestoneBased(MilestoneBasedTerms {
            investment_value_minor: value_minor,
            disbursed_at,
        }),
    }
}

/// Record the contract and the investment summary that holds `investments`,
/// asserting both stores took them.
fn seed(
    engine: &Arc<engine::InMemoryEngine>,
    contract: &PrivatePricingContract,
    investments: Vec<ContractualInvestment>,
) {
    seed_with_ceiling(engine, contract, investments, None);
}

/// The same, for a summary the contract records a maximum allowed investment
/// disbursement value on: `ceiling` is its currency and its value in minor
/// units, and `None` is a summary the contract states no ceiling for.
fn seed_with_ceiling(
    engine: &Arc<engine::InMemoryEngine>,
    contract: &PrivatePricingContract,
    investments: Vec<ContractualInvestment>,
    ceiling: Option<(&str, i64)>,
) {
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
            // Attestations are submitted against outcome-based investments, so
            // that is the type the contract records for this summary. No
            // assertion here is about the summary's own type; its own read
            // (`ListContractualInvestmentSummaries`) covers that.
            investment_type: INVESTMENT_TYPE_OUTCOME_BASED.to_string(),
            max_allowed_disbursement: ceiling.map(|(currency_code, value_minor)| {
                InvestmentDisbursementCeiling {
                    currency_code: currency_code.to_string(),
                    value_minor,
                }
            }),
            investments,
        }),
        "the store must take the investment summary of {:?}",
        contract.arn
    );
}

/// The attestations the store holds for `contract_arn`, ascending by id.
fn stored(
    engine: &Arc<engine::InMemoryEngine>,
    contract_arn: &str,
) -> Vec<ContractualInvestmentAttestation> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state
        .investment_attestations_of(contract_arn)
        .map(|(_, attestation)| attestation.clone())
        .collect()
}

/// The `attestationId` a successful submission reported, asserting the call
/// succeeded.
async fn submitted(router: &MultiServiceRouter, case: &str, request: &Value) -> String {
    let (status, body) = submit(router, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    let id = body["attestationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an attestationId, got {body}"))
        .to_string();
    assert!(
        !id.is_empty()
            && id.len() <= 36
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
        "case {case:?}: the modelled IdentifierString is 1..36 of ^[a-zA-Z0-9_\\-]+$, got {id:?}"
    );
    id
}

#[tokio::test]
async fn an_attested_amount_is_persisted_as_the_pending_attestation_of_its_investment() {
    let (router, engine) = emulator();
    let contract = recorded_contract(CONTRACT_ID, &[INVESTMENT_ACCOUNT], &[]);
    // An investment with no multiplier is attested as a monetary amount
    // directly.
    let investment = outcome_investment("outcome-migration", Vec::new(), Vec::new(), 0, open_window());
    seed(&engine, &contract, vec![investment.clone()]);

    let disbursed_at_secs = 1_780_272_000_u64;
    let mut request = submission("outcome-migration", json!({ "attestationAmount": money("2500.00") }), None);
    request["investmentDisbursedAt"] = json!(disbursed_at_secs);
    request["clientToken"] = json!("submission-token-1");
    request["additionalRecipients"] = json!([{ "email": "controller@example.com" }]);

    let case = "an attested amount with a single eligible investment account";
    let attestation_id = submitted(&router, case, &request).await;

    let held = stored(&engine, &contract.arn);
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: expected exactly one stored attestation, got {held:?}"
    );
    let held = &held[0];
    assert_eq!(
        (
            held.attestation_id.as_str(),
            held.contract_arn.as_str(),
            held.investment_summary_id.as_str(),
            held.investment_id.as_str(),
        ),
        (
            attestation_id.as_str(),
            contract.arn.as_str(),
            SUMMARY_ID,
            "outcome-migration",
        ),
        "case {case:?}: expected the record to be the attestation the call reported, got {held:?}"
    );
    assert_eq!(
        (held.currency_code.as_str(), held.attested_value_minor),
        ("USD", 250_000),
        "case {case:?}: expected the attested amount in the investment's currency, got {held:?}"
    );
    assert_eq!(
        held.distributions.len(),
        1,
        "case {case:?}: a submission naming no distribution allocates the whole value to the \
         contract's single eligible investment account, got {held:?}"
    );
    assert_eq!(
        (
            held.distributions[0].account_id.as_str(),
            held.distributions[0].amount_minor
        ),
        (INVESTMENT_ACCOUNT, 250_000),
        "case {case:?}: expected the whole value allocated to the eligible account, got {held:?}"
    );
    assert_eq!(
        held.status, ATTESTATION_STATUS_PENDING_C_LEVEL_APPROVAL,
        "case {case:?}: a submitted attestation waits for the executive's click-to-accept, \
         got {held:?}"
    );
    assert!(
        INVESTMENT_ATTESTATION_STATUS_VALUES.contains(&held.status.as_str()),
        "case {case:?}: the stored status must be one the model declares, got {:?}",
        held.status
    );
    assert!(
        held.is_cancellable() && !held.is_terminal(),
        "case {case:?}: an attestation waiting for approval is cancellable and not terminal, \
         got {held:?}"
    );
    assert_eq!(
        held.attested_at, held.updated_at,
        "case {case:?}: nothing has moved the record since it was submitted, got {held:?}"
    );
    assert_eq!(
        held.investment_disbursed_at,
        Some(at_secs(disbursed_at_secs)),
        "case {case:?}: expected the disbursement date the submission carried, got {held:?}"
    );
    assert_eq!(
        held.client_token.as_deref(),
        Some("submission-token-1"),
        "case {case:?}: expected the submission's client token on the record, got {held:?}"
    );
    assert_eq!(
        held.additional_recipients,
        vec!["controller@example.com".to_string()],
        "case {case:?}: expected the viewers copied on the approval request, got {held:?}"
    );
    assert_eq!(
        held.approver.email, "dana.reyes@example.com",
        "case {case:?}: expected the approver the submission named, got {held:?}"
    );
    assert!(
        held.rejection_reasons.is_empty(),
        "case {case:?}: rejection reasons are reported only for a REJECTED attestation, \
         got {held:?}"
    );
    // The investment types the two kinds of recorded terms report are the ones
    // the model declares (`smithy_query(query="shape", shape="InvestmentType")`).
    for investment in [&investment, &milestone_investment("outcome-milestone")] {
        assert!(
            INVESTMENT_TYPE_VALUES.contains(&investment.investment_type()),
            "the investment type {:?} must be one the model declares",
            investment.investment_type()
        );
    }
}

#[tokio::test]
async fn the_attested_value_is_what_the_investments_multipliers_work_the_quantities_out_to() {
    // Columns: case, the investment's multipliers, the attested quantities, and
    // the value in minor units they work out to — each expected value computed
    // by hand from the contract terms, never by the code under test.
    struct Row {
        case: &'static str,
        multipliers: Vec<InvestmentMultiplierTerm>,
        quantities: Value,
        value_minor: i64,
    }

    let rows: Vec<Row> = vec![
        Row {
            case: "a currency amount per unit, a whole volume",
            multipliers: vec![multiplier(
                "workloads migrated",
                MultiplierKind::CurrencyAmountPerUnit,
                25_000,
            )],
            quantities: json!([{ "attestationVolume": "3", "attestationUnit": "workloads migrated" }]),
            // 3 workloads at 250.00 each.
            value_minor: 75_000,
        },
        Row {
            case: "a currency amount per unit, a fractional volume",
            multipliers: vec![multiplier(
                "workloads migrated",
                MultiplierKind::CurrencyAmountPerUnit,
                25_000,
            )],
            quantities: json!([{ "attestationVolume": "2.5", "attestationUnit": "workloads migrated" }]),
            // 2.5 workloads at 250.00 each.
            value_minor: 62_500,
        },
        Row {
            case: "a percentage of the attested input",
            multipliers: vec![multiplier(
                "incremental spend",
                MultiplierKind::Percentage,
                1_200,
            )],
            quantities: json!([{ "attestationVolume": "1000.00", "attestationUnit": "incremental spend" }]),
            // 12% of 1000.00.
            value_minor: 12_000,
        },
        Row {
            case: "a percentage with a fractional rate",
            multipliers: vec![multiplier(
                "incremental spend",
                MultiplierKind::Percentage,
                750,
            )],
            quantities: json!([{ "attestationVolume": "1000.00", "attestationUnit": "incremental spend" }]),
            // 7.5% of 1000.00.
            value_minor: 7_500,
        },
        Row {
            case: "two multipliers, one quantity of each",
            multipliers: vec![
                multiplier(
                    "workloads migrated",
                    MultiplierKind::CurrencyAmountPerUnit,
                    10_050,
                ),
                multiplier("incremental spend", MultiplierKind::Percentage, 500),
            ],
            quantities: json!([
                { "attestationVolume": "4", "attestationUnit": "workloads migrated" },
                { "attestationVolume": "2000.00", "attestationUnit": "incremental spend" },
            ]),
            // 4 workloads at 100.50 each, plus 5% of 2000.00.
            value_minor: 40_200 + 10_000,
        },
    ];

    // The kinds the rows cover are every `MultiplierType` the model declares,
    // so no value of the enum goes untested.
    for declared in MULTIPLIER_TYPE_VALUES {
        assert!(
            rows.iter().any(|row| row
                .multipliers
                .iter()
                .any(|multiplier| multiplier.kind.wire_value() == *declared)),
            "the table must cover the modelled multiplier type {declared:?}"
        );
    }

    for row in rows {
        let case = row.case;
        let (router, engine) = emulator();
        let contract = recorded_contract(CONTRACT_ID, &[INVESTMENT_ACCOUNT], &[]);
        seed(
            &engine,
            &contract,
            vec![outcome_investment(
                "outcome-quantities",
                row.multipliers,
                Vec::new(),
                0,
                open_window(),
            )],
        );

        let request = submission(
            "outcome-quantities",
            json!({ "attestationQuantities": row.quantities }),
            None,
        );
        submitted(&router, case, &request).await;

        let held = stored(&engine, &contract.arn);
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: expected exactly one stored attestation, got {held:?}"
        );
        assert_eq!(
            held[0].attested_value_minor,
            row.value_minor,
            "case {case:?}: expected the value the multipliers work the quantities out to \
             ({}), got {}",
            amount_text(row.value_minor),
            amount_text(held[0].attested_value_minor)
        );
        assert_eq!(
            held[0].distributions[0].amount_minor, row.value_minor,
            "case {case:?}: the whole computed value is allocated to the single eligible \
             investment account, got {:?}",
            held[0].distributions
        );
    }
}

#[tokio::test]
async fn the_distribution_of_an_attested_investment_follows_the_contracts_investment_accounts() {
    // Columns: case, the eligible investment accounts, the distributions the
    // submission carries, and what the call must answer — the stored
    // distribution for an accepted one, or the refusal.
    struct Row {
        case: &'static str,
        eligible: Vec<&'static str>,
        distributions: Option<Value>,
        stored: Option<Vec<(&'static str, i64)>>,
    }

    let rows: Vec<Row> = vec![
        Row {
            case: "no distributions and one eligible account",
            eligible: vec![INVESTMENT_ACCOUNT],
            distributions: None,
            stored: Some(vec![(INVESTMENT_ACCOUNT, 250_000)]),
        },
        Row {
            case: "no distributions and several eligible accounts",
            eligible: vec![INVESTMENT_ACCOUNT, SECOND_INVESTMENT_ACCOUNT],
            distributions: None,
            stored: None,
        },
        Row {
            case: "a split across both eligible accounts summing to the attested value",
            eligible: vec![INVESTMENT_ACCOUNT, SECOND_INVESTMENT_ACCOUNT],
            distributions: Some(json!([
                { "accountId": INVESTMENT_ACCOUNT, "investmentAmount": money("1500.00") },
                { "accountId": SECOND_INVESTMENT_ACCOUNT, "investmentAmount": money("1000.00") },
            ])),
            stored: Some(vec![
                (INVESTMENT_ACCOUNT, 150_000),
                (SECOND_INVESTMENT_ACCOUNT, 100_000),
            ]),
        },
        Row {
            case: "a distribution that does not sum to the attested value",
            eligible: vec![INVESTMENT_ACCOUNT, SECOND_INVESTMENT_ACCOUNT],
            distributions: Some(json!([
                { "accountId": INVESTMENT_ACCOUNT, "investmentAmount": money("1500.00") },
                { "accountId": SECOND_INVESTMENT_ACCOUNT, "investmentAmount": money("500.00") },
            ])),
            stored: None,
        },
        Row {
            case: "a distribution to an account the contract does not make eligible",
            eligible: vec![INVESTMENT_ACCOUNT],
            distributions: Some(json!([
                { "accountId": OUTSIDE_ACCOUNT, "investmentAmount": money("2500.00") },
            ])),
            stored: None,
        },
        Row {
            case: "an empty distribution list",
            eligible: vec![INVESTMENT_ACCOUNT],
            distributions: Some(json!([])),
            stored: None,
        },
    ];

    for row in rows {
        let case = row.case;
        let (router, engine) = emulator();
        let contract = recorded_contract(CONTRACT_ID, &row.eligible, &[]);
        seed(
            &engine,
            &contract,
            vec![outcome_investment(
                "outcome-distribution",
                Vec::new(),
                Vec::new(),
                0,
                open_window(),
            )],
        );

        let request = submission(
            "outcome-distribution",
            json!({ "attestationAmount": money("2500.00") }),
            row.distributions.clone(),
        );
        let (status, body) = submit(&router, &request).await;
        let held = stored(&engine, &contract.arn);

        match row.stored {
            Some(expected) => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
                );
                let actual: Vec<(&str, i64)> = held
                    .first()
                    .map(|attestation| {
                        attestation
                            .distributions
                            .iter()
                            .map(|distribution| {
                                (distribution.account_id.as_str(), distribution.amount_minor)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(
                    actual, expected,
                    "case {case:?}: expected the stored distribution of the attested value, \
                     got {held:?}"
                );
            }
            None => {
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: expected the submission to be refused, got {status} {body}"
                );
                assert!(
                    held.is_empty(),
                    "case {case:?}: a refused submission stores no attestation, got {held:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_safe_retry_with_the_same_client_token_submits_nothing_further() {
    let (router, engine) = emulator();
    let contract = recorded_contract(CONTRACT_ID, &[INVESTMENT_ACCOUNT], &[]);
    seed(
        &engine,
        &contract,
        vec![outcome_investment(
            "outcome-idempotent",
            Vec::new(),
            Vec::new(),
            0,
            open_window(),
        )],
    );

    let mut request = submission(
        "outcome-idempotent",
        json!({ "attestationAmount": money("1200.00") }),
        None,
    );
    request["clientToken"] = json!("retry-token");

    let first = submitted(&router, "the first submission", &request).await;
    let retried = submitted(&router, "a safe retry of it", &request).await;
    assert_eq!(
        retried, first,
        "case \"a safe retry of it\": a retry with the same client token and parameters answers \
         with the attestation the first call made, got {retried:?} against {first:?}"
    );
    assert_eq!(
        stored(&engine, &contract.arn).len(),
        1,
        "case \"a safe retry of it\": a retry submits nothing further, got {:?}",
        stored(&engine, &contract.arn)
    );

    // The same token with a different submission is the conflict the model
    // declares, and it stores nothing.
    let mut different = request.clone();
    different["attestationDetails"]["attestationValue"]["attestationAmount"] = money("1300.00");
    let (status, body) = submit(&router, &different).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "ConflictException"),
        "case \"the same token with a different submission\": expected 409 ConflictException, \
         got {status} {body}"
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(first.as_str()),
        "case \"the same token with a different submission\": expected the conflict to name the \
         attestation the token already made, got {body}"
    );
    assert_eq!(
        stored(&engine, &contract.arn).len(),
        1,
        "case \"the same token with a different submission\": a refused submission stores \
         nothing, got {:?}",
        stored(&engine, &contract.arn)
    );

    // Two submissions carrying no token at all are two attestations.
    let untokenized = submission(
        "outcome-idempotent",
        json!({ "attestationAmount": money("1200.00") }),
        None,
    );
    let one = submitted(&router, "no client token, once", &untokenized).await;
    let two = submitted(&router, "no client token, again", &untokenized).await;
    assert_ne!(
        one, two,
        "case \"no client token, again\": a submission with no token is its own attestation, \
         got {one:?} twice"
    );
    let held = stored(&engine, &contract.arn);
    assert_eq!(
        held.len(),
        3,
        "case \"no client token, again\": expected the tokenized submission and both untokenized \
         ones, got {held:?}"
    );

    // A token names the submission it made against the contract it was
    // presented for: the same token against ANOTHER contract of the account is
    // its own submission, answered with its own attestation, and the first
    // contract's store is left as it was.
    let case = "the same token against another contract";
    let elsewhere = recorded_contract("ppa-pricing-2027", &[INVESTMENT_ACCOUNT], &[]);
    seed(
        &engine,
        &elsewhere,
        vec![outcome_investment(
            "outcome-idempotent",
            Vec::new(),
            Vec::new(),
            0,
            open_window(),
        )],
    );
    let mut there = request.clone();
    there["contractArn"] = json!(elsewhere.arn);
    let other = submitted(&router, case, &there).await;
    assert_ne!(
        other, first,
        "case {case:?}: a token presented against another contract must not answer with the \
         attestation of the first, got {other:?}"
    );
    let held_there = stored(&engine, &elsewhere.arn);
    assert_eq!(
        held_there
            .iter()
            .map(|attestation| attestation.attestation_id.as_str())
            .collect::<Vec<&str>>(),
        vec![other.as_str()],
        "case {case:?}: expected the other contract to hold just its own submission, \
         got {held_there:?}"
    );
    assert_eq!(
        stored(&engine, &contract.arn).len(),
        3,
        "case {case:?}: a submission against another contract stores nothing under this one, \
         got {:?}",
        stored(&engine, &contract.arn)
    );
}

#[tokio::test]
async fn a_submission_the_contract_or_the_investment_does_not_admit_is_refused() {
    let (router, engine) = emulator();
    let contract = recorded_contract(CONTRACT_ID, &[INVESTMENT_ACCOUNT], &[]);
    seed(
        &engine,
        &contract,
        vec![
            outcome_investment("outcome-plain", Vec::new(), Vec::new(), 0, open_window()),
            outcome_investment(
                "outcome-multiplied",
                vec![multiplier(
                    "workloads migrated",
                    MultiplierKind::CurrencyAmountPerUnit,
                    25_000,
                )],
                Vec::new(),
                0,
                open_window(),
            ),
            milestone_investment("outcome-milestone"),
        ],
    );
    // A second contract of the same account, carrying the one restriction the
    // model declares: it blocks the self-service attestation this operation is.
    let restricted = recorded_contract(
        "ppa-restricted-2026",
        &[INVESTMENT_ACCOUNT],
        &[CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED],
    );
    assert!(
        CONTRACT_RESTRICTION_VALUES.contains(&CONTRACT_RESTRICTION_ATTESTATION_SELF_SERVICE_BLOCKED),
        "the restriction under test must be one the model declares"
    );
    seed(
        &engine,
        &restricted,
        vec![outcome_investment(
            "outcome-plain",
            Vec::new(),
            Vec::new(),
            0,
            open_window(),
        )],
    );

    let amount = json!({ "attestationAmount": money("2500.00") });
    let quantities =
        json!({ "attestationQuantities": [{ "attestationVolume": "3", "attestationUnit": "workloads migrated" }] });

    // Columns: case, the submission, and the status and error code it must be
    // answered with. The rows differ along which part of the request does not
    // resolve or is not admitted.
    let mut rows: Vec<(&str, Value, u16, &str)> = Vec::new();

    let mut absent_contract = submission("outcome-plain", amount.clone(), None);
    absent_contract["contractArn"] = json!(contract_arn("ppa-nothing-recorded"));
    rows.push((
        "a contract ARN of this account that nothing is recorded under",
        absent_contract,
        404,
        "ResourceNotFoundException",
    ));

    let mut foreign_contract = submission("outcome-plain", amount.clone(), None);
    foreign_contract["contractArn"] = json!(contract_arn(CONTRACT_ID).replacen(
        caller_account_id(),
        "123456789012",
        1
    ));
    rows.push((
        "a contract ARN of another account",
        foreign_contract,
        403,
        "AccessDeniedException",
    ));

    let mut wrong_document = submission("outcome-plain", amount.clone(), None);
    wrong_document["contractDocumentId"] = json!("CTR-0000000");
    rows.push((
        "a contract document id that is not the contract's",
        wrong_document,
        403,
        "AccessDeniedException",
    ));

    let mut restricted_submission = submission("outcome-plain", amount.clone(), None);
    restricted_submission["contractArn"] = json!(restricted.arn.clone());
    rows.push((
        "a contract whose restrictions block self-service attestations",
        restricted_submission,
        403,
        "AccessDeniedException",
    ));

    let mut absent_summary = submission("outcome-plain", amount.clone(), None);
    absent_summary["investmentSummaryId"] = json!("summary-nothing-recorded");
    rows.push((
        "an investment summary the contract does not record",
        absent_summary,
        404,
        "ResourceNotFoundException",
    ));

    rows.push((
        "an investment the summary does not record",
        submission("outcome-nothing-recorded", amount.clone(), None),
        404,
        "ResourceNotFoundException",
    ));
    rows.push((
        "a milestone-based investment, which Amazon Web Services disburses itself",
        submission("outcome-milestone", amount.clone(), None),
        400,
        "ValidationException",
    ));
    rows.push((
        "an amount attested against an investment that has multipliers",
        submission("outcome-multiplied", amount.clone(), None),
        400,
        "ValidationException",
    ));
    rows.push((
        "quantities attested against an investment that has no multiplier",
        submission("outcome-plain", quantities.clone(), None),
        400,
        "ValidationException",
    ));
    rows.push((
        "a quantity in a unit the investment has no multiplier for",
        submission(
            "outcome-multiplied",
            json!({ "attestationQuantities": [{ "attestationVolume": "3", "attestationUnit": "datacentres closed" }] }),
            None,
        ),
        400,
        "ValidationException",
    ));
    rows.push((
        "a volume finer than the scale money is held on",
        submission(
            "outcome-multiplied",
            json!({ "attestationQuantities": [{ "attestationVolume": "3.1415", "attestationUnit": "workloads migrated" }] }),
            None,
        ),
        400,
        "ValidationException",
    ));
    rows.push((
        "an attested amount of nothing",
        submission(
            "outcome-plain",
            json!({ "attestationAmount": money("0.00") }),
            None,
        ),
        400,
        "ValidationException",
    ));
    rows.push((
        "an attested amount in another currency than the investment's",
        submission(
            "outcome-plain",
            json!({ "attestationAmount": { "currencyCode": "EUR", "currencyAmount": "2500.00" } }),
            None,
        ),
        400,
        "ValidationException",
    ));

    for (case, request, expected_status, expected_code) in rows {
        let (status, body) = submit(&router, &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (expected_status, expected_code),
            "case {case:?}: expected {expected_status} {expected_code} for {request}, \
             got {status} {body}"
        );
        for arn in [contract.arn.as_str(), restricted.arn.as_str()] {
            let held = stored(&engine, arn);
            assert!(
                held.is_empty(),
                "case {case:?}: a refused submission stores no attestation, got {held:?}"
            );
        }
    }

    // What the refusals kept: a submission every one of those gates admits is
    // still accepted, against both forms of attested value.
    for (case, investment_id, value) in [
        ("the amount form", "outcome-plain", amount),
        ("the quantity form", "outcome-multiplied", quantities),
    ] {
        submitted(&router, case, &submission(investment_id, value, None)).await;
    }
    assert_eq!(
        stored(&engine, &contract.arn).len(),
        2,
        "case \"the quantity form\": expected both accepted submissions to be stored, got {:?}",
        stored(&engine, &contract.arn)
    );
}

#[tokio::test]
async fn the_recorded_window_and_the_investments_cap_bound_what_can_be_attested() {
    let (router, engine) = emulator();
    let contract = recorded_contract(CONTRACT_ID, &[INVESTMENT_ACCOUNT], &[]);
    let now = SystemTime::now();
    seed(
        &engine,
        &contract,
        vec![
            // A window that closed before the call: the outcome can no longer
            // be attested.
            outcome_investment(
                "outcome-closed",
                Vec::new(),
                Vec::new(),
                0,
                (
                    now - Duration::from_secs(30 * 24 * 60 * 60),
                    now - Duration::from_secs(7 * 24 * 60 * 60),
                ),
            ),
            // A window that has not opened yet.
            outcome_investment(
                "outcome-future",
                Vec::new(),
                Vec::new(),
                0,
                (
                    now + Duration::from_secs(7 * 24 * 60 * 60),
                    now + Duration::from_secs(30 * 24 * 60 * 60),
                ),
            ),
            // A cap of 1000.00 for the window, of which 200.00 has already been
            // disbursed: 800.00 is left to attest.
            outcome_investment(
                "outcome-capped",
                Vec::new(),
                vec![100_000],
                20_000,
                open_window(),
            ),
        ],
    );

    for (case, investment_id) in [
        ("a window that has closed", "outcome-closed"),
        ("a window that has not opened", "outcome-future"),
    ] {
        let request = submission(
            investment_id,
            json!({ "attestationAmount": money("100.00") }),
            None,
        );
        let (status, body) = submit(&router, &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: an outcome can be attested only inside its window, got {status} {body}"
        );
        assert!(
            body["message"]
                .as_str()
                .unwrap_or_default()
                .contains(investment_id),
            "case {case:?}: expected the refusal to name the investment, got {body}"
        );
    }

    // The cap counts what has been disbursed and what the attestations still on
    // their way to a disbursement claim, so the second submission sees less
    // room than the first.
    submitted(
        &router,
        "the first submission under the cap",
        &submission(
            "outcome-capped",
            json!({ "attestationAmount": money("500.00") }),
            None,
        ),
    )
    .await;

    let over = submission(
        "outcome-capped",
        json!({ "attestationAmount": money("500.00") }),
        None,
    );
    let (status, body) = submit(&router, &over).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "ConflictException"),
        "case \"a second submission past the cap\": expected the cap to refuse it, \
         got {status} {body}"
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some("outcome-capped"),
        "case \"a second submission past the cap\": expected the conflict to name the capped \
         investment, got {body}"
    );

    // Exactly the room the cap leaves is still attestable: 1000.00 capped, less
    // 200.00 disbursed and 500.00 already claimed.
    submitted(
        &router,
        "a submission for exactly the room left",
        &submission(
            "outcome-capped",
            json!({ "attestationAmount": money("300.00") }),
            None,
        ),
    )
    .await;

    let held = stored(&engine, &contract.arn);
    assert_eq!(
        held.len(),
        2,
        "case \"a submission for exactly the room left\": expected both accepted submissions and \
         neither refused one, got {held:?}"
    );
    assert_eq!(
        held.iter()
            .map(|attestation| attestation.attested_value_minor)
            .sum::<i64>(),
        80_000,
        "case \"a submission for exactly the room left\": expected the claimed value to fill the \
         room under the cap, got {held:?}"
    );
    // Every stored attestation is of an outcome-based investment: the
    // milestone-based form is never attested.
    for attestation in &held {
        assert_eq!(
            attestation.investment_id, "outcome-capped",
            "expected every stored attestation to be of the capped outcome, got {attestation:?}"
        );
    }
    assert_ne!(
        INVESTMENT_TYPE_OUTCOME_BASED, INVESTMENT_TYPE_MILESTONE_BASED,
        "the two modelled investment types are distinct values"
    );
}

/// The ceiling every case below records on the investment summary: 1000.00 USD,
/// "the maximum monetary value that can be disbursed against the investment
/// summary, inclusive of all outcomes combined under the summary" (the modelled
/// `InvestmentSummary$maxAllowedInvestmentDisbursementValue`).
const SUMMARY_CEILING_MINOR: i64 = 100_000;

/// The attested value form of an amount, from minor units: the modelled
/// `AttestationValue$attestationAmount`, valid for an investment with no
/// multiplier.
fn attested_amount(value_minor: i64) -> Value {
    json!({ "attestationAmount": money(&amount_text(value_minor)) })
}

#[tokio::test]
async fn claims_against_one_outcome_consume_the_summary_ceiling_for_its_siblings() {
    let (router, engine) = emulator();
    let contract = recorded_contract(CONTRACT_ID, &[INVESTMENT_ACCOUNT], &[]);
    // Two outcomes under one summary, neither carrying a restriction cap of its
    // own: what bounds them is the ceiling the contract records on the summary,
    // taken over both together.
    seed_with_ceiling(
        &engine,
        &contract,
        vec![
            outcome_investment_in("USD", "outcome-first", Vec::new(), 0),
            outcome_investment_in("USD", "outcome-second", Vec::new(), 0),
        ],
        Some(("USD", SUMMARY_CEILING_MINOR)),
    );

    let case = "the first outcome of the summary, well under the ceiling";
    submitted(
        &router,
        case,
        &submission("outcome-first", attested_amount(90_000), None),
    )
    .await;

    // The sibling outcome sees only what the first one left: 1000.00 capped,
    // less the 900.00 the first submission claims.
    let case = "a sibling outcome past what the first one left";
    let (status, body) =
        submit(&router, &submission("outcome-second", attested_amount(90_000), None)).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "ConflictException"),
        "case {case:?}: expected the summary ceiling to refuse it, got {status} {body}"
    );
    assert_eq!(
        (
            body["resourceId"].as_str(),
            body["resourceType"].as_str()
        ),
        (Some(SUMMARY_ID), Some(INVESTMENT_SUMMARY_RESOURCE_TYPE)),
        "case {case:?}: expected the conflict to name the capped summary, got {body}"
    );
    let message = body["message"].as_str().unwrap_or_default().to_string();
    assert!(
        message.contains(&format!("USD {}", amount_text(10_000)))
            && message.contains(SUMMARY_ID),
        "case {case:?}: expected the refusal to state the USD 100.00 the summary still allows and \
         to name it, got {message:?}"
    );

    // Exactly the room the summary leaves is attestable on the sibling, and
    // nothing beyond it.
    let case = "a sibling outcome for exactly the room the summary leaves";
    submitted(
        &router,
        case,
        &submission("outcome-second", attested_amount(10_000), None),
    )
    .await;
    let (status, body) =
        submit(&router, &submission("outcome-second", attested_amount(1), None)).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (409, "ConflictException"),
        "case {case:?}: expected a full summary to admit nothing further, got {status} {body}"
    );

    let held = stored(&engine, &contract.arn);
    assert_eq!(
        (
            held.len(),
            held.iter()
                .map(|attestation| attestation.attested_value_minor)
                .sum::<i64>()
        ),
        (2, SUMMARY_CEILING_MINOR),
        "case {case:?}: expected the two accepted submissions to fill the summary ceiling and \
         neither refused one to be stored, got {held:?}"
    );
}

#[tokio::test]
async fn what_the_summary_ceiling_counts_is_every_investment_under_it() {
    // One row per fact that takes room under the summary's ceiling, each giving
    // the room an attestation of `attested` is left with. The rows differ along
    // what the ceiling generalises over: which investment of the summary the
    // value sits on, whether the contract disburses it on a schedule instead of
    // on an attestation, whether that schedule has come due, the currency it is
    // denominated in, and whether the investment's own restriction cap is the
    // tighter of the two.
    let now = SystemTime::now();
    let a_month = Duration::from_secs(30 * 24 * 60 * 60);
    let rows: Vec<(&str, Vec<ContractualInvestment>, &str, i64, &str)> = vec![
        (
            "two outcomes with no restriction cap of their own",
            vec![
                outcome_investment_in("USD", "outcome-open", Vec::new(), 0),
                outcome_investment_in("USD", "outcome-sibling", Vec::new(), 0),
            ],
            "outcome-open",
            SUMMARY_CEILING_MINOR,
            SUMMARY_ID,
        ),
        (
            "value already disbursed against a sibling outcome",
            vec![
                outcome_investment_in("USD", "outcome-open", Vec::new(), 0),
                outcome_investment_in("USD", "outcome-disbursed", Vec::new(), 60_000),
            ],
            "outcome-open",
            40_000,
            SUMMARY_ID,
        ),
        (
            "a milestone investment the contract has already disbursed",
            vec![
                outcome_investment_in("USD", "outcome-open", Vec::new(), 0),
                scheduled_investment("milestone-paid", 50_000, now - a_month),
            ],
            "outcome-open",
            50_000,
            SUMMARY_ID,
        ),
        (
            "a milestone investment the contract has not disbursed yet",
            vec![
                outcome_investment_in("USD", "outcome-open", Vec::new(), 0),
                scheduled_investment("milestone-scheduled", 50_000, now + a_month),
            ],
            "outcome-open",
            SUMMARY_CEILING_MINOR,
            SUMMARY_ID,
        ),
        (
            "an investment of the summary denominated in another currency",
            vec![
                outcome_investment_in("USD", "outcome-open", Vec::new(), 0),
                outcome_investment_in("EUR", "outcome-euro", Vec::new(), 60_000),
            ],
            "outcome-open",
            SUMMARY_CEILING_MINOR,
            SUMMARY_ID,
        ),
        (
            "the attested investment's own restriction cap, tighter than the summary's",
            vec![outcome_investment_in(
                "USD",
                "outcome-capped",
                vec![30_000],
                0,
            )],
            "outcome-capped",
            30_000,
            "outcome-capped",
        ),
    ];

    for (case, investments, attested, room_minor, capped) in rows {
        let (router, engine) = emulator();
        let contract = recorded_contract(CONTRACT_ID, &[INVESTMENT_ACCOUNT], &[]);
        seed_with_ceiling(
            &engine,
            &contract,
            investments,
            Some(("USD", SUMMARY_CEILING_MINOR)),
        );

        // One minor unit past the room the recorded ceilings leave.
        let (status, body) = submit(
            &router,
            &submission(attested, attested_amount(room_minor + 1), None),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (409, "ConflictException"),
            "case {case:?}: expected a claim past the {} still available to be refused, \
             got {status} {body}",
            amount_text(room_minor)
        );
        assert_eq!(
            body["resourceId"].as_str(),
            Some(capped),
            "case {case:?}: expected the conflict to name the resource the claim is capped by, \
             got {body}"
        );
        let held = stored(&engine, &contract.arn);
        assert!(
            held.is_empty(),
            "case {case:?}: a refused submission stores no attestation, got {held:?}"
        );

        // Exactly that room is still attestable.
        submitted(
            &router,
            case,
            &submission(attested, attested_amount(room_minor), None),
        )
        .await;
        let held = stored(&engine, &contract.arn);
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: expected the submission for exactly the room left to be stored, \
             got {held:?}"
        );
        assert_eq!(
            held[0].attested_value_minor, room_minor,
            "case {case:?}: expected the stored attestation to claim the whole room left, \
             got {held:?}"
        );
    }
}
