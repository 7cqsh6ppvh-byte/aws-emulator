// SPDX-License-Identifier: CC0-1.0

//! The private pricing agreements this emulator's account holds, end to end
//! over the awsJson1_0 wire and with NO in-process seeding.
//!
//! Every assertion here is about ONE rule: a resource Amazon Web Services
//! provisions for an account outside this API — a negotiated private pricing
//! agreement, which no operation of this service mints — exists in that
//! account's state from the moment the state is created, so a read reports it
//! on a fresh emulator without any prior call, and every other operation of the
//! plane resolves its ARN. Nothing below writes to state: each case boots an
//! emulator and asks it, exactly as a client does.
//!
//! The cases differ along everything the rule generalises over: every
//! classification the model's `ContractType` declares, every page size a walk
//! can take (one contract a page, a size that divides the count, one larger
//! than it, none at all), the two readings of a term bound (its inclusive start
//! and its inclusive end), and the two halves of the plane that resolve a
//! contract ARN (the listing, and a submission against the contract).
//!
//! What the agreements a row records — rather than the provisioned ones —
//! report is asserted in `private_pricing_contracts.rs`.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::{
    ASSOCIATION_STATUS_VALUES, CONTRACT_TYPE_VALUES,
};
use service_com_amazonaws_billing_awsbilling::state::{
    caller_account_id, PrivatePricingContract, ASSOCIATION_STATUS_NOT_ASSOCIATED,
    CONTRACT_RESOURCE_TYPE, INVESTMENT_SUMMARY_RESOURCE_TYPE,
};
use service_com_amazonaws_billing_awsbilling::{ComAmazonawsBillingAwsbillingState, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// One router over ONE shared engine — what `core/router` builds in production.
/// The store is left exactly as the emulator created it.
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

/// One `ListContracts` page, asserting the call succeeded.
async fn page(router: &MultiServiceRouter, case: &str, request: &Value) -> Value {
    let (status, body) = call(router, "ListContracts", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {request}, got {status} {body}"
    );
    body
}

/// The contract summaries a response reports, in the order it reports them.
fn items(body: &Value) -> Vec<Value> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("the required items member must be a list, got {body}"))
        .clone()
}

/// The contract ARNs a response reports, in the order it reports them.
fn arns(body: &Value) -> Vec<String> {
    items(body)
        .iter()
        .map(|item| item["contractArn"].as_str().unwrap_or_default().to_string())
        .collect()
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

/// The contracts the store holds, ascending by ARN — the persisted records the
/// wire answers are compared against.
fn stored(engine: &Arc<engine::InMemoryEngine>) -> Vec<PrivatePricingContract> {
    let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
    let state = state.lock();
    state.private_pricing_contracts.values().cloned().collect()
}

/// An epoch-seconds instant as the RFC 3339 UTC text the modeled `Timestamp`
/// renders, so a date's own civil-calendar position is read rather than
/// recomputed.
fn rendered(secs: f64) -> String {
    DateTime::from_secs_f64(secs)
        .fmt(Format::DateTime)
        .unwrap_or_else(|error| panic!("{secs} is an instant: {error}"))
}

/// Seconds since the epoch, now.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64()
}

/// The two ends of a reported `contractTerm`, in epoch seconds.
fn term(item: &Value) -> (f64, f64) {
    let start = item["contractTerm"]["startDateInclusive"]
        .as_f64()
        .unwrap_or_else(|| panic!("the required term start must be an instant, got {item}"));
    let end = item["contractTerm"]["endDateInclusive"]
        .as_f64()
        .unwrap_or_else(|| panic!("the required term end must be an instant, got {item}"));
    (start, end)
}

/// The characters the modeled `ArnString` pattern admits in a contract ARN's
/// resource id (`^arn:aws[a-z-]*:billing::[0-9]{12}:contract/[a-zA-Z0-9_\+=\.\@-]{0,70}[a-zA-Z0-9]$`,
/// from `ContractSummary$contractArn`).
const RESOURCE_ID_CHARACTERS: &[char] = &['_', '+', '=', '.', '@', '-'];

/// The longest resource id that pattern admits: 70 free characters and the
/// alphanumeric one it must end on.
const RESOURCE_ID_MAX_LEN: usize = 71;

/// Assert `arn` is a contract ARN of the caller's own account, in the form the
/// modeled pattern above states: the partition segment, the empty region
/// segment a global service carries, the 12-digit account and the
/// `contract/<id>` resource.
fn assert_contract_arn(case: &str, arn: &str) {
    let segments: Vec<&str> = arn.split(':').collect();
    assert_eq!(
        segments.len(),
        6,
        "case {case:?}: expected the six segments of a contract ARN, got {arn:?}"
    );
    assert_eq!(
        (segments[0], segments[2], segments[3]),
        ("arn", "billing", ""),
        "case {case:?}: expected an ARN of the global billing service, got {arn:?}"
    );
    assert!(
        segments[1].starts_with("aws"),
        "case {case:?}: expected an aws partition, got {arn:?}"
    );
    assert_eq!(
        segments[4],
        caller_account_id(),
        "case {case:?}: a contract of the caller's account names it, got {arn:?}"
    );
    let resource_id = segments[5]
        .strip_prefix("contract/")
        .unwrap_or_else(|| panic!("case {case:?}: expected a contract resource, got {arn:?}"));
    assert!(
        (1..=RESOURCE_ID_MAX_LEN).contains(&resource_id.chars().count()),
        "case {case:?}: expected a resource id of 1..={RESOURCE_ID_MAX_LEN} characters, \
         got {resource_id:?}"
    );
    assert!(
        resource_id
            .chars()
            .all(|character| character.is_ascii_alphanumeric()
                || RESOURCE_ID_CHARACTERS.contains(&character)),
        "case {case:?}: expected only the characters the ARN pattern admits, got {resource_id:?}"
    );
    assert!(
        resource_id
            .chars()
            .next_back()
            .is_some_and(|last| last.is_ascii_alphanumeric()),
        "case {case:?}: the ARN pattern ends a resource id on an alphanumeric, \
         got {resource_id:?}"
    );
}

#[tokio::test]
async fn a_fresh_emulator_reports_the_accounts_provisioned_agreements() {
    let (router, engine) = emulator();

    let body = page(&router, "a fresh emulator", &json!({})).await;
    let reported = items(&body);
    assert!(
        !reported.is_empty(),
        "case \"a fresh emulator\": the account holds its negotiated agreements before its first \
         call, so a read must report them, got {body}"
    );

    // Every reported summary is one the store holds, projected member by
    // member: the answer is computed from persisted state, not assembled for
    // the request.
    let held = stored(&engine);
    assert_eq!(
        arns(&body),
        held.iter()
            .map(|contract| contract.arn.clone())
            .collect::<Vec<String>>(),
        "case \"a fresh emulator\": expected every provisioned contract once, ascending by ARN, \
         got {body}"
    );
    for (item, contract) in reported.iter().zip(held.iter()) {
        let case = contract.arn.as_str();
        assert_contract_arn(case, &contract.arn);
        assert_eq!(
            item["contractType"].as_str(),
            contract.contract_type.as_deref(),
            "case {case:?}: expected the record's own classification, got {item}"
        );
        assert!(
            item["contractType"]
                .as_str()
                .is_some_and(|reported| CONTRACT_TYPE_VALUES.contains(&reported)),
            "case {case:?}: expected a classification the model declares, got {item}"
        );
        assert!(
            item["associationStatus"]
                .as_str()
                .is_some_and(|reported| ASSOCIATION_STATUS_VALUES.contains(&reported)),
            "case {case:?}: expected an associationStatus the model declares, got {item}"
        );
        // A payer account associates an agreement itself, so a provisioned one
        // is held by the account and associated by nobody: the status says so,
        // and the instant of an association that never happened is absent.
        assert_eq!(
            item["associationStatus"].as_str(),
            Some(ASSOCIATION_STATUS_NOT_ASSOCIATED),
            "case {case:?}: expected a provisioned agreement to be unassociated, got {item}"
        );
        assert!(
            item.get("lastUpdatedAt").is_none() || item["lastUpdatedAt"].is_null(),
            "case {case:?}: an agreement the account never associated carries no lastUpdatedAt, \
             got {item}"
        );
    }

    // The provisioning spans the classifications the model declares, so no
    // value of `ContractType` is one a client can never observe. The list of
    // values is the model's own (`smithy_query(query="shape",
    // shape="ContractType")`, re-exported as CONTRACT_TYPE_VALUES).
    for declared in CONTRACT_TYPE_VALUES {
        assert!(
            reported
                .iter()
                .any(|item| item["contractType"].as_str() == Some(*declared)),
            "expected an agreement of the modelled contract type {declared:?}, got {body}"
        );
    }

    // The read writes nothing: asked again, the emulator answers exactly what
    // it answered, and the store holds exactly what it held.
    let again = page(&router, "the same read again", &json!({})).await;
    assert_eq!(
        again, body,
        "case \"the same read again\": a read must not change what a later caller sees, got {again}"
    );
    assert_eq!(
        stored(&engine),
        held,
        "case \"the same read again\": a read must leave the store as it found it"
    );
}

/// Walk `request` to the end, following only the tokens the read itself issues,
/// and report every contract it reported in order.
///
/// The loop is bounded by more pages than the store can hold at a page of one,
/// so a walk that fails to advance fails the test instead of running forever.
async fn paged_walk(
    router: &MultiServiceRouter,
    case: &str,
    request: &Value,
    pages: usize,
) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..pages {
        let mut request = request.clone();
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let body = page(router, case, &request).await;
        reported.extend(arns(&body));
        token = body["nextToken"].as_str().map(ToString::to_string);
        if token.is_none() {
            return reported;
        }
    }
    panic!("case {case:?}: the paged walk of {request} must end, got {reported:?}")
}

#[tokio::test]
async fn the_provisioned_agreements_page_at_every_page_size_in_arn_order() {
    let (router, engine) = emulator();

    let whole = arns(&page(&router, "the whole walk", &json!({})).await);
    let mut ascending = whole.clone();
    ascending.sort();
    assert_eq!(
        whole, ascending,
        "case \"the whole walk\": expected the provisioned agreements ascending by ARN, got \
         {whole:?}"
    );
    let count = stored(&engine).len();
    assert_eq!(
        whole.len(),
        count,
        "case \"the whole walk\": expected every provisioned agreement exactly once, got {whole:?}"
    );
    assert!(
        count > 1,
        "the provisioning must hold more than one agreement, so a walk of it has a page boundary, \
         got {count}"
    );

    // Page sizes spanning the walk: one contract a page, every size up to the
    // count, one past it, the largest the model admits, and none at all.
    let mut sizes: Vec<usize> = (1..=count + 1).collect();
    sizes.push(100);
    for size in sizes {
        let case = format!("{size} a page");
        let walked = paged_walk(&router, &case, &json!({ "maxResults": size }), count + 1).await;
        assert_eq!(
            walked, whole,
            "case {case:?}: expected the paged walk to report every agreement exactly once and in \
             order, got {walked:?} against {whole:?}"
        );

        let first = page(&router, &case, &json!({ "maxResults": size })).await;
        assert_eq!(
            arns(&first).len(),
            size.min(count),
            "case {case:?}: expected a page of at most {size}, got {first}"
        );
        assert_eq!(
            first["nextToken"].as_str().is_some(),
            size < count,
            "case {case:?}: a page carries a nextToken exactly when it left agreements behind, \
             got {first}"
        );
    }

    let omitted = paged_walk(&router, "no page size at all", &json!({}), count + 1).await;
    assert_eq!(
        omitted, whole,
        "case \"no page size at all\": expected the same walk, got {omitted:?}"
    );
}

#[tokio::test]
async fn every_provisioned_term_is_whole_billing_periods_covering_the_present() {
    let (router, _engine) = emulator();

    let now = now_secs();
    let body = page(&router, "the provisioned terms", &json!({})).await;
    for item in items(&body) {
        let case = item["contractArn"].as_str().unwrap_or_default().to_string();
        let (start, end) = term(&item);
        assert!(
            start < end,
            "case {case:?}: a term's inclusive start precedes its inclusive end, got {item}"
        );
        // A billing period is a UTC calendar month, so a term begins at the
        // first instant of one and ends at the last whole second inside
        // another: its end is INCLUSIVE, so the instant after it is a month
        // start too.
        assert!(
            rendered(start).ends_with("-01T00:00:00Z"),
            "case {case:?}: expected a term beginning at the first instant of a calendar month, \
             got {}",
            rendered(start)
        );
        assert!(
            rendered(end + 1.0).ends_with("-01T00:00:00Z"),
            "case {case:?}: expected an inclusive term end at the last second of a calendar \
             month, got {}",
            rendered(end)
        );
        // The agreement is one the account holds now, so the emulator's own
        // present falls inside its term. Both bounds are months wide, so no
        // case here depends on how fast the host runs.
        assert!(
            (start..=end).contains(&now),
            "case {case:?}: expected a term covering the present ({}), got {} .. {}",
            rendered(now),
            rendered(start),
            rendered(end)
        );
    }
}

/// The executive approver a submission names — required, and read only after
/// the contract and the investment it names have resolved.
fn approver() -> Value {
    json!({
        "name": "Dana Reyes",
        "title": "Chief Financial Officer",
        "email": "dana.reyes@example.com",
    })
}

/// A `CreateContractualInvestmentAttestation` submission against the contract
/// `arn`, presenting `document_id` as the id printed on its document.
fn submission(arn: &str, document_id: &str) -> Value {
    json!({
        "contractArn": arn,
        "contractDocumentId": document_id,
        "investmentSummaryId": "summary-nothing-awarded",
        "investmentId": "investment-nothing-awarded",
        "approverDetails": approver(),
        "attestationDetails": {
            "attestationValue": {
                "attestationAmount": { "currencyCode": "USD", "currencyAmount": "2500.00" },
            },
        },
    })
}

#[tokio::test]
async fn the_rest_of_the_contract_plane_resolves_a_provisioned_agreements_arn() {
    let (router, engine) = emulator();

    // Every provisioned agreement, and the id printed on its document — the
    // value a caller is handed outside this API, which the store holds.
    let held = stored(&engine);
    assert!(
        !held.is_empty(),
        "the account must hold its provisioned agreements for this case to have an ARN to submit \
         against"
    );

    for contract in &held {
        let case = contract.arn.as_str();
        // A submission against a provisioned contract gets PAST the contract:
        // the record resolves and its document id matches, so what the
        // emulator reports missing is the investment the agreement awards
        // none of — never the contract itself.
        let (status, body) = call(
            &router,
            "CreateContractualInvestmentAttestation",
            &submission(&contract.arn, &contract.contract_document_id),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the submission to be refused on the investment it names, \
             got {status} {body}"
        );
        assert_eq!(
            body["resourceType"].as_str(),
            Some(INVESTMENT_SUMMARY_RESOURCE_TYPE),
            "case {case:?}: the provisioned contract resolves, so the refusal names the investment \
             summary, got {body}"
        );

        // The id printed on the document is the record's own: another one does
        // not confirm access to the contract.
        let (status, body) = call(
            &router,
            "CreateContractualInvestmentAttestation",
            &submission(&contract.arn, "CTR-0000000"),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected a submission presenting another document id to be refused, \
             got {status} {body}"
        );
    }

    // And a contract ARN of this account that nothing is provisioned under
    // still does not resolve: the provisioning is a set of records, not a rule
    // that answers for every ARN.
    let absent = held[0]
        .arn
        .rsplit_once('/')
        .map(|(prefix, _)| format!("{prefix}/ppa-nothing-provisioned"))
        .expect("a contract ARN carries a resource id");
    let (status, body) = call(
        &router,
        "CreateContractualInvestmentAttestation",
        &submission(&absent, "CTR-0000000"),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (404, "ResourceNotFoundException"),
        "case \"an ARN nothing is provisioned under\": expected 404, got {status} {body}"
    );
    assert_eq!(
        body["resourceType"].as_str(),
        Some(CONTRACT_RESOURCE_TYPE),
        "case \"an ARN nothing is provisioned under\": expected the refusal to name the contract, \
         got {body}"
    );
    assert!(
        !arns(&page(&router, "after the refusals", &json!({})).await).contains(&absent),
        "case \"after the refusals\": a refused submission records no contract"
    );
}
