// SPDX-License-Identifier: CC0-1.0

//! `ListContractualInvestments`, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about ONE rule: `ListContractualInvestments`
//! reports, from persisted state, the investments of the ONE investment summary
//! the request names under the contract it names — each as the modeled
//! `Investment` union member its recorded terms are, with every amount rendered
//! from the minor units this service holds money in — in the order the contract
//! lists them, paged by `maxResults`/`nextToken`, and it writes nothing. A
//! `contractArn` outside the caller's account is refused before the store is
//! consulted, and an identifier that resolves to no record is refused with the
//! modeled 404 rather than served an empty page.
//!
//! An investment is a TERM of a private pricing contract, negotiated with
//! Amazon Web Services outside this API, so nothing in the emulator mints one
//! and the store is empty on a fresh emulator: like the contract and
//! attestation suites, the tables below put the contracts and their investments
//! in state directly (the same shared engine the router hands every handler)
//! and then assert what the API reports for them. The rows differ along
//! everything the rule generalises over: the kind of investment (both members
//! of the modeled union, which is both values of `InvestmentType`), the
//! currency and size of an amount, the instants and the width of an attestation
//! window, how many restrictions and multipliers an investment carries (none,
//! one, and the modeled maximum), every `MultiplierType` the model declares,
//! how many investments a summary holds and in which order the contract lists
//! them, which summary and which contract the request names, and the page size.
//!
//! The harness (`call`, `standalone_emulator_with_engine`, …) is the one
//! `billing_views.rs` owns.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::{
    INVESTMENT_TYPE_VALUES, MULTIPLIER_TYPE_VALUES,
};
use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, contract_arn, encode_page_token, ContractualInvestment,
    ContractualInvestmentSummary, ContractualInvestmentTerms, InvestmentMultiplierTerm,
    MilestoneBasedTerms, MultiplierKind, OutcomeBasedTerms, PrivatePricingContract,
    ARN_NOT_FOUND_MESSAGE, INVESTMENT_TYPE_OUTCOME_BASED,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, standalone_emulator_with_engine};
use crate::rejection_fidelity::message;

/// A 12-digit account that is NOT the caller: the account whose contracts — and
/// whose investment terms — belong to its own answer and to nobody else's.
const OTHER_ACCOUNT_ID: &str = "123456789012";

/// The contract id printed on the document of every contract these cases
/// record. A fact of the contract, carried because the record holds it; no read
/// here reports it.
const DOCUMENT_ID: &str = "CTR-4410987";

/// An account eligible to receive investments under the recorded contracts.
const INVESTMENT_ACCOUNT: &str = "111122223333";

/// The most amounts one investment may be restricted to: the modeled
/// `InvestmentRestrictions` `@length` (max 10), from
/// `smithy_query(query="shape", shape="InvestmentRestrictions")`.
const MAX_INVESTMENT_RESTRICTIONS: usize = 10;

/// One `ListContractualInvestments` call.
async fn list(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "ListContractualInvestments", request).await
}

/// An RFC 3339 UTC instant as the epoch seconds the modeled `Timestamp` carries
/// on the awsJson wire — read from the date text, so an expected bound is never
/// computed by the code under test.
fn secs(rfc3339: &str) -> f64 {
    DateTime::from_str(rfc3339, Format::DateTime)
        .unwrap_or_else(|error| panic!("{rfc3339:?} is an instant: {error}"))
        .as_secs_f64()
}

/// The same instant as the `SystemTime` the store holds.
fn at(rfc3339: &str) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs_f64(secs(rfc3339))
}

/// A contract of the caller's own account, recorded under `contract_arn`.
fn recorded_contract(arn: &str) -> PrivatePricingContract {
    PrivatePricingContract {
        arn: arn.to_string(),
        term_start: at("2024-01-01T00:00:00Z"),
        term_end: at("2026-12-31T23:59:59Z"),
        contract_type: Some("Cross-Service".to_string()),
        associated: true,
        last_associated_at: Some(at("2024-02-03T04:05:06Z")),
        contract_document_id: DOCUMENT_ID.to_string(),
        investment_accounts: vec![INVESTMENT_ACCOUNT.to_string()],
        contract_restrictions: Vec::new(),
        // The legal entities on the contract document, which an investment
        // listing reports nothing of.
        legal_entities: Vec::new(),
    }
}

/// One milestone-based investment, as the store holds it: a fixed value in
/// minor units of its own currency, disbursed on the contract's schedule.
fn milestone(
    investment_id: &str,
    currency_code: &str,
    investment_value_minor: i64,
    disbursed_at: &str,
) -> ContractualInvestment {
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: currency_code.to_string(),
        terms: ContractualInvestmentTerms::MilestoneBased(MilestoneBasedTerms {
            investment_value_minor,
            disbursed_at: at(disbursed_at),
        }),
    }
}

/// One outcome-based investment, as the store holds it.
fn outcome(
    investment_id: &str,
    currency_code: &str,
    outcome_description: &str,
    window: (&str, &str),
    restriction_caps_minor: Vec<i64>,
    multipliers: Vec<InvestmentMultiplierTerm>,
    disbursed_value_minor: i64,
) -> ContractualInvestment {
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: currency_code.to_string(),
        terms: ContractualInvestmentTerms::OutcomeBased(OutcomeBasedTerms {
            outcome_description: outcome_description.to_string(),
            attestation_window_start: at(window.0),
            attestation_window_end: at(window.1),
            multipliers,
            restriction_caps_minor,
            disbursed_value_minor,
        }),
    }
}

/// One multiplier of an outcome-based investment, on the hundredths scale this
/// service holds every amount and rate on.
fn multiplier(unit: &str, kind: MultiplierKind, value_minor: i64) -> InvestmentMultiplierTerm {
    InvestmentMultiplierTerm {
        attestation_input_unit: unit.to_string(),
        kind,
        value_minor,
    }
}

/// One investment summary of `contract`, holding `investments` in the order the
/// contract lists them.
fn summary(
    contract: &str,
    investment_summary_id: &str,
    investments: Vec<ContractualInvestment>,
) -> ContractualInvestmentSummary {
    ContractualInvestmentSummary {
        contract_arn: contract.to_string(),
        investment_summary_id: investment_summary_id.to_string(),
        investment_name: format!("{investment_summary_id} outcomes"),
        // The summary's own type and ceiling are terms of the contract; no
        // assertion in this suite is about either, so the type recorded here is
        // the type of the investments the summary lists and no ceiling is
        // recorded. `ListContractualInvestmentSummaries`' own suite covers
        // what a summary reports for them.
        investment_type: investments
            .first()
            .map_or(INVESTMENT_TYPE_OUTCOME_BASED, |held| {
                held.investment_type()
            })
            .to_string(),
        max_allowed_disbursement: None,
        investments,
    }
}

/// Persist one private pricing contract, asserting the store took it.
fn record_contract(engine: &Arc<engine::InMemoryEngine>, arn: &str) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_private_pricing_contract(recorded_contract(arn)),
        "the store must take the contract {arn:?}"
    );
}

/// Persist one investment summary, asserting the store took it.
fn record_summary(engine: &Arc<engine::InMemoryEngine>, summary: &ContractualInvestmentSummary) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    assert!(
        state.record_contractual_investment_summary(summary.clone()),
        "the store must take the investment summary {:?} of {:?}",
        summary.investment_summary_id,
        summary.contract_arn
    );
}

/// Record one contract of the caller's account and the summaries under it.
fn seed(
    engine: &Arc<engine::InMemoryEngine>,
    arn: &str,
    summaries: &[ContractualInvestmentSummary],
) {
    record_contract(engine, arn);
    for summary in summaries {
        record_summary(engine, summary);
    }
}

/// The same ARN with the account segment replaced by `account_id`: the account
/// an ARN names is the fifth colon-separated segment, and it is what decides
/// whose contract — and whose investment terms — the record is.
fn contract_arn_of(account_id: &str, contract_id: &str) -> String {
    let mine = contract_arn(contract_id);
    let mut segments: Vec<&str> = mine.split(':').collect();
    assert!(
        segments.len() > 5 && segments[4] == caller_account_id(),
        "a contract ARN names the caller's account in its fifth segment, got {mine:?}"
    );
    segments[4] = account_id;
    segments.join(":")
}

/// The investment id one reported item carries, whichever union member it is.
fn investment_id(item: &Value) -> String {
    item["milestoneBasedInvestment"]["investmentId"]
        .as_str()
        .or_else(|| item["outcomeBasedInvestment"]["investmentId"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The investment ids a response reports, in the order it reports them.
fn ids(body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .map(|items| items.iter().map(investment_id).collect())
        .unwrap_or_default()
}

/// The investments `request` reports in one page, asserting the call succeeded.
async fn page(router: &MultiServiceRouter, case: &str, request: &Value) -> (Vec<String>, Value) {
    let (status, body) = list(router, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    (ids(&body), body)
}

/// The reported item for `id`, or a failure naming the case.
fn reported<'body>(body: &'body Value, case: &str, id: &str) -> &'body Value {
    body["items"]
        .as_array()
        .and_then(|items| items.iter().find(|item| investment_id(item) == id))
        .unwrap_or_else(|| panic!("case {case:?}: expected {id} among the items, got {body}"))
}

/// Walk `request` to the end, following only the tokens the read itself issues,
/// and report every investment it reported in order.
///
/// The loop is bounded by more pages than the seeded summary can fill, so a walk
/// that fails to advance fails the test instead of running forever.
async fn paged_walk(router: &MultiServiceRouter, case: &str, request: &Value) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..16 {
        let mut request = request.clone();
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let (status, body) = list(router, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for a page of {request}, got {status} {body}"
        );
        reported.extend(ids(&body));
        token = body["nextToken"].as_str().map(ToString::to_string);
        if token.is_none() {
            return reported;
        }
    }
    panic!("case {case:?}: the paged walk of {request} must end, got {reported:?}")
}

#[tokio::test]
async fn a_summary_with_no_recorded_investment_answers_the_empty_list() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("no-investments-yet");
    seed(&engine, &arn, &[summary(&arn, "sum-1", Vec::new())]);

    for (case, size) in [
        ("no page size", None),
        ("the smallest page size", Some(1)),
        ("the largest page size", Some(100)),
    ] {
        let mut request = json!({ "contractArn": arn, "investmentSummaryId": "sum-1" });
        if let Some(size) = size {
            request["maxResults"] = json!(size);
        }
        let (status, body) = list(&router, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body}"
        );
        assert_eq!(
            body["items"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: expected the required items member as an empty list, got {body}"
        );
        assert!(
            body.get("nextToken").is_none() || body["nextToken"].is_null(),
            "case {case:?}: a page that reported every investment carries no nextToken, got {body}"
        );
    }
}

/// One milestone-based row: what the store holds, and what the wire must then
/// carry for it.
struct MilestoneRow {
    case: &'static str,
    investment_id: &'static str,
    currency_code: &'static str,
    /// The investment's value, in minor units of that currency.
    value_minor: i64,
    /// The decimal string the modeled `Amount$currencyAmount` must carry for it.
    value_text: &'static str,
    disbursed_at: &'static str,
}

/// One multiplier row: the recorded term, and the `value`/`multiplierType` the
/// wire must carry for it.
struct MultiplierRow {
    unit: &'static str,
    kind: MultiplierKind,
    value_minor: i64,
    value_text: &'static str,
    multiplier_type: &'static str,
}

/// One outcome-based row, the same way.
struct OutcomeRow {
    case: &'static str,
    investment_id: &'static str,
    currency_code: &'static str,
    description: &'static str,
    window: (&'static str, &'static str),
    caps_minor: Vec<i64>,
    caps_text: Vec<String>,
    multipliers: Vec<MultiplierRow>,
    disbursed_minor: i64,
    disbursed_text: &'static str,
}

#[tokio::test]
async fn every_recorded_investment_is_reported_with_its_own_terms() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("has-both-kinds");

    // The milestone-based rows differ in currency, in the size of the amount
    // (one whose minor units are a whole number of units, one that is a
    // fraction of one) and in the instant of the disbursement.
    let milestones = vec![
        MilestoneRow {
            case: "a milestone investment of twenty-five thousand dollars",
            investment_id: "ms-1",
            currency_code: "USD",
            value_minor: 2_500_000,
            value_text: "25000.00",
            disbursed_at: "2024-04-01T00:00:00Z",
        },
        MilestoneRow {
            case: "a milestone investment of seven euros fifty",
            investment_id: "ms-2",
            currency_code: "EUR",
            value_minor: 750,
            value_text: "7.50",
            disbursed_at: "2025-11-30T23:59:59Z",
        },
    ];

    // The outcome-based rows differ in how many restrictions and multipliers
    // the investment carries — none at all (both members the model leaves
    // optional), one of each, and the modeled maximum number of restrictions
    // with both `MultiplierType`s — and in the width of the attestation window
    // (a single day, a year, a decade).
    let many_caps: Vec<i64> = (1..=MAX_INVESTMENT_RESTRICTIONS)
        .map(|index| i64::try_from(index).expect("the index fits") * 1_000)
        .collect();
    let many_caps_text: Vec<String> = (1..=MAX_INVESTMENT_RESTRICTIONS)
        .map(|index| format!("{}.00", index * 10))
        .collect();
    let outcomes = vec![
        OutcomeRow {
            case: "an outcome investment with no restriction and no multiplier",
            investment_id: "ob-1",
            currency_code: "USD",
            description: "migrate the first workload",
            window: ("2024-01-01T00:00:00Z", "2024-12-31T23:59:59Z"),
            caps_minor: Vec::new(),
            caps_text: Vec::new(),
            multipliers: Vec::new(),
            disbursed_minor: 0,
            disbursed_text: "0.00",
        },
        OutcomeRow {
            case: "an outcome investment with one restriction and one percentage multiplier",
            investment_id: "ob-2",
            currency_code: "GBP",
            description: "complete the one-day migration sprint",
            window: ("2025-07-01T00:00:00Z", "2025-07-01T23:59:59Z"),
            caps_minor: vec![50_025],
            caps_text: vec!["500.25".to_string()],
            multipliers: vec![MultiplierRow {
                unit: "migrated workloads",
                kind: MultiplierKind::Percentage,
                // Hundredths of one percent, so 1200 of them is the twelve
                // percent the wire states as a decimal string.
                value_minor: 1_200,
                value_text: "12.00",
                multiplier_type: "PERCENTAGE",
            }],
            disbursed_minor: 25_000,
            disbursed_text: "250.00",
        },
        OutcomeRow {
            case: "an outcome investment with the modeled maximum number of restrictions",
            investment_id: "ob-3",
            currency_code: "JPY",
            description: "certify engineers over the decade of the contract",
            window: ("2019-03-01T00:00:00Z", "2029-02-28T23:59:59Z"),
            caps_minor: many_caps.clone(),
            caps_text: many_caps_text.clone(),
            multipliers: vec![
                MultiplierRow {
                    unit: "certified engineers",
                    kind: MultiplierKind::CurrencyAmountPerUnit,
                    value_minor: 125,
                    value_text: "1.25",
                    multiplier_type: "CURRENCY_AMOUNT",
                },
                MultiplierRow {
                    unit: "training sessions",
                    kind: MultiplierKind::Percentage,
                    value_minor: 5_000,
                    value_text: "50.00",
                    multiplier_type: "PERCENTAGE",
                },
            ],
            disbursed_minor: 100_000_000,
            disbursed_text: "1000000.00",
        },
    ];

    let milestone_summary = summary(
        &arn,
        "ms-sum",
        milestones
            .iter()
            .map(|row| {
                milestone(
                    row.investment_id,
                    row.currency_code,
                    row.value_minor,
                    row.disbursed_at,
                )
            })
            .collect(),
    );
    let outcome_summary = summary(
        &arn,
        "ob-sum",
        outcomes
            .iter()
            .map(|row| {
                outcome(
                    row.investment_id,
                    row.currency_code,
                    row.description,
                    row.window,
                    row.caps_minor.clone(),
                    row.multipliers
                        .iter()
                        .map(|held| multiplier(held.unit, held.kind, held.value_minor))
                        .collect(),
                    row.disbursed_minor,
                )
            })
            .collect(),
    );

    // The two summaries cover both values the modeled `InvestmentType` enum
    // declares (`smithy_query(query="shape", shape="InvestmentType")`), and the
    // multiplier rows every value of `MultiplierType`.
    for declared in INVESTMENT_TYPE_VALUES {
        assert!(
            [&milestone_summary, &outcome_summary]
                .iter()
                .flat_map(|summary| summary.investments.iter())
                .any(|investment| investment.investment_type() == *declared),
            "the table must cover the modelled investment type {declared:?}"
        );
    }
    for declared in MULTIPLIER_TYPE_VALUES {
        assert!(
            outcomes
                .iter()
                .flat_map(|row| row.multipliers.iter())
                .any(|held| held.multiplier_type == *declared),
            "the table must cover the modelled multiplier type {declared:?}"
        );
    }
    seed(
        &engine,
        &arn,
        &[milestone_summary.clone(), outcome_summary.clone()],
    );

    // Each summary reports exactly its own investments, in the order the
    // contract lists them.
    let milestone_request = json!({ "contractArn": arn, "investmentSummaryId": "ms-sum" });
    let (reported_ids, milestone_body) =
        page(&router, "the milestone summary", &milestone_request).await;
    assert_eq!(
        reported_ids,
        milestones
            .iter()
            .map(|row| row.investment_id.to_string())
            .collect::<Vec<String>>(),
        "case \"the milestone summary\": expected exactly its own investments, in order, \
         got {milestone_body}"
    );

    for row in &milestones {
        let case = row.case;
        let item = reported(&milestone_body, case, row.investment_id);
        assert!(
            item.get("outcomeBasedInvestment").is_none_or(Value::is_null),
            "case {case:?}: a milestone-based investment is reported as that union member only, \
             got {item}"
        );
        let member = &item["milestoneBasedInvestment"];
        assert_eq!(
            (
                member["investmentValue"]["currencyCode"].as_str(),
                member["investmentValue"]["currencyAmount"].as_str(),
            ),
            (Some(row.currency_code), Some(row.value_text)),
            "case {case:?}: expected the recorded value in its own currency, got {item}"
        );
        assert_eq!(
            member["investmentDisbursedAt"].as_f64(),
            Some(secs(row.disbursed_at)),
            "case {case:?}: expected the recorded disbursement instant, got {item}"
        );
    }

    let outcome_request = json!({ "contractArn": arn, "investmentSummaryId": "ob-sum" });
    let (reported_ids, outcome_body) = page(&router, "the outcome summary", &outcome_request).await;
    assert_eq!(
        reported_ids,
        outcomes
            .iter()
            .map(|row| row.investment_id.to_string())
            .collect::<Vec<String>>(),
        "case \"the outcome summary\": expected exactly its own investments, in order, \
         got {outcome_body}"
    );

    for row in &outcomes {
        let case = row.case;
        let item = reported(&outcome_body, case, row.investment_id);
        assert!(
            item.get("milestoneBasedInvestment")
                .is_none_or(Value::is_null),
            "case {case:?}: an outcome-based investment is reported as that union member only, \
             got {item}"
        );
        let member = &item["outcomeBasedInvestment"];
        assert_eq!(
            member["outcomeDescription"].as_str(),
            Some(row.description),
            "case {case:?}: expected the recorded outcome description, got {item}"
        );
        assert_eq!(
            (
                member["attestationWindow"]["startDateInclusive"].as_f64(),
                member["attestationWindow"]["endDateInclusive"].as_f64(),
            ),
            (Some(secs(row.window.0)), Some(secs(row.window.1))),
            "case {case:?}: expected the recorded attestation window, got {item}"
        );
        assert_eq!(
            (
                member["disbursedValue"]["currencyCode"].as_str(),
                member["disbursedValue"]["currencyAmount"].as_str(),
            ),
            (Some(row.currency_code), Some(row.disbursed_text)),
            "case {case:?}: expected the recorded disbursed value, got {item}"
        );

        let restrictions: Vec<(String, String)> = member["investmentRestrictions"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry["amount"]["currencyCode"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                            entry["amount"]["currencyAmount"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            restrictions,
            row.caps_text
                .iter()
                .map(|text| (row.currency_code.to_string(), text.clone()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected the recorded restrictions in order, got {item}"
        );

        let multipliers: Vec<(String, String, String)> = member["investmentMultipliers"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| {
                        (
                            entry["investmentAttestationInputUnit"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                            entry["value"].as_str().unwrap_or_default().to_string(),
                            entry["multiplierType"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            multipliers,
            row.multipliers
                .iter()
                .map(|held| (
                    held.unit.to_string(),
                    held.value_text.to_string(),
                    held.multiplier_type.to_string()
                ))
                .collect::<Vec<(String, String, String)>>(),
            "case {case:?}: expected the recorded multipliers in order, got {item}"
        );

        if row.caps_minor.is_empty() {
            assert!(
                member
                    .get("investmentRestrictions")
                    .is_none_or(Value::is_null),
                "case {case:?}: an investment that records no restriction carries none, got {item}"
            );
        }
        if row.multipliers.is_empty() {
            assert!(
                member
                    .get("investmentMultipliers")
                    .is_none_or(Value::is_null),
                "case {case:?}: an investment that records no multiplier carries none, got {item}"
            );
        }
    }

    // The read writes nothing: a second call answers exactly what the first did.
    for (case, request, first) in [
        (
            "the milestone summary again",
            &milestone_request,
            &milestone_body,
        ),
        ("the outcome summary again", &outcome_request, &outcome_body),
    ] {
        let (_, repeated) = page(&router, case, request).await;
        assert_eq!(
            &repeated, first,
            "case {case:?}: a read must not change what a later caller sees, got {repeated}"
        );
    }
}

#[tokio::test]
async fn the_walk_reports_every_investment_exactly_once_at_every_page_size() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("five-investments");
    // Five investments, so the page sizes below cut the walk at every position:
    // one that divides the count, one that does not, one that takes the whole
    // summary at once, and none at all. The contract lists them in an order no
    // sorting of the ids would produce, so what the walk reports is the order
    // the record holds rather than one the read invented.
    let listed = ["three", "one", "five", "two", "four"];
    let stored = summary(
        &arn,
        "paged",
        listed
            .iter()
            .map(|id| milestone(id, "USD", 10_000, "2024-04-01T00:00:00Z"))
            .collect(),
    );
    seed(&engine, &arn, std::slice::from_ref(&stored));

    let request = json!({ "contractArn": arn, "investmentSummaryId": "paged" });
    let (whole, body) = page(&router, "the whole walk", &request).await;
    assert_eq!(
        whole,
        listed.map(ToString::to_string).to_vec(),
        "case \"the whole walk\": expected every stored investment once, in the order the \
         contract lists them, got {body}"
    );

    for (case, size) in [
        ("one investment a page", Some(1)),
        ("two investments a page", Some(2)),
        ("five investments a page", Some(5)),
        ("the largest page", Some(100)),
        ("no page size at all", None),
    ] {
        let mut sized = request.clone();
        if let Some(size) = size {
            sized["maxResults"] = json!(size);
        }
        let paged = paged_walk(&router, case, &sized).await;
        assert_eq!(
            paged, whole,
            "case {case:?}: expected the paged walk to report every investment exactly once and \
             in order, got {paged:?} against {whole:?}"
        );
    }

    // A page carries no more than the size the request asked for, and a page
    // that leaves investments behind carries a token for them.
    for (case, size) in [("one investment a page", 1_usize), ("two a page", 2)] {
        let mut sized = request.clone();
        sized["maxResults"] = json!(size);
        let (first, body) = page(&router, case, &sized).await;
        assert_eq!(
            first.len(),
            size,
            "case {case:?}: expected a page of {size}, got {body}"
        );
        assert!(
            body["nextToken"].as_str().is_some(),
            "case {case:?}: a page that left investments behind carries a nextToken, got {body}"
        );
    }
}

#[tokio::test]
async fn max_results_is_taken_at_its_published_bounds_and_refused_past_them() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("bounded");
    seed(
        &engine,
        &arn,
        &[summary(
            &arn,
            "bounded-sum",
            vec![milestone("only", "USD", 100, "2024-04-01T00:00:00Z")],
        )],
    );

    // The bounds the `maxResults` doc publishes: "Minimum value of 1, maximum
    // value of 100."
    for (case, size) in [("the minimum", 1), ("the maximum", 100)] {
        let (status, body) = list(
            &router,
            &json!({
                "contractArn": arn,
                "investmentSummaryId": "bounded-sum",
                "maxResults": size,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for a page size inside the published range, \
             got {status} {body}"
        );
    }
    for (case, size) in [("one below the minimum", 0), ("one past the maximum", 101)] {
        let (status, body) = list(
            &router,
            &json!({
                "contractArn": arn,
                "investmentSummaryId": "bounded-sum",
                "maxResults": size,
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a page size outside the published range to be refused, \
             got {status} {body}"
        );
    }
}

#[tokio::test]
async fn a_next_token_this_read_did_not_issue_is_refused() {
    let (router, engine) = standalone_emulator_with_engine();
    let first_contract = contract_arn("token-scope-one");
    let second_contract = contract_arn("token-scope-two");
    let investments = || {
        vec![
            milestone("first", "USD", 1_000, "2024-04-01T00:00:00Z"),
            milestone("second", "USD", 2_000, "2024-05-01T00:00:00Z"),
        ]
    };
    seed(
        &engine,
        &first_contract,
        &[
            summary(&first_contract, "walked", investments()),
            summary(&first_contract, "other-summary", investments()),
        ],
    );
    seed(
        &engine,
        &second_contract,
        &[summary(&second_contract, "walked", investments())],
    );

    // The walk's OWN first page, and the token it issued for the rest of it.
    let (first, body) = page(
        &router,
        "the walk's own first page",
        &json!({
            "contractArn": first_contract,
            "investmentSummaryId": "walked",
            "maxResults": 1,
        }),
    )
    .await;
    let own_token = body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a first page of two investments carries a nextToken, got {body}"))
        .to_string();

    // A cut point authenticated under this very store's key but minted for
    // ANOTHER of this service's paginated reads: a token of that walk, not of
    // this one.
    let another_reads_token = {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let state = state.lock();
        encode_page_token(&state.page_token_key(), "ListContracts", "first")
    };
    // One a caller assembled from the cut point it wants, with no authenticator
    // this store could have produced.
    let assembled = hex::encode("first".as_bytes());

    for (case, token) in [
        (
            "a token minted for another read of this service",
            another_reads_token,
        ),
        ("a cut point a caller assembled", assembled),
        ("text that is not a token at all", "notatoken".to_string()),
    ] {
        let (status, body) = list(
            &router,
            &json!({
                "contractArn": first_contract,
                "investmentSummaryId": "walked",
                "nextToken": token,
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {body}"
        );
        assert_eq!(
            message(&body),
            "nextToken is not a token this service issued",
            "case {case:?}: expected the refusal of a token this service did not issue, got {body}"
        );
        assert_eq!(
            body["fieldList"][0]["name"].as_str(),
            Some("nextToken"),
            "case {case:?}: expected the fieldList to name nextToken, got {body}"
        );
    }

    // This read's OWN token, offered for another sequence than the one it was
    // minted over: a cut point in that summary's investments and in no other.
    for (case, request, names) in [
        (
            "the token of another investment summary",
            json!({
                "contractArn": first_contract,
                "investmentSummaryId": "other-summary",
                "nextToken": own_token,
            }),
            "investment summary",
        ),
        (
            "the token of another contract",
            json!({
                "contractArn": second_contract,
                "investmentSummaryId": "walked",
                "nextToken": own_token,
            }),
            "contract",
        ),
    ] {
        let (status, body) = list(&router, &request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {body}"
        );
        assert_eq!(
            message(&body),
            format!("nextToken: the pagination token was issued for another {names}"),
            "case {case:?}: expected the refusal to name the sequence the token belongs to, \
             got {body}"
        );
    }

    // What the refusals kept: the walk's own token still resumes it, reporting
    // the investment the first page left behind.
    let (resumed, resumed_body) = page(
        &router,
        "the walk's own token",
        &json!({
            "contractArn": first_contract,
            "investmentSummaryId": "walked",
            "nextToken": own_token,
        }),
    )
    .await;
    assert_eq!(
        [first, resumed].concat(),
        vec!["first".to_string(), "second".to_string()],
        "case \"the walk's own token\": expected the two pages to report both investments in \
         order, got {resumed_body}"
    );
}

#[tokio::test]
async fn an_identifier_that_resolves_to_nothing_is_refused() {
    let (router, engine) = standalone_emulator_with_engine();
    let stored_contract = contract_arn("resolvable");
    seed(
        &engine,
        &stored_contract,
        &[summary(
            &stored_contract,
            "stored-sum",
            vec![outcome(
                "ob-1",
                "USD",
                "an outcome",
                ("2024-01-01T00:00:00Z", "2024-12-31T23:59:59Z"),
                Vec::new(),
                Vec::new(),
                100,
            )],
        )],
    );
    // A contract with no investment term at all: its summaries resolve to
    // nothing just as an unknown id under a seeded contract does.
    let bare_contract = contract_arn("no-terms");
    record_contract(&engine, &bare_contract);

    // Columns: case, the contract ARN, the summary id, and what the refusal
    // reports — the resource type, the id that resolved to nothing, and the
    // sentence the model documents for that error class.
    let unknown_contract = contract_arn("never-negotiated");
    let rows = [
        (
            "a contract ARN no contract is stored under",
            unknown_contract.clone(),
            "stored-sum".to_string(),
            "contract",
            unknown_contract.clone(),
            ARN_NOT_FOUND_MESSAGE.to_string(),
        ),
        (
            "a summary id the stored contract carries no summary under",
            stored_contract.clone(),
            "absent-sum".to_string(),
            "investmentsummary",
            "absent-sum".to_string(),
            "The specified investment summary in the request doesn't exist.".to_string(),
        ),
        (
            "a summary id of another contract",
            bare_contract.clone(),
            "stored-sum".to_string(),
            "investmentsummary",
            "stored-sum".to_string(),
            "The specified investment summary in the request doesn't exist.".to_string(),
        ),
    ];

    for (case, contract, summary_id, resource_type, resource_id, expected) in rows {
        let (status, body) = list(
            &router,
            &json!({ "contractArn": contract, "investmentSummaryId": summary_id }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException, got {status} {body}"
        );
        assert_eq!(
            (body["resourceId"].as_str(), body["resourceType"].as_str()),
            (Some(resource_id.as_str()), Some(resource_type)),
            "case {case:?}: expected the refusal to report what resolved to nothing, got {body}"
        );
        assert_eq!(
            message(&body),
            expected,
            "case {case:?}: expected the sentence the model documents for the error class, \
             got {body}"
        );
    }
}

#[tokio::test]
async fn a_contract_of_another_account_is_refused_before_the_store_is_consulted() {
    // The same request against two emulators: one whose store HOLDS the
    // contract and its investment summary under the foreign ARN, one whose
    // store holds neither. The existence of another account's investment term
    // is not observable through this API, so the two answers are identical.
    let foreign = contract_arn_of(OTHER_ACCOUNT_ID, "negotiated-elsewhere");
    let request = json!({ "contractArn": foreign, "investmentSummaryId": "sum-1" });

    let (empty_router, _empty_engine) = standalone_emulator_with_engine();
    let (holding_router, holding_engine) = standalone_emulator_with_engine();
    seed(
        &holding_engine,
        &foreign,
        &[summary(
            &foreign,
            "sum-1",
            vec![milestone("ms-1", "USD", 99_900, "2024-04-01T00:00:00Z")],
        )],
    );

    let (empty_status, empty_body) = list(&empty_router, &request).await;
    let (holding_status, holding_body) = list(&holding_router, &request).await;
    assert_eq!(
        (empty_status, error_code(&empty_body).as_str()),
        (403, "AccessDeniedException"),
        "case \"a store holding nothing under the foreign ARN\": expected 403 \
         AccessDeniedException, got {empty_status} {empty_body}"
    );
    assert_eq!(
        (holding_status, holding_body.clone()),
        (empty_status, empty_body.clone()),
        "case \"a store holding the foreign contract's terms\": expected the same answer as a \
         store holding nothing, got {holding_status} {holding_body}"
    );
    assert!(
        !message(&empty_body).contains("doesn't exist"),
        "case \"a store holding nothing under the foreign ARN\": the refusal says nothing about \
         existence, got {empty_body}"
    );
}
