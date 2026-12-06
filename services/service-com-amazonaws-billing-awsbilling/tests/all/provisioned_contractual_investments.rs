// SPDX-License-Identifier: CC0-1.0

//! The investment terms the private pricing agreements this emulator's account
//! holds award, end to end over the awsJson1_0 wire and with NO in-process
//! seeding.
//!
//! Every assertion here is about ONE rule: a resource Amazon Web Services
//! provisions for an account outside this API — a term negotiated into a private
//! pricing agreement, which no operation of this service mints — exists in that
//! account's state from the moment the state is created, so a read reports it on
//! a fresh emulator without any prior call and every other operation of the
//! plane resolves the identifier it hands out. Nothing below writes an
//! investment term: each case boots an emulator and asks it, exactly as a client
//! does, and what it asserts the wire reports is compared against the records
//! the store holds.
//!
//! The cases differ along everything the rule generalises over: both values of
//! the model's `InvestmentType`, a summary with a disbursement ceiling and one
//! with none, two currencies, both values of `MultiplierType`, an outcome
//! attested through multipliers and one attested as a monetary amount, an
//! agreement that awards several summaries and one that awards none, a summary
//! of several investments and one of a single investment, every page size a walk
//! can take, and the three halves of the plane that resolve an investment
//! summary id (the summary listing, the investment listing, and a submission
//! against one of its investments).
//!
//! What the summaries a suite RECORDS — rather than the provisioned ones —
//! report is asserted in `contractual_investment_summaries.rs`,
//! `contractual_investments.rs` and `contractual_investment_attestations.rs`.
//!
//! The harness (`call`, `standalone_emulator_with_engine`, …) is the one
//! `billing_views.rs` owns.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::{
    INVESTMENT_ATTESTATION_STATUS_VALUES, INVESTMENT_TYPE_VALUES, MULTIPLIER_TYPE_VALUES,
};
use service_com_amazonaws_billing_awsbilling::state::{
    amount, ContractualInvestment, ContractualInvestmentSummary, ContractualInvestmentTerms,
    PrivatePricingContract, INVESTMENT_SUMMARY_RESOURCE_TYPE, INVESTMENT_TYPE_MILESTONE_BASED,
    INVESTMENT_TYPE_OUTCOME_BASED,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, standalone_emulator_with_engine};

/// The private pricing agreements the store holds, ascending by ARN — the
/// provisioned records every answer below is compared against.
fn stored_contracts(engine: &Arc<engine::InMemoryEngine>) -> Vec<PrivatePricingContract> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state.private_pricing_contracts.values().cloned().collect()
}

/// The investment summaries the store holds for one agreement, in the order a
/// read of them reports them.
fn stored_summaries(
    engine: &Arc<engine::InMemoryEngine>,
    contract_arn: &str,
) -> Vec<ContractualInvestmentSummary> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state
        .contractual_investment_summaries_of(contract_arn)
        .map(|(_, summary)| summary.clone())
        .collect()
}

/// An instant as the epoch seconds the modeled `Timestamp` carries on this
/// protocol.
fn secs(at: SystemTime) -> f64 {
    at.duration_since(UNIX_EPOCH)
        .expect("a provisioned instant is after the epoch")
        .as_secs_f64()
}

/// The items a paginated response reports, in the order it reports them.
fn items(body: &Value) -> Vec<Value> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the required items member must be a list, got {body}"))
        .clone()
}

/// One `ListContractualInvestmentSummaries` page, asserting the call succeeded.
async fn summary_page(router: &MultiServiceRouter, case: &str, request: &Value) -> Value {
    let (status, body) = call(router, "ListContractualInvestmentSummaries", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    body
}

/// One `ListContractualInvestments` page, asserting the call succeeded.
async fn investment_page(router: &MultiServiceRouter, case: &str, request: &Value) -> Value {
    let (status, body) = call(router, "ListContractualInvestments", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    body
}

/// The summary ids a summary page reports, in order.
fn summary_ids(body: &Value) -> Vec<String> {
    items(body)
        .iter()
        .map(|item| {
            item["investmentSummaryId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The investment ids an investment page reports, in order — whichever union
/// member each one is reported as.
fn investment_ids(body: &Value) -> Vec<String> {
    items(body)
        .iter()
        .map(|item| {
            item["milestoneBasedInvestment"]["investmentId"]
                .as_str()
                .or_else(|| item["outcomeBasedInvestment"]["investmentId"].as_str())
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_fresh_emulator_reports_every_summary_its_agreements_award() {
    let (router, engine) = standalone_emulator_with_engine();

    let contracts = stored_contracts(&engine);
    assert!(
        !contracts.is_empty(),
        "the account holds its negotiated agreements before its first call, so this case has an \
         agreement to read the terms of"
    );

    let mut types: BTreeSet<String> = BTreeSet::new();
    let mut with_a_ceiling = 0usize;
    let mut without_a_ceiling = 0usize;
    let mut awarded = 0usize;
    for contract in &contracts {
        let case = contract.arn.clone();
        let held = stored_summaries(&engine, &contract.arn);
        let body = summary_page(&router, &case, &json!({ "contractArn": contract.arn })).await;
        awarded += held.len();

        // Every reported summary is one the store holds under this very
        // agreement, projected member by member: the answer is computed from
        // persisted state, not assembled for the request.
        assert_eq!(
            summary_ids(&body),
            held.iter()
                .map(|summary| summary.investment_summary_id.clone())
                .collect::<Vec<String>>(),
            "case {case:?}: expected every summary the store holds for this agreement once, \
             ascending by summary id, got {body}"
        );
        for (item, summary) in items(&body).iter().zip(held.iter()) {
            let case = format!("{case} {}", summary.investment_summary_id);
            assert_eq!(
                item["investmentName"].as_str(),
                Some(summary.investment_name.as_str()),
                "case {case:?}: expected the recorded summary name, got {item}"
            );
            assert_eq!(
                item["investmentType"].as_str(),
                Some(summary.investment_type.as_str()),
                "case {case:?}: expected the recorded investment type, got {item}"
            );
            assert!(
                INVESTMENT_TYPE_VALUES.contains(&summary.investment_type.as_str()),
                "case {case:?}: expected a type the model declares, got {:?}",
                summary.investment_type
            );
            types.insert(summary.investment_type.clone());
            match &summary.max_allowed_disbursement {
                Some(ceiling) => {
                    with_a_ceiling += 1;
                    assert_eq!(
                        (
                            item["maxAllowedInvestmentDisbursementValue"]["currencyCode"].as_str(),
                            item["maxAllowedInvestmentDisbursementValue"]["currencyAmount"]
                                .as_str(),
                        ),
                        (
                            Some(ceiling.currency_code.as_str()),
                            Some(amount(ceiling.value_minor).as_str()),
                        ),
                        "case {case:?}: expected the recorded ceiling in its own currency, \
                         got {item}"
                    );
                }
                None => {
                    without_a_ceiling += 1;
                    assert!(
                        item.get("maxAllowedInvestmentDisbursementValue")
                            .is_none_or(Value::is_null),
                        "case {case:?}: a summary the agreement states no ceiling for carries \
                         none, got {item}"
                    );
                }
            }
        }
    }

    assert!(
        awarded > 0,
        "an agreement's investment terms are negotiated with it, so a fresh emulator must award \
         at least one summary, got {awarded}"
    );
    // The provisioning spans what the model admits of a summary, so no part of
    // this surface is one a client can never observe. The list of types is the
    // model's own (`smithy_query(query="shape", shape="InvestmentType")`,
    // re-exported as INVESTMENT_TYPE_VALUES).
    for declared in INVESTMENT_TYPE_VALUES {
        assert!(
            types.contains(*declared),
            "expected a provisioned summary of the modelled investment type {declared:?}, \
             got {types:?}"
        );
    }
    assert!(
        with_a_ceiling > 0 && without_a_ceiling > 0,
        "expected both a summary with a disbursement ceiling and one with none, got \
         {with_a_ceiling} with and {without_a_ceiling} without"
    );

    // The read writes nothing: asked again, the emulator answers exactly what
    // it answered, and the store holds exactly what it held.
    let first = contracts[0].arn.clone();
    let before = stored_summaries(&engine, &first);
    let body = summary_page(&router, "the same read again", &json!({ "contractArn": first })).await;
    let again = summary_page(&router, "the same read again", &json!({ "contractArn": first })).await;
    assert_eq!(
        again, body,
        "case \"the same read again\": a read must not change what a later caller sees, got {again}"
    );
    assert_eq!(
        stored_summaries(&engine, &first),
        before,
        "case \"the same read again\": a read must leave the store as it found it"
    );
}

/// Walk `operation` to the end of `request`, following only the tokens the read
/// itself issues, and report every id it reported in order.
///
/// The loop is bounded by more pages than the walk can hold at a page of one, so
/// a walk that fails to advance fails the test instead of running forever.
async fn paged_walk(
    router: &MultiServiceRouter,
    operation: &str,
    case: &str,
    request: &Value,
    ids: fn(&Value) -> Vec<String>,
    pages: usize,
) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..=pages {
        let mut request = request.clone();
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let (status, body) = call(router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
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
async fn the_provisioned_summaries_and_investments_page_at_every_page_size() {
    let (router, engine) = standalone_emulator_with_engine();

    // The agreement awarding the most summaries, so the walk below has a page
    // boundary to cross.
    let contracts = stored_contracts(&engine);
    let (contract_arn, held) = contracts
        .iter()
        .map(|contract| {
            (
                contract.arn.clone(),
                stored_summaries(&engine, &contract.arn),
            )
        })
        .max_by_key(|(_, held)| held.len())
        .expect("the account holds provisioned agreements");
    assert!(
        held.len() > 1,
        "one provisioned agreement must award more than one summary, so a walk of them has a \
         page boundary, got {}",
        held.len()
    );

    let whole: Vec<String> = held
        .iter()
        .map(|summary| summary.investment_summary_id.clone())
        .collect();
    let mut ascending = whole.clone();
    ascending.sort();
    assert_eq!(
        whole, ascending,
        "case \"the whole walk\": expected the summaries ascending by summary id, got {whole:?}"
    );

    // Page sizes spanning the walk: one summary a page, every size up to the
    // count, one past it, the largest the model admits, and none at all.
    let count = whole.len();
    let mut sizes: Vec<usize> = (1..=count + 1).collect();
    sizes.push(100);
    for size in sizes {
        let case = format!("{size} summaries a page");
        let request = json!({ "contractArn": contract_arn, "maxResults": size });
        let walked = paged_walk(
            &router,
            "ListContractualInvestmentSummaries",
            &case,
            &request,
            summary_ids,
            count + 1,
        )
        .await;
        assert_eq!(
            walked, whole,
            "case {case:?}: expected the paged walk to report every summary exactly once and in \
             order, got {walked:?} against {whole:?}"
        );
        let first = summary_page(&router, &case, &request).await;
        assert_eq!(
            summary_ids(&first).len(),
            size.min(count),
            "case {case:?}: expected a page of at most {size}, got {first}"
        );
        assert_eq!(
            first["nextToken"].as_str().is_some(),
            size < count,
            "case {case:?}: a page carries a nextToken exactly when it left summaries behind, \
             got {first}"
        );
    }
    let omitted = paged_walk(
        &router,
        "ListContractualInvestmentSummaries",
        "no page size at all",
        &json!({ "contractArn": contract_arn }),
        summary_ids,
        count + 1,
    )
    .await;
    assert_eq!(
        omitted, whole,
        "case \"no page size at all\": expected the same walk, got {omitted:?}"
    );

    // And the investments inside each of those summaries page the same way,
    // including the summary that holds several of them.
    let mut several = 0usize;
    for summary in &held {
        let investments: Vec<String> = summary
            .investments
            .iter()
            .map(|investment| investment.investment_id.clone())
            .collect();
        several += usize::from(investments.len() > 1);
        let inside = investments.len();
        for size in 1..=inside + 1 {
            let case = format!("{} at {size} investments a page", summary.investment_summary_id);
            let walked = paged_walk(
                &router,
                "ListContractualInvestments",
                &case,
                &json!({
                    "contractArn": contract_arn,
                    "investmentSummaryId": summary.investment_summary_id,
                    "maxResults": size,
                }),
                investment_ids,
                inside + 1,
            )
            .await;
            assert_eq!(
                walked, investments,
                "case {case:?}: expected the paged walk to report every investment exactly once \
                 and in the order the agreement lists them, got {walked:?} against {investments:?}"
            );
        }
    }
    assert!(
        several > 0,
        "one provisioned summary must award more than one investment, so a walk of them has a \
         page boundary too"
    );
}

#[tokio::test]
async fn every_provisioned_investment_reports_the_terms_of_the_agreement_it_is_in() {
    let (router, engine) = standalone_emulator_with_engine();

    let now = secs(SystemTime::now());
    let mut multiplier_types: BTreeSet<String> = BTreeSet::new();
    let mut currencies: BTreeSet<String> = BTreeSet::new();
    let mut without_a_multiplier = 0usize;
    let mut reported = 0usize;
    for contract in &stored_contracts(&engine) {
        for summary in stored_summaries(&engine, &contract.arn) {
            let case = format!("{} {}", contract.arn, summary.investment_summary_id);
            let body = investment_page(
                &router,
                &case,
                &json!({
                    "contractArn": contract.arn,
                    "investmentSummaryId": summary.investment_summary_id,
                }),
            )
            .await;
            assert_eq!(
                investment_ids(&body),
                summary
                    .investments
                    .iter()
                    .map(|investment| investment.investment_id.clone())
                    .collect::<Vec<String>>(),
                "case {case:?}: expected exactly the investments the store holds under this \
                 summary, in order, got {body}"
            );

            for (item, investment) in items(&body).iter().zip(summary.investments.iter()) {
                let case = format!("{case} {}", investment.investment_id);
                reported += 1;
                currencies.insert(investment.currency_code.clone());
                match &investment.terms {
                    ContractualInvestmentTerms::MilestoneBased(terms) => {
                        assert_eq!(
                            summary.investment_type, INVESTMENT_TYPE_MILESTONE_BASED,
                            "case {case:?}: a summary is the type of the investments it awards"
                        );
                        let member = &item["milestoneBasedInvestment"];
                        assert_eq!(
                            (
                                member["investmentValue"]["currencyCode"].as_str(),
                                member["investmentValue"]["currencyAmount"].as_str(),
                            ),
                            (
                                Some(investment.currency_code.as_str()),
                                Some(amount(terms.investment_value_minor).as_str()),
                            ),
                            "case {case:?}: expected the recorded value in its own currency, \
                             got {item}"
                        );
                        assert_eq!(
                            member["investmentDisbursedAt"].as_f64(),
                            Some(secs(terms.disbursed_at)),
                            "case {case:?}: expected the recorded disbursement instant, got {item}"
                        );
                        // A term of the agreement is scheduled inside the
                        // agreement's own term.
                        assert!(
                            (secs(contract.term_start)..=secs(contract.term_end))
                                .contains(&secs(terms.disbursed_at)),
                            "case {case:?}: expected a disbursement inside the agreement's term \
                             {} .. {}, got {}",
                            secs(contract.term_start),
                            secs(contract.term_end),
                            secs(terms.disbursed_at)
                        );
                    }
                    ContractualInvestmentTerms::OutcomeBased(terms) => {
                        assert_eq!(
                            summary.investment_type, INVESTMENT_TYPE_OUTCOME_BASED,
                            "case {case:?}: a summary is the type of the investments it awards"
                        );
                        let member = &item["outcomeBasedInvestment"];
                        assert_eq!(
                            member["outcomeDescription"].as_str(),
                            Some(terms.outcome_description.as_str()),
                            "case {case:?}: expected the recorded outcome description, got {item}"
                        );
                        assert_eq!(
                            (
                                member["attestationWindow"]["startDateInclusive"].as_f64(),
                                member["attestationWindow"]["endDateInclusive"].as_f64(),
                            ),
                            (
                                Some(secs(terms.attestation_window_start)),
                                Some(secs(terms.attestation_window_end)),
                            ),
                            "case {case:?}: expected the recorded attestation window, got {item}"
                        );
                        // The window an outcome can be attested in is read off
                        // the agreement's own term, so it covers the emulator's
                        // present. Both bounds are months wide, so no case here
                        // depends on how fast the host runs.
                        assert_eq!(
                            (
                                secs(terms.attestation_window_start),
                                secs(terms.attestation_window_end),
                            ),
                            (secs(contract.term_start), secs(contract.term_end)),
                            "case {case:?}: expected a window read off the agreement's own term"
                        );
                        assert!(
                            (secs(terms.attestation_window_start)
                                ..=secs(terms.attestation_window_end))
                                .contains(&now),
                            "case {case:?}: expected a window covering the present ({now}), got {} \
                             .. {}",
                            secs(terms.attestation_window_start),
                            secs(terms.attestation_window_end)
                        );
                        // Nothing has been attested on a fresh emulator, and an
                        // outcome is disbursed by the review of an attestation,
                        // so nothing has been disbursed against it.
                        assert_eq!(
                            (
                                member["disbursedValue"]["currencyCode"].as_str(),
                                member["disbursedValue"]["currencyAmount"].as_str(),
                            ),
                            (Some(investment.currency_code.as_str()), Some("0.00")),
                            "case {case:?}: expected nothing disbursed before anything was \
                             attested, got {item}"
                        );
                        without_a_multiplier += usize::from(terms.multipliers.is_empty());

                        let multipliers: Vec<(String, String, String)> = member
                            ["investmentMultipliers"]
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
                            terms
                                .multipliers
                                .iter()
                                .map(|held| (
                                    held.attestation_input_unit.clone(),
                                    amount(held.value_minor),
                                    held.kind.wire_value().to_string(),
                                ))
                                .collect::<Vec<(String, String, String)>>(),
                            "case {case:?}: expected the recorded multipliers in order, got {item}"
                        );
                        for (_, _, kind) in &multipliers {
                            assert!(
                                MULTIPLIER_TYPE_VALUES.contains(&kind.as_str()),
                                "case {case:?}: expected a multiplier type the model declares, \
                                 got {kind:?}"
                            );
                            multiplier_types.insert(kind.clone());
                        }

                        let restrictions: Vec<String> = member["investmentRestrictions"]
                            .as_array()
                            .map(|entries| {
                                entries
                                    .iter()
                                    .map(|entry| {
                                        entry["amount"]["currencyAmount"]
                                            .as_str()
                                            .unwrap_or_default()
                                            .to_string()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        assert_eq!(
                            restrictions,
                            terms
                                .restriction_caps_minor
                                .iter()
                                .map(|cap| amount(*cap))
                                .collect::<Vec<String>>(),
                            "case {case:?}: expected the recorded restrictions in order, got {item}"
                        );
                    }
                }
            }
        }
    }

    assert!(
        reported > 0,
        "a fresh emulator must award at least one investment, got {reported}"
    );
    // The provisioning spans what the model admits of an investment term: both
    // multiplier types (`smithy_query(query="shape", shape="MultiplierType")`,
    // re-exported as MULTIPLIER_TYPE_VALUES), an outcome with no multiplier at
    // all, and more than one currency.
    for declared in MULTIPLIER_TYPE_VALUES {
        assert!(
            multiplier_types.contains(*declared),
            "expected a provisioned multiplier of the modelled type {declared:?}, \
             got {multiplier_types:?}"
        );
    }
    assert!(
        without_a_multiplier > 0,
        "expected a provisioned outcome with no multiplier, which is attested as a monetary \
         amount, got none"
    );
    assert!(
        currencies.len() > 1,
        "expected the provisioned awards to span more than one currency, got {currencies:?}"
    );
}

/// The executive approver a submission names — required, and read only after the
/// contract and the investment it names have resolved.
fn approver() -> Value {
    json!({
        "name": "Dana Reyes",
        "title": "Chief Financial Officer",
        "email": "dana.reyes@example.com",
    })
}

/// The monetary amount a submission against an outcome with NO multiplier
/// attests, as the modeled `Amount$currencyAmount` decimal string and on the
/// minor-unit scale the service holds it on.
const ATTESTED_AMOUNT: (&str, i64) = ("2500.00", 250_000);

/// The volume a submission attests for one unit the agreement defines a
/// multiplier for, in both renderings — a count of input units for a
/// `CURRENCY_AMOUNT` multiplier and a monetary value for a `PERCENTAGE` one.
/// Well inside every cap the provisioning records.
const ATTESTED_VOLUME: (&str, i64) = ("4.00", 400);

/// The quantity, or the monetary amount, that attests `investment` under its own
/// recorded terms: an outcome with multipliers is attested as one quantity per
/// unit the agreement defines a multiplier for, and one with none as a monetary
/// amount directly.
fn attestation_value(investment: &ContractualInvestment) -> Value {
    let attests_quantities = investment
        .outcome_terms()
        .is_some_and(|terms| !terms.multipliers.is_empty());
    if !attests_quantities {
        return json!({
            "attestationAmount": {
                "currencyCode": investment.currency_code,
                "currencyAmount": ATTESTED_AMOUNT.0,
            },
        });
    }
    json!({
        "attestationQuantities": investment
            .outcome_terms()
            .map(|terms| terms
                .multipliers
                .iter()
                .map(|multiplier| json!({
                    "attestationUnit": multiplier.attestation_input_unit,
                    "attestationVolume": ATTESTED_VOLUME.0,
                }))
                .collect::<Vec<Value>>())
            .unwrap_or_default(),
    })
}

/// The value, in minor units, that `attestation_value` claims under
/// `investment`'s own recorded terms — the conversion the agreement's own
/// multipliers make of the attested volume, so the case asserts what the
/// submission is worth rather than repeating a literal.
fn claimed_minor(investment: &ContractualInvestment) -> i64 {
    match investment.outcome_terms() {
        None => 0,
        Some(terms) if terms.multipliers.is_empty() => ATTESTED_AMOUNT.1,
        Some(terms) => terms
            .multipliers
            .iter()
            .map(|multiplier| multiplier.applied_to(ATTESTED_VOLUME.1))
            .sum(),
    }
}

#[tokio::test]
async fn an_outcome_a_provisioned_agreement_awards_can_be_attested_and_is_then_reported() {
    let (router, engine) = standalone_emulator_with_engine();

    let mut attested = 0usize;
    let mut refused_milestones = 0usize;
    for contract in &stored_contracts(&engine) {
        // Every submission against the agreement, and what each one claims.
        let mut submitted: Vec<(String, String, String, i64)> = Vec::new();
        for summary in stored_summaries(&engine, &contract.arn) {
            for investment in &summary.investments {
                let case = format!(
                    "{} {} {}",
                    contract.arn, summary.investment_summary_id, investment.investment_id
                );
                let request = json!({
                    "contractArn": contract.arn,
                    // The id printed on the agreement document, which the
                    // account is handed outside this API and the store holds.
                    "contractDocumentId": contract.contract_document_id,
                    "investmentSummaryId": summary.investment_summary_id,
                    "investmentId": investment.investment_id,
                    "approverDetails": approver(),
                    "attestationDetails": { "attestationValue": attestation_value(investment) },
                });
                let (status, body) =
                    call(&router, "CreateContractualInvestmentAttestation", &request).await;

                // Only an outcome-based award is claimed by an attestation; a
                // milestone-based one is disbursed on the agreement's own
                // schedule, so a submission against it is refused on the
                // investment it names.
                if investment.outcome_terms().is_none() {
                    refused_milestones += 1;
                    assert_eq!(
                        (status, error_code(&body).as_str()),
                        (400, "ValidationException"),
                        "case {case:?}: expected a milestone-based award to refuse a submission, \
                         got {status} {body}"
                    );
                    continue;
                }

                assert_eq!(
                    status, 200,
                    "case {case:?}: expected a provisioned outcome to accept a submission, \
                     got {status} {body}"
                );
                let attestation_id = body["attestationId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected a minted attestation id, got {body}")
                    })
                    .to_string();
                attested += 1;
                submitted.push((
                    attestation_id,
                    summary.investment_summary_id.clone(),
                    investment.investment_id.clone(),
                    claimed_minor(investment),
                ));
            }
        }

        // Each submission is reported by the listing of the agreement's
        // attestations, against the very investment it was submitted for: the
        // identifier the summary listing hands out resolves everywhere.
        if submitted.is_empty() {
            continue;
        }
        let case = format!("{} attestations", contract.arn);
        let body = {
            let (status, body) = call(
                &router,
                "ListContractualInvestmentAttestations",
                &json!({ "contractArn": contract.arn }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} {body}"
            );
            body
        };
        for (attestation_id, investment_summary_id, investment_id, claimed) in &submitted {
            let item = items(&body)
                .into_iter()
                .find(|item| item["attestationId"].as_str() == Some(attestation_id.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected the submitted attestation {attestation_id} to be \
                         reported, got {body}"
                    )
                });
            assert_eq!(
                (
                    item["investmentSummaryId"].as_str(),
                    item["investmentId"].as_str(),
                ),
                (
                    Some(investment_summary_id.as_str()),
                    Some(investment_id.as_str()),
                ),
                "case {case:?}: expected the attestation to name the investment it was submitted \
                 against, got {item}"
            );
            assert_eq!(
                item["attestedValue"]["currencyAmount"].as_str(),
                Some(amount(*claimed).as_str()),
                "case {case:?}: expected the value the recorded terms make of the submission, \
                 got {item}"
            );
            assert!(
                item["attestationStatus"]
                    .as_str()
                    .is_some_and(|status| INVESTMENT_ATTESTATION_STATUS_VALUES.contains(&status)),
                "case {case:?}: expected a status the model declares, got {item}"
            );
            // The two facts the ATTESTED INVESTMENT carries are read back from
            // the agreement's recorded terms, so they say what the provisioning
            // records.
            let held = stored_summaries(&engine, &contract.arn)
                .into_iter()
                .find(|summary| &summary.investment_summary_id == investment_summary_id)
                .expect("the attested summary is still recorded");
            assert_eq!(
                item["investmentName"].as_str(),
                Some(held.investment_name.as_str()),
                "case {case:?}: expected the recorded summary name, got {item}"
            );
            let outcome = held
                .investment(investment_id)
                .and_then(ContractualInvestment::outcome_terms)
                .expect("the attested investment is an outcome the agreement awards");
            assert_eq!(
                item["outcomeDescription"].as_str(),
                Some(outcome.outcome_description.as_str()),
                "case {case:?}: expected the recorded outcome description, got {item}"
            );
        }
    }

    assert!(
        attested > 0,
        "a provisioned outcome must be attestable, so this case must have submitted at least one \
         attestation, got {attested}"
    );
    assert!(
        refused_milestones > 0,
        "the provisioning must award a milestone-based investment too, so a submission against \
         one is refused rather than accepted, got {refused_milestones}"
    );
}

#[tokio::test]
async fn an_agreement_that_awards_no_investment_reports_the_empty_list() {
    let (router, engine) = standalone_emulator_with_engine();

    // Not every negotiated agreement writes an investment into itself, so the
    // empty answer the required `items` member carries stays observable.
    let barren: Vec<PrivatePricingContract> = stored_contracts(&engine)
        .into_iter()
        .filter(|contract| stored_summaries(&engine, &contract.arn).is_empty())
        .collect();
    assert!(
        !barren.is_empty(),
        "one provisioned agreement must award no investment term, so the empty page is an answer \
         a client can observe"
    );

    for contract in &barren {
        let case = contract.arn.clone();
        let body = summary_page(&router, &case, &json!({ "contractArn": contract.arn })).await;
        assert_eq!(
            items(&body),
            Vec::<Value>::new(),
            "case {case:?}: expected the empty list for an agreement that awards nothing, \
             got {body}"
        );
        assert!(
            body.get("nextToken").is_none_or(Value::is_null),
            "case {case:?}: a page that left nothing behind carries no nextToken, got {body}"
        );

        // And the investments of a summary it does not award do not resolve: an
        // identifier nothing is recorded under is refused rather than served an
        // empty page.
        let (status, body) = call(
            &router,
            "ListContractualInvestments",
            &json!({
                "contractArn": contract.arn,
                "investmentSummaryId": "summary-nothing-awarded",
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 for a summary the agreement does not award, \
             got {status} {body}"
        );
        assert_eq!(
            body["resourceType"].as_str(),
            Some(INVESTMENT_SUMMARY_RESOURCE_TYPE),
            "case {case:?}: expected the refusal to name the investment summary, got {body}"
        );
    }
}
