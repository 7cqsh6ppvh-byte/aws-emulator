// SPDX-License-Identifier: CC0-1.0

//! `ListContracts`, end to end over the awsJson1_0 wire.
//!
//! Every assertion here is about ONE rule: `ListContracts` reports, from
//! persisted state, every private pricing contract the CALLER's account is an
//! eligible payer account of — the contracts whose ARN names that account —
//! ascending by ARN, each with its own recorded term, classification and
//! association state, paged by `maxResults`/`nextToken`, and it writes nothing.
//!
//! A private pricing contract is negotiated with Amazon Web Services outside
//! this API, so nothing in the emulator mints one: the agreements this
//! emulator's account holds are provisioned with its store, and THOSE are
//! asserted in `provisioned_private_pricing_contracts.rs`. This suite is about
//! what the read reports for the contracts a row records, so each case starts
//! from a store holding none of the provisioned agreements and puts its own
//! contracts in state directly (the same shared engine the router hands every
//! handler), like the Support charge suites. The rows differ along
//! everything the rule generalises over: the classification (every value the
//! model's `ContractType` enum declares, and none at all), the width of the term
//! (a single day, a year, a decade), whether the account holds the association
//! and whether it ever did, the account the ARN names, how many contracts are
//! stored, and the page size.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::{
    ASSOCIATION_STATUS_VALUES, CONTRACT_TYPE_VALUES,
};
use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, contract_arn, encode_page_token, PrivatePricingContract,
    ASSOCIATION_STATUS_ASSOCIATED, ASSOCIATION_STATUS_NOT_ASSOCIATED,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// A 12-digit account that is NOT the caller: the account whose contracts
/// belong to its own answer and to nobody else's.
pub(crate) const OTHER_ACCOUNT_ID: &str = "123456789012";

/// One router over ONE shared engine — what `core/router` builds in production,
/// so every call in a test observes the same state.
///
/// The agreements the store is provisioned with are dropped first: every case
/// below asserts the whole answer of the read, and what it asserts is the
/// contracts its own row recorded.
pub(crate) fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        state.lock().private_pricing_contracts.clear();
    }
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

/// One `ListContracts` call.
pub(crate) async fn list(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call(router, "ListContracts", request).await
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

/// An RFC 3339 UTC instant as the epoch seconds the modeled `Timestamp` carries
/// on the awsJson wire — read from the date text, so an expected bound is never
/// computed by the code under test.
pub(crate) fn secs(rfc3339: &str) -> f64 {
    DateTime::from_str(rfc3339, Format::DateTime)
        .unwrap_or_else(|error| panic!("{rfc3339:?} is an instant: {error}"))
        .as_secs_f64()
}

/// The same instant as the `SystemTime` the store holds.
pub(crate) fn at(rfc3339: &str) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs_f64(secs(rfc3339))
}

/// A contract of the caller's own account, recorded with the term and
/// classification the row names and no association yet.
pub(crate) fn eligible(
    contract_id: &str,
    term_start: &str,
    term_end: &str,
    contract_type: Option<&str>,
) -> PrivatePricingContract {
    PrivatePricingContract {
        arn: contract_arn(contract_id),
        term_start: at(term_start),
        term_end: at(term_end),
        contract_type: contract_type.map(str::to_string),
        associated: false,
        last_associated_at: None,
        // The document id, the investment accounts and the restrictions are
        // facts of the contract document, which `ListContracts` reports none of:
        // this suite is about what the listing reports, so the rows record a
        // contract with the document id its pages carry, one eligible
        // investment account and no restriction.
        contract_document_id: format!("doc-{contract_id}"),
        investment_accounts: vec![caller_account_id().to_string()],
        contract_restrictions: Vec::new(),
        // The legal entities on the contract document are reported by
        // `GetContractInformation`, not by the listing this suite is about, so a
        // row records none.
        legal_entities: Vec::new(),
    }
}

/// The same ARN with the account segment replaced by `account_id`: the account
/// an ARN names is the fifth colon-separated segment, and it is what decides
/// whose contract the record is.
pub(crate) fn contract_arn_of(account_id: &str, contract_id: &str) -> String {
    let mine = contract_arn(contract_id);
    let mut segments: Vec<&str> = mine.split(':').collect();
    assert!(
        segments.len() > 5 && segments[4] == caller_account_id(),
        "a contract ARN names the caller's account in its fifth segment, got {mine:?}"
    );
    segments[4] = account_id;
    segments.join(":")
}

/// Persist the contracts, asserting the store took each one.
pub(crate) fn record(engine: &Arc<engine::InMemoryEngine>, contracts: &[PrivatePricingContract]) {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    for contract in contracts {
        assert!(
            state.record_private_pricing_contract(contract.clone()),
            "the store must take the contract {:?}",
            contract.arn
        );
    }
}

/// The contract ARNs a response reports, in the order it reports them.
fn arns(body: &Value) -> Vec<String> {
    body["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["contractArn"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The contracts `request` reports in one page, asserting the call succeeded.
async fn page(router: &MultiServiceRouter, case: &str, request: &Value) -> (Vec<String>, Value) {
    let (status, body) = list(router, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    (arns(&body), body)
}

#[tokio::test]
async fn an_account_that_holds_no_contract_is_answered_the_empty_list() {
    let (router, _engine) = emulator();

    for (case, request) in [
        ("no page size", json!({})),
        ("the smallest page size", json!({ "maxResults": 1 })),
        ("the largest page size", json!({ "maxResults": 100 })),
    ] {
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
            "case {case:?}: a page that reported every contract carries no nextToken, got {body}"
        );
    }
}

#[tokio::test]
async fn every_recorded_contract_is_reported_with_its_own_term_type_and_association() {
    let (router, engine) = emulator();

    // The rows span the classification (every value the model's `ContractType`
    // enum declares — `smithy_query(query="shape", shape="ContractType")` —
    // and a contract whose classification is not recorded, which the model
    // leaves optional), the width of the term, and the two association states
    // with and without an association in the record's past.
    //
    // Columns: case, contract id, term start, term end, contract type,
    // whether the account holds the association, when it last took one, and the
    // `associationStatus` that follows.
    struct Row {
        case: &'static str,
        contract_id: &'static str,
        term_start: &'static str,
        term_end: &'static str,
        contract_type: Option<&'static str>,
        associated: bool,
        last_associated_at: Option<&'static str>,
        status: &'static str,
    }

    let rows: Vec<Row> = vec![
        Row {
            case: "a cross-service contract the account has associated",
            contract_id: "cross-service-2024",
            term_start: "2024-01-01T00:00:00Z",
            term_end: "2024-12-31T23:59:59Z",
            contract_type: Some("Cross-Service"),
            associated: true,
            last_associated_at: Some("2024-02-03T04:05:06Z"),
            status: ASSOCIATION_STATUS_ASSOCIATED,
        },
        Row {
            case: "a one-day service-specific contract the account never associated",
            contract_id: "service-specific-ec2",
            term_start: "2025-07-01T00:00:00Z",
            term_end: "2025-07-01T23:59:59Z",
            contract_type: Some("Service-Specific"),
            associated: false,
            last_associated_at: None,
            status: ASSOCIATION_STATUS_NOT_ASSOCIATED,
        },
        Row {
            case: "a decade-long other-arrangement contract associated and then disassociated",
            contract_id: "other-arrangement",
            term_start: "2019-03-01T00:00:00Z",
            term_end: "2029-02-28T23:59:59Z",
            contract_type: Some("Other"),
            associated: false,
            last_associated_at: Some("2020-01-01T00:00:00Z"),
            status: ASSOCIATION_STATUS_NOT_ASSOCIATED,
        },
        Row {
            case: "a contract whose classification is not recorded",
            contract_id: "untyped-addendum",
            term_start: "2026-06-15T12:00:00Z",
            term_end: "2027-06-14T12:00:00Z",
            contract_type: None,
            associated: true,
            last_associated_at: Some("2026-06-16T09:30:00Z"),
            status: ASSOCIATION_STATUS_ASSOCIATED,
        },
    ];

    // The classifications the rows cover are every one the model declares, so
    // no value of the enum goes untested.
    for declared in CONTRACT_TYPE_VALUES {
        assert!(
            rows.iter().any(|row| row.contract_type == Some(*declared)),
            "the table must cover the modelled contract type {declared:?}"
        );
    }
    for declared in ASSOCIATION_STATUS_VALUES {
        assert!(
            rows.iter().any(|row| row.status == *declared),
            "the table must cover the modelled association status {declared:?}"
        );
    }

    let stored: Vec<PrivatePricingContract> = rows
        .iter()
        .map(|row| {
            let mut contract = eligible(
                row.contract_id,
                row.term_start,
                row.term_end,
                row.contract_type,
            );
            contract.associated = row.associated;
            contract.last_associated_at = row.last_associated_at.map(at);
            contract
        })
        .collect();
    record(&engine, &stored);

    let (reported, body) = page(&router, "every recorded contract", &json!({})).await;
    let mut sorted: Vec<String> = rows
        .iter()
        .map(|row| contract_arn(row.contract_id))
        .collect();
    sorted.sort();
    assert_eq!(
        reported, sorted,
        "case \"every recorded contract\": expected every stored contract once, ascending by ARN, \
         got {reported:?}"
    );

    for row in &rows {
        let case = row.case;
        let arn = contract_arn(row.contract_id);
        let item = body["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["contractArn"].as_str() == Some(arn.as_str()))
            })
            .unwrap_or_else(|| panic!("case {case:?}: expected {arn} among the items, got {body}"));
        assert_eq!(
            (
                item["contractTerm"]["startDateInclusive"].as_f64(),
                item["contractTerm"]["endDateInclusive"].as_f64(),
            ),
            (Some(secs(row.term_start)), Some(secs(row.term_end))),
            "case {case:?}: expected the recorded term, got {item}"
        );
        assert_eq!(
            item["contractType"].as_str(),
            row.contract_type,
            "case {case:?}: expected the recorded classification, got {item}"
        );
        assert_eq!(
            item["associationStatus"].as_str(),
            Some(row.status),
            "case {case:?}: expected the status the record's association implies, got {item}"
        );
        assert_eq!(
            item["lastUpdatedAt"].as_f64(),
            row.last_associated_at.map(secs),
            "case {case:?}: expected the instant the account last associated the contract, \
             got {item}"
        );
    }

    // The read writes nothing: a second call answers exactly what the first did.
    let (again, repeated) = page(&router, "the same read again", &json!({})).await;
    assert_eq!(
        again, reported,
        "case \"the same read again\": a read must not change what a later caller sees, \
         got {repeated}"
    );
    assert_eq!(
        repeated, body,
        "case \"the same read again\": expected the same body, got {repeated}"
    );
}

#[tokio::test]
async fn only_contracts_of_the_callers_own_account_are_reported() {
    let (router, engine) = emulator();

    let mine = eligible(
        "mine",
        "2024-01-01T00:00:00Z",
        "2024-12-31T23:59:59Z",
        Some("Cross-Service"),
    );
    // A contract recorded against another account, whose ARN sorts both below
    // and above the caller's would-be entries, so an unscoped walk could not
    // hide behind the ordering.
    let rows = [
        ("another account's earlier contract", "aardvark-addendum"),
        ("another account's later contract", "zebra-addendum"),
    ];
    let foreign: Vec<PrivatePricingContract> = rows
        .iter()
        .map(|(_, id)| PrivatePricingContract {
            arn: contract_arn_of(OTHER_ACCOUNT_ID, id),
            ..eligible(id, "2023-01-01T00:00:00Z", "2023-12-31T23:59:59Z", Some("Other"))
        })
        .collect();
    record(&engine, &foreign);
    record(&engine, std::slice::from_ref(&mine));

    let (reported, body) = page(&router, "a store holding another account's contracts", &json!({}))
        .await;
    assert_eq!(
        reported,
        vec![mine.arn.clone()],
        "case \"a store holding another account's contracts\": expected only the caller's own \
         contract, got {body}"
    );
    for (case, id) in rows {
        let arn = contract_arn_of(OTHER_ACCOUNT_ID, id);
        assert!(
            !reported.contains(&arn),
            "case {case:?}: a contract of another account is reported to nobody, got {reported:?}"
        );
    }
}

/// Walk `request` to the end, following only the tokens the read itself issues,
/// and report every contract it reported in order.
///
/// The loop is bounded by more pages than the seeded store can fill, so a walk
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
        reported.extend(arns(&body));
        token = body["nextToken"].as_str().map(ToString::to_string);
        if token.is_none() {
            return reported;
        }
    }
    panic!("case {case:?}: the paged walk of {request} must end, got {reported:?}")
}

#[tokio::test]
async fn the_walk_reports_every_contract_exactly_once_at_every_page_size() {
    let (router, engine) = emulator();

    // Five contracts, so the page sizes below cut the walk at every position:
    // one that divides the count, one that does not, one that takes the whole
    // store at once, and none at all.
    let stored: Vec<PrivatePricingContract> = ["one", "two", "three", "four", "five"]
        .iter()
        .map(|id| {
            eligible(
                id,
                "2024-01-01T00:00:00Z",
                "2024-12-31T23:59:59Z",
                Some("Cross-Service"),
            )
        })
        .collect();
    record(&engine, &stored);

    let (whole, _) = page(&router, "the whole walk", &json!({})).await;
    let mut expected: Vec<String> = stored.iter().map(|contract| contract.arn.clone()).collect();
    expected.sort();
    assert_eq!(
        whole, expected,
        "case \"the whole walk\": expected every stored contract once, ascending by ARN, \
         got {whole:?}"
    );

    for (case, request) in [
        ("one contract a page", json!({ "maxResults": 1 })),
        ("two contracts a page", json!({ "maxResults": 2 })),
        ("five contracts a page", json!({ "maxResults": 5 })),
        ("the largest page", json!({ "maxResults": 100 })),
        ("no page size at all", json!({})),
    ] {
        let paged = paged_walk(&router, case, &request).await;
        assert_eq!(
            paged, whole,
            "case {case:?}: expected the paged walk to report every contract exactly once and \
             in order, got {paged:?} against {whole:?}"
        );
    }

    // A page carries no more than the size the request asked for, and a page
    // that leaves contracts behind carries a token for them.
    for (case, size) in [("one contract a page", 1_usize), ("two contracts a page", 2)] {
        let (first, body) = page(&router, case, &json!({ "maxResults": size })).await;
        assert_eq!(
            first.len(),
            size,
            "case {case:?}: expected a page of {size}, got {body}"
        );
        assert!(
            body["nextToken"].as_str().is_some(),
            "case {case:?}: a page that left contracts behind carries a nextToken, got {body}"
        );
    }
}

#[tokio::test]
async fn max_results_is_taken_at_its_published_bounds_and_refused_past_them() {
    let (router, engine) = emulator();
    record(
        &engine,
        &[eligible(
            "bounded",
            "2024-01-01T00:00:00Z",
            "2024-12-31T23:59:59Z",
            Some("Other"),
        )],
    );

    // The bounds the `maxResults` doc publishes: "Minimum value of 1, maximum
    // value of 100."
    for (case, size) in [("the minimum", 1), ("the maximum", 100)] {
        let (status, body) = list(&router, &json!({ "maxResults": size })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 for a page size inside the published range, \
             got {status} {body}"
        );
    }
    for (case, size) in [("one below the minimum", 0), ("one past the maximum", 101)] {
        let (status, body) = list(&router, &json!({ "maxResults": size })).await;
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
    let (router, engine) = emulator();
    let stored: Vec<PrivatePricingContract> = ["first", "second"]
        .iter()
        .map(|id| {
            eligible(
                id,
                "2024-01-01T00:00:00Z",
                "2024-12-31T23:59:59Z",
                Some("Other"),
            )
        })
        .collect();
    record(&engine, &stored);

    // A cut point authenticated under this very store's key but minted for
    // ANOTHER of this service's paginated reads: a token of that walk, not of
    // this one.
    let another_reads_token = {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let state = state.lock();
        encode_page_token(
            &state.page_token_key(),
            "ListBillingViews",
            &stored[0].arn,
        )
    };
    // One a caller assembled from the cut point it wants, with no
    // authenticator this store could have produced.
    let assembled = hex::encode(stored[0].arn.as_bytes());

    for (case, token) in [
        ("a token minted for another read of this service", another_reads_token),
        ("a cut point a caller assembled", assembled),
        ("text that is not a token at all", "notatoken".to_string()),
    ] {
        let (status, body) = list(&router, &json!({ "nextToken": token })).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some("nextToken is not a token this service issued"),
            "case {case:?}: expected the refusal of a token this service did not issue, got {body}"
        );
        assert_eq!(
            body["fieldList"][0]["name"].as_str(),
            Some("nextToken"),
            "case {case:?}: expected the fieldList to name nextToken, got {body}"
        );
    }

    // What the refusals kept: the walk's OWN token still resumes it, reporting
    // the contract the first page left behind.
    let (first, body) = page(&router, "the walk's own first page", &json!({ "maxResults": 1 })).await;
    let token = body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a first page of two contracts carries a nextToken, got {body}"))
        .to_string();
    let (resumed, resumed_body) = page(
        &router,
        "the walk's own token",
        &json!({ "nextToken": token }),
    )
    .await;
    let mut expected: Vec<String> = stored.iter().map(|contract| contract.arn.clone()).collect();
    expected.sort();
    assert_eq!(
        [first, resumed].concat(),
        expected,
        "case \"the walk's own token\": expected the two pages to report both contracts in order, \
         got {resumed_body}"
    );
}

#[tokio::test]
async fn the_reported_status_follows_the_recorded_association() {
    let (router, engine) = emulator();

    let contract = eligible(
        "moving-association",
        "2024-01-01T00:00:00Z",
        "2024-12-31T23:59:59Z",
        Some("Cross-Service"),
    );
    record(&engine, std::slice::from_ref(&contract));

    // Columns: case, whether the record holds the association, when the account
    // last took one, and what the read must then report.
    struct Row {
        case: &'static str,
        associated: bool,
        last_associated_at: Option<&'static str>,
        status: &'static str,
        reported_at: Option<&'static str>,
    }

    let rows: Vec<Row> = vec![
        Row {
            case: "never associated",
            associated: false,
            last_associated_at: None,
            status: ASSOCIATION_STATUS_NOT_ASSOCIATED,
            reported_at: None,
        },
        Row {
            case: "associated",
            associated: true,
            last_associated_at: Some("2024-03-04T05:06:07Z"),
            status: ASSOCIATION_STATUS_ASSOCIATED,
            reported_at: Some("2024-03-04T05:06:07Z"),
        },
        Row {
            case: "disassociated again, the association it had still dated",
            associated: false,
            last_associated_at: Some("2024-03-04T05:06:07Z"),
            status: ASSOCIATION_STATUS_NOT_ASSOCIATED,
            reported_at: Some("2024-03-04T05:06:07Z"),
        },
        Row {
            case: "associated a second time, later",
            associated: true,
            last_associated_at: Some("2024-09-10T11:12:13Z"),
            status: ASSOCIATION_STATUS_ASSOCIATED,
            reported_at: Some("2024-09-10T11:12:13Z"),
        },
    ];

    for row in rows {
        let case = row.case;
        let mut moved = contract.clone();
        moved.associated = row.associated;
        moved.last_associated_at = row.last_associated_at.map(at);
        record(&engine, std::slice::from_ref(&moved));

        let (_, body) = page(&router, case, &json!({})).await;
        let item = &body["items"][0];
        assert_eq!(
            item["associationStatus"].as_str(),
            Some(row.status),
            "case {case:?}: expected the status the record's association implies, got {body}"
        );
        assert_eq!(
            item["lastUpdatedAt"].as_f64(),
            row.reported_at.map(secs),
            "case {case:?}: expected the instant the account last associated the contract, \
             got {body}"
        );
    }
}
