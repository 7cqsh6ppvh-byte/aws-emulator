// SPDX-License-Identifier: CC0-1.0

//! `ListContractualInvestmentSummaries`, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about ONE rule: `ListContractualInvestmentSummaries`
//! reports, from persisted state, the investment summaries recorded under the
//! ONE contract the request names — each with the terms the contract recorded
//! for it (its id, its name, its `InvestmentType` and the ceiling on what it
//! can disburse, rendered from the minor units this service holds money in and
//! absent when the contract states none, and nothing of the investments inside
//! it) — ascending by investment summary id, paged by `maxResults`/`nextToken`,
//! and it writes nothing. A `contractArn` outside the caller's account is
//! refused before the store is consulted, and one that resolves to no contract
//! is refused with the modeled 404 rather than served an empty page.
//!
//! A contract and its investment terms are negotiated with Amazon Web Services
//! outside this API, so nothing in the emulator mints one and the store is
//! empty on a fresh emulator: like the contract, investment and attestation
//! suites, the table below puts the contracts and their summaries in state
//! directly (the same shared engine the router hands every handler) and then
//! asserts what the API reports for them. The rows differ along everything the
//! rule generalises over: every value of `InvestmentType` the model declares,
//! a summary with a ceiling and one with none, the currency and the size of a
//! ceiling, the length of a summary's name up to the modeled maximum, how many
//! investments a summary holds (none, one, several), the order the summaries
//! were recorded in against the order they are reported in, which contract the
//! request names, and the page size.
//!
//! The harness (`call`, `standalone_emulator_with_engine`, …) is the one
//! `billing_views.rs` owns.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::INVESTMENT_TYPE_VALUES;
use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, contract_arn, encode_page_token, ContractualInvestment,
    ContractualInvestmentSummary, ContractualInvestmentTerms, InvestmentDisbursementCeiling,
    MilestoneBasedTerms, OutcomeBasedTerms, PrivatePricingContract, ARN_NOT_FOUND_MESSAGE,
    CONTRACT_RESOURCE_TYPE, INVESTMENT_TYPE_MILESTONE_BASED, INVESTMENT_TYPE_OUTCOME_BASED,
};
use service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, standalone_emulator_with_engine};
use crate::rejection_fidelity::message;

/// A 12-digit account that is NOT the caller: the account whose contracts — and
/// whose investment summaries — belong to its own answer and to nobody else's.
const OTHER_ACCOUNT_ID: &str = "123456789012";

/// The contract id printed on the document of every contract these cases
/// record. A fact of the contract, carried because the record holds it; no read
/// here reports it.
const DOCUMENT_ID: &str = "CTR-7781204";

/// An account eligible to receive investments under the recorded contracts.
const INVESTMENT_ACCOUNT: &str = "111122223333";

/// The longest a summary's name may be: the modeled `InvestmentSummary$
/// investmentName` `@length` (max 400), from
/// `smithy_query(query="shape", shape="InvestmentSummary")`.
const MAX_INVESTMENT_NAME: usize = 400;

/// The members the modeled `InvestmentSummary` declares, from that same shape —
/// what one reported summary may carry and nothing besides.
const INVESTMENT_SUMMARY_MEMBERS: &[&str] = &[
    "investmentSummaryId",
    "investmentName",
    "investmentType",
    "maxAllowedInvestmentDisbursementValue",
];

/// One `ListContractualInvestmentSummaries` call.
async fn list(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "ListContractualInvestmentSummaries", request).await
}

/// An instant the store holds, as whole seconds after the epoch — a fact of a
/// recorded investment term, which no read in this suite reports.
fn at(epoch_secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(epoch_secs)
}

/// A contract of the caller's own account, recorded under `contract_arn`.
fn recorded_contract(arn: &str) -> PrivatePricingContract {
    PrivatePricingContract {
        arn: arn.to_string(),
        term_start: at(1_704_067_200),
        term_end: at(1_798_761_600),
        contract_type: Some("Cross-Service".to_string()),
        associated: true,
        last_associated_at: Some(at(1_706_928_306)),
        contract_document_id: DOCUMENT_ID.to_string(),
        investment_accounts: vec![INVESTMENT_ACCOUNT.to_string()],
        contract_restrictions: Vec::new(),
        // The legal entities on the contract document, which a summary listing
        // reports nothing of.
        legal_entities: Vec::new(),
    }
}

/// One milestone-based investment inside a summary, as the store holds it. This
/// read reports no investment DETAIL, so what the investment's terms say does
/// not matter here — only that the summary is the parent of some.
fn milestone(investment_id: &str) -> ContractualInvestment {
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: "USD".to_string(),
        terms: ContractualInvestmentTerms::MilestoneBased(MilestoneBasedTerms {
            investment_value_minor: 25_000,
            disbursed_at: at(1_711_929_600),
        }),
    }
}

/// One outcome-based investment inside a summary, as the store holds it.
fn outcome(investment_id: &str) -> ContractualInvestment {
    ContractualInvestment {
        investment_id: investment_id.to_string(),
        currency_code: "USD".to_string(),
        terms: ContractualInvestmentTerms::OutcomeBased(OutcomeBasedTerms {
            outcome_description: "a migrated workload".to_string(),
            attestation_window_start: at(1_704_067_200),
            attestation_window_end: at(1_735_689_599),
            multipliers: Vec::new(),
            restriction_caps_minor: Vec::new(),
            disbursed_value_minor: 0,
        }),
    }
}

/// One row of the table: the summary the contract records, and what the wire
/// must then carry for it.
struct Row {
    case: &'static str,
    summary_id: &'static str,
    investment_name: String,
    /// The `InvestmentType` the contract recorded for the summary.
    investment_type: &'static str,
    /// The ceiling the contract puts on the summary, as the currency and the
    /// minor units the store holds it in, paired with the decimal string the
    /// modeled `Amount$currencyAmount` must carry for it — or `None` for a
    /// summary the contract states no ceiling for.
    ceiling: Option<(&'static str, i64, &'static str)>,
    /// The investments the summary is the parent of.
    investments: Vec<ContractualInvestment>,
}

/// The summaries one contract records, in the order they are RECORDED — which
/// is not the order they are reported in, so the reported order is the store's
/// and not the one the recording happened to take.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an outcome-based summary with a ceiling",
            summary_id: "migration-outcomes",
            investment_name: "Migration outcomes".to_string(),
            investment_type: INVESTMENT_TYPE_OUTCOME_BASED,
            ceiling: Some(("USD", 1_234_567, "12345.67")),
            investments: vec![outcome("ob-1"), outcome("ob-2"), milestone("ms-9")],
        },
        Row {
            case: "a milestone-based summary with a ceiling in another currency",
            summary_id: "Build_Credits_01",
            investment_name: "Build credits".to_string(),
            investment_type: INVESTMENT_TYPE_MILESTONE_BASED,
            ceiling: Some(("EUR", 50, "0.50")),
            investments: vec![milestone("ms-1")],
        },
        Row {
            case: "a summary the contract puts no ceiling on",
            summary_id: "unbounded-summary",
            investment_name: "Unbounded outcomes".to_string(),
            investment_type: INVESTMENT_TYPE_OUTCOME_BASED,
            ceiling: None,
            investments: vec![outcome("ob-3")],
        },
        Row {
            case: "a summary with no investment recorded under it, and a large ceiling",
            summary_id: "A",
            investment_name: "Not yet negotiated".to_string(),
            investment_type: INVESTMENT_TYPE_MILESTONE_BASED,
            ceiling: Some(("GBP", 987_654_321, "9876543.21")),
            investments: Vec::new(),
        },
        Row {
            case: "a summary whose name is the longest the model allows",
            summary_id: "long-name",
            investment_name: "n".repeat(MAX_INVESTMENT_NAME),
            investment_type: INVESTMENT_TYPE_OUTCOME_BASED,
            ceiling: None,
            investments: vec![outcome("ob-4"), milestone("ms-4")],
        },
    ]
}

/// One row as the store holds it, under the contract `contract`.
fn recorded_summary(row: &Row, contract: &str) -> ContractualInvestmentSummary {
    ContractualInvestmentSummary {
        contract_arn: contract.to_string(),
        investment_summary_id: row.summary_id.to_string(),
        investment_name: row.investment_name.clone(),
        investment_type: row.investment_type.to_string(),
        max_allowed_disbursement: row.ceiling.map(|(currency_code, value_minor, _)| {
            InvestmentDisbursementCeiling {
                currency_code: currency_code.to_string(),
                value_minor,
            }
        }),
        investments: row.investments.clone(),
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
fn record_summary(engine: &Arc<engine::InMemoryEngine>, summary: ContractualInvestmentSummary) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    let named = summary.investment_summary_id.clone();
    assert!(
        state.record_contractual_investment_summary(summary),
        "the store must take the investment summary {named:?}"
    );
}

/// Record one contract of the caller's account and the summaries under it.
fn seed(
    engine: &Arc<engine::InMemoryEngine>,
    arn: &str,
    summaries: Vec<ContractualInvestmentSummary>,
) {
    record_contract(engine, arn);
    for summary in summaries {
        record_summary(engine, summary);
    }
}

/// A summary of `contract` holding one investment, for the cases that only need
/// a summary to exist under a given id.
fn plain_summary(contract: &str, summary_id: &str) -> ContractualInvestmentSummary {
    ContractualInvestmentSummary {
        contract_arn: contract.to_string(),
        investment_summary_id: summary_id.to_string(),
        investment_name: format!("{summary_id} outcomes"),
        investment_type: INVESTMENT_TYPE_OUTCOME_BASED.to_string(),
        max_allowed_disbursement: None,
        investments: vec![outcome("ob-1")],
    }
}

/// The same ARN with the account segment replaced by `account_id`: the account
/// an ARN names is the fifth colon-separated segment, and it is what decides
/// whose contract — and whose investment summaries — the record is.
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

/// The summary ids a response reports, in the order it reports them.
fn ids(body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item["investmentSummaryId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One page, asserting the call succeeded.
async fn page(router: &MultiServiceRouter, case: &str, request: &Value) -> (Vec<String>, Value) {
    let (status, body) = list(router, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    (ids(&body), body)
}

/// The reported item for `summary_id`, or a failure naming the case.
fn reported<'body>(body: &'body Value, case: &str, summary_id: &str) -> &'body Value {
    body["items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["investmentSummaryId"].as_str() == Some(summary_id))
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected {summary_id} among the items, got {body}")
        })
}

/// Walk `request` to the end, following only the tokens the read itself issues,
/// and report every summary it reported in order.
///
/// The loop is bounded by more pages than the seeded contract can fill, so a
/// walk that fails to advance fails the test instead of running forever.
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
async fn every_recorded_term_of_a_summary_is_reported_and_nothing_else_is() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("recorded-terms");
    let table = rows();
    seed(
        &engine,
        &arn,
        table
            .iter()
            .map(|row| recorded_summary(row, &arn))
            .collect(),
    );

    // The table covers every `InvestmentType` the model declares
    // (`INVESTMENT_TYPE_VALUES` in `ops::types`), so no value of it is reported
    // by a rule only one value was tried against.
    for value in INVESTMENT_TYPE_VALUES {
        assert!(
            table.iter().any(|row| row.investment_type == *value),
            "the table must record a summary of every modeled InvestmentType, {value:?} is missing"
        );
    }

    let (_, body) = page(
        &router,
        "every recorded summary",
        &json!({ "contractArn": arn, "maxResults": 100 }),
    )
    .await;

    for row in &table {
        let item = reported(&body, row.case, row.summary_id);
        assert_eq!(
            item["investmentName"].as_str(),
            Some(row.investment_name.as_str()),
            "case {:?}: expected the recorded investment name, got {item}",
            row.case
        );
        assert_eq!(
            item["investmentType"].as_str(),
            Some(row.investment_type),
            "case {:?}: expected the recorded InvestmentType, got {item}",
            row.case
        );
        match row.ceiling {
            Some((currency_code, _, currency_amount)) => assert_eq!(
                item["maxAllowedInvestmentDisbursementValue"],
                json!({ "currencyCode": currency_code, "currencyAmount": currency_amount }),
                "case {:?}: expected the recorded ceiling rendered from its minor units, \
                 got {item}",
                row.case
            ),
            None => assert!(
                item.get("maxAllowedInvestmentDisbursementValue")
                    .is_none_or(Value::is_null),
                "case {:?}: a summary the contract puts no ceiling on reports none, got {item}",
                row.case
            ),
        }
        // "It does not provide investment details": one reported summary
        // carries the modeled members of `InvestmentSummary` and nothing of the
        // investments inside it.
        let unmodeled: Vec<&String> = item
            .as_object()
            .map(|members| {
                members
                    .keys()
                    .filter(|member| !INVESTMENT_SUMMARY_MEMBERS.contains(&member.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            unmodeled.is_empty(),
            "case {:?}: expected only the modeled members of InvestmentSummary, got {unmodeled:?} \
             in {item}",
            row.case
        );
    }

    // Reported ascending by investment summary id, whatever order the
    // summaries were recorded in.
    let mut expected: Vec<String> = table
        .iter()
        .map(|row| row.summary_id.to_string())
        .collect();
    expected.sort();
    assert_eq!(
        ids(&body),
        expected,
        "case \"every recorded summary\": expected every summary once, ascending by id, got {body}"
    );
}

#[tokio::test]
async fn a_contract_with_no_recorded_summary_answers_the_empty_list() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("no-summaries-yet");
    record_contract(&engine, &arn);

    for (case, size) in [
        ("no page size", None),
        ("the smallest page size", Some(1)),
        ("the largest page size", Some(100)),
    ] {
        let mut request = json!({ "contractArn": arn });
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
            "case {case:?}: a page that reported every summary carries no nextToken, got {body}"
        );
    }
}

#[tokio::test]
async fn the_walk_reports_every_summary_exactly_once_at_every_page_size() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("five-summaries");
    // Five summaries, so the page sizes below cut the walk at every position:
    // one that divides the count, one that does not, one that takes every
    // summary at once, and none at all.
    let recorded = ["three", "one", "five", "two", "four"];
    seed(
        &engine,
        &arn,
        recorded
            .iter()
            .map(|summary_id| plain_summary(&arn, summary_id))
            .collect(),
    );

    let request = json!({ "contractArn": arn });
    let (whole, body) = page(&router, "the whole walk", &request).await;
    let mut expected: Vec<String> = recorded.map(ToString::to_string).to_vec();
    expected.sort();
    assert_eq!(
        whole, expected,
        "case \"the whole walk\": expected every recorded summary once, ascending by id, \
         got {body}"
    );

    for (case, size) in [
        ("one summary a page", Some(1)),
        ("two summaries a page", Some(2)),
        ("five summaries a page", Some(5)),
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
            "case {case:?}: expected the paged walk to report every summary exactly once and in \
             order, got {paged:?} against {whole:?}"
        );
    }

    // A page carries no more than the size the request asked for, and a page
    // that leaves summaries behind carries a token for them.
    for (case, size) in [("one summary a page", 1_usize), ("two a page", 2)] {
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
            "case {case:?}: a page that left summaries behind carries a nextToken, got {body}"
        );
    }
}

#[tokio::test]
async fn max_results_is_taken_at_its_published_bounds_and_refused_past_them() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("bounded-summaries");
    seed(&engine, &arn, vec![plain_summary(&arn, "only-sum")]);

    // The bounds the `maxResults` doc publishes: "Minimum value of 1, maximum
    // value of 100."
    for (case, size) in [("the minimum", 1), ("the maximum", 100)] {
        let request = json!({ "contractArn": arn, "maxResults": size });
        let (status, body) = list(&router, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for a page size inside the published range, \
             got {status} {body}"
        );
    }
    for (case, size) in [("one below the minimum", 0), ("one past the maximum", 101)] {
        let request = json!({ "contractArn": arn, "maxResults": size });
        let (status, body) = list(&router, &request).await;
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
    let first_contract = contract_arn("summary-token-one");
    let second_contract = contract_arn("summary-token-two");
    seed(
        &engine,
        &first_contract,
        vec![
            plain_summary(&first_contract, "first"),
            plain_summary(&first_contract, "second"),
        ],
    );
    seed(
        &engine,
        &second_contract,
        vec![
            plain_summary(&second_contract, "first"),
            plain_summary(&second_contract, "second"),
        ],
    );

    // The walk's OWN first page, and the token it issued for the rest of it.
    let (first, body) = page(
        &router,
        "the walk's own first page",
        &json!({ "contractArn": first_contract, "maxResults": 1 }),
    )
    .await;
    let own_token = body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a first page of two summaries carries a nextToken, got {body}"))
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
        let request = json!({ "contractArn": first_contract, "nextToken": token });
        let (status, body) = list(&router, &request).await;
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

    // This read's OWN token, offered for another contract than the one it was
    // minted over: a cut point in THAT contract's summaries and in no other.
    let (status, body) = list(
        &router,
        &json!({ "contractArn": second_contract, "nextToken": own_token }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case \"the token of another contract\": expected 400 ValidationException, \
         got {status} {body}"
    );
    assert_eq!(
        message(&body),
        "nextToken: the pagination token was issued for another contract",
        "case \"the token of another contract\": expected the refusal to name the sequence the \
         token belongs to, got {body}"
    );

    // What the refusals kept: the walk's own token still resumes it, reporting
    // the summary the first page left behind.
    let (resumed, resumed_body) = page(
        &router,
        "the walk's own token",
        &json!({ "contractArn": first_contract, "nextToken": own_token }),
    )
    .await;
    assert_eq!(
        [first, resumed].concat(),
        vec!["first".to_string(), "second".to_string()],
        "case \"the walk's own token\": expected the two pages to report both summaries in order, \
         got {resumed_body}"
    );
}

#[tokio::test]
async fn a_contract_arn_that_resolves_to_nothing_is_refused() {
    let (router, engine) = standalone_emulator_with_engine();
    let stored_contract = contract_arn("resolvable-summaries");
    seed(
        &engine,
        &stored_contract,
        vec![plain_summary(&stored_contract, "stored-sum")],
    );

    for (case, arn) in [
        (
            "a contract ARN no contract is stored under",
            contract_arn("never-negotiated"),
        ),
        (
            "a contract ARN differing from a stored one only in its resource id",
            contract_arn("resolvable-summaries-2"),
        ),
    ] {
        let (status, body) = list(&router, &json!({ "contractArn": arn })).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException, got {status} {body}"
        );
        assert_eq!(
            (body["resourceId"].as_str(), body["resourceType"].as_str()),
            (Some(arn.as_str()), Some(CONTRACT_RESOURCE_TYPE)),
            "case {case:?}: expected the refusal to report what resolved to nothing, got {body}"
        );
        assert_eq!(
            message(&body),
            ARN_NOT_FOUND_MESSAGE,
            "case {case:?}: expected the sentence the model documents for the error class, \
             got {body}"
        );
    }
}

#[tokio::test]
async fn a_contract_of_another_account_is_refused_before_the_store_is_consulted() {
    // The same request against two emulators: one whose store HOLDS the
    // contract and its investment summaries under the foreign ARN, one whose
    // store holds neither. The existence of another account's investment term
    // is not observable through this API, so the two answers are identical.
    let foreign = contract_arn_of(OTHER_ACCOUNT_ID, "negotiated-elsewhere");
    let request = json!({ "contractArn": foreign });

    let (empty_router, _empty_engine) = standalone_emulator_with_engine();
    let (holding_router, holding_engine) = standalone_emulator_with_engine();
    seed(
        &holding_engine,
        &foreign,
        vec![plain_summary(&foreign, "sum-1")],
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
        "case \"a store holding the foreign contract's summaries\": expected the same answer as a \
         store holding nothing, got {holding_status} {holding_body}"
    );
    assert!(
        !message(&empty_body).contains("doesn't exist"),
        "case \"a store holding nothing under the foreign ARN\": the refusal says nothing about \
         existence, got {empty_body}"
    );
}

#[tokio::test]
async fn reading_the_summaries_changes_nothing_a_later_caller_sees() {
    let (router, engine) = standalone_emulator_with_engine();
    let arn = contract_arn("pure-read");
    let table = rows();
    seed(
        &engine,
        &arn,
        table
            .iter()
            .map(|row| recorded_summary(row, &arn))
            .collect(),
    );
    let held = |engine: &Arc<engine::InMemoryEngine>| {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let state = state.lock();
        state
            .contractual_investment_summaries_of(&arn)
            .map(|(_, summary)| summary.clone())
            .collect::<Vec<ContractualInvestmentSummary>>()
    };
    let before = held(&engine);

    for (case, request) in [
        ("the whole walk", json!({ "contractArn": arn })),
        (
            "one summary a page",
            json!({ "contractArn": arn, "maxResults": 1 }),
        ),
    ] {
        let (_, first) = page(&router, case, &request).await;
        let (_, repeated) = page(&router, case, &request).await;
        assert_eq!(
            first, repeated,
            "case {case:?}: a read must not change what a later caller sees, got {repeated}"
        );
    }

    assert_eq!(
        held(&engine),
        before,
        "case \"the stored summaries\": a read writes nothing to the store"
    );
}
