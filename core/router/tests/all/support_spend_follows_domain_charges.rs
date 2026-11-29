// SPDX-License-Identifier: CC0-1.0

//! The account's Support-eligible spend follows the charges a client's own calls
//! produce, across the assembled emulator.
//!
//! RULE under test: Support-eligible spend is not the Billing service's own fact
//! — it is what this emulator's services CHARGED the account. A priced operation
//! is charged where it is served, out of the price list that service publishes,
//! and the fee goes on the account's bill: the Support-eligible spend of the
//! month it was charged in, as one line per contributing service. So a client
//! that speaks only HTTP can make every Support charge report of the Billing
//! service answer with a charge, by calling an operation that charges one.
//!
//! Only a cross-service suite can pin this: the Billing crate's own
//! `tests/all/support_eligible_charges.rs` tables the accrual rule against the
//! charge entry point, while here a client registers domains through
//! `Route53Domains:RegisterDomain` — and restores one through
//! `Route53Domains:RestoreDomain` — and then reads the fees back through
//! `Billing:ListBusinessSupportAccountCharges` and
//! `Billing:ListBusinessSupportSubscriptionHistory`, with no in-process write
//! anywhere.
//!
//! The registrations differ along what the fee rule generalises over: the TLD
//! (so the published yearly rate differs), how many years are bought, a TLD the
//! published table carries no row for (which takes the registrar's default
//! rate), and a second name under a TLD already charged for — and the
//! restoration is the registrar's OTHER priced operation, whose fee is a line
//! item of its own rather than a multiple of a yearly rate.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_route53domains_route53domains_v20140515::state::{
    restoration_fee, standard_registration_rate,
};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for; no assertion depends on it.
const REGION: &str = "us-east-1";

/// The Amazon Web Services service the registrar's fees are billed under, as the
/// bill's per-service breakdown names it.
const BILLED_SERVICE: &str = "Amazon Route 53";

/// The `itemType` a spend line of a usage charge carries (the modelled
/// `BusinessSupportServiceSpend$itemType` documents `Usage` as its one value).
const ITEM_TYPE_USAGE: &str = "Usage";

/// The Support plan an account with no Premium Support subscription recorded is
/// billed under — what a fresh emulator holds — as the modelled
/// `supportPlanName` codes it.
const BASIC_SUPPORT: &str = "AWSSupportEssential";

/// The account every emulated service presents.
fn account_id() -> &'static str {
    engine::emulator_account_id()
}

/// Billing and Route 53 Domains mounted on ONE engine, as `core/router/src/lib.rs`
/// mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_billing_awsbilling::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_route53domains_route53domains_v20140515::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which
/// is the routing key the front door reads. The signature is never checked: the
/// router here runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// One awsJson call, routed by its credential scope and `X-Amz-Target`.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let decoded = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, decoded)
}

/// One Billing call, over its awsJson1_0 wire.
async fn billing(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    json_call(
        router,
        "billing",
        "application/x-amz-json-1.0",
        &format!("AWSBilling.{operation}"),
        body,
    )
    .await
}

/// One Route 53 Domains call, over its awsJson1_1 wire.
async fn route53domains(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    json_call(
        router,
        "route53domains",
        "application/x-amz-json-1.1",
        &format!("Route53Domains_v20140515.{operation}"),
        body,
    )
    .await
}

/// A contact good enough for a registration: the fields Route 53 asks for, with
/// modelled enum members (`ContactType` -> `PERSON`, `CountryCode` -> `US`).
fn person_contact() -> Value {
    json!({
        "FirstName": "Ada",
        "LastName": "Lovelace",
        "ContactType": "PERSON",
        "AddressLine1": "1 Analytical Engine Way",
        "City": "Seattle",
        "State": "WA",
        "CountryCode": "US",
        "ZipCode": "98109",
        "PhoneNumber": "+1.2065550100",
        "Email": "ada@example.com"
    })
}

/// The billing month a registration was CHARGED in, taken from the registrar's
/// own record of it: the `CreationDate` it reports, as the modelled `YYYY-MM`
/// every charge report takes.
///
/// The month under test is therefore the month the registrar served the call in,
/// read off that service's record rather than off a clock this suite reads
/// itself, so no assertion below depends on how fast the host runs through it.
fn charged_billing_month(case: &str, creation_date: &Value) -> String {
    let secs = creation_date.as_f64().unwrap_or_else(|| {
        panic!("case {case:?}: expected a CreationDate timestamp, got {creation_date}")
    });
    let rendered = ::aws_smithy_types::DateTime::from_secs_f64(secs)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("the recorded instant renders");
    rendered[..7].to_string()
}

/// An amount of whole currency units and cents as the decimal string the
/// modelled money members carry.
fn amount(minor: i64) -> String {
    format!("{}.{:02}", minor / 100, minor % 100)
}

/// A published fee in whole currency units, in the cents the reported amounts
/// are summed in.
fn minor(fee: f64) -> i64 {
    (fee * 100.0).round() as i64
}

/// The one account charge the Business Support report carries for `month`, or a
/// panic naming the case.
async fn account_charge(router: &MultiServiceRouter, case: &str, month: &str) -> Value {
    let (status, body) = billing(
        router,
        "ListBusinessSupportAccountCharges",
        &json!({ "billingMonth": month }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the charge report to answer 200, got {status}: {body}"
    );
    assert_eq!(
        body["accountCount"].as_i64(),
        Some(1),
        "case {case:?}: expected the charged account to be counted once, got {body}"
    );
    let charges = body["accountCharges"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected accountCharges, got {body}"));
    assert_eq!(
        charges.len(),
        1,
        "case {case:?}: expected exactly one account charge, got {body}"
    );
    charges[0].clone()
}

#[tokio::test]
async fn registration_fees_a_client_incurred_are_the_months_support_eligible_spend() {
    let router = build_router();

    // Each row is one registration a client can make. The fee is the registrar's
    // own published yearly rate for the TLD, for each year bought — read from
    // the price list `ListPrices` reports, so the expectation is that price list
    // and not a copy of it.
    let cases: &[(&str, &str, i64)] = &[
        ("one year of a .com", "example-charge.com", 1),
        ("two years of a .io", "example-charge.io", 2),
        ("one year of the dearest TLD in the table", "example-charge.ai", 1),
        ("three years of a TLD with no published row", "example-charge.shop", 3),
        ("a second name under a TLD already charged", "second-charge.com", 1),
    ];

    let mut expected_minor = 0_i64;
    let mut charged_month: Option<String> = None;
    for (case, domain, years) in cases {
        let tld = domain.rsplit_once('.').expect("the name carries a TLD").1;
        let (status, registered) = route53domains(
            &router,
            "RegisterDomain",
            &json!({
                "DomainName": domain,
                "DurationInYears": years,
                "AdminContact": person_contact(),
                "RegistrantContact": person_contact(),
                "TechContact": person_contact()
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the registration to answer 200, got {status}: {registered}"
        );
        // The registration is the registrar's own record: the charge below is a
        // fee for something that exists, and the record also says which month it
        // was charged in.
        let (status, detail) = route53domains(
            &router,
            "GetDomainDetail",
            &json!({ "DomainName": domain }),
        )
        .await;
        assert_eq!(
            (status, detail["DomainName"].as_str()),
            (200, Some(*domain)),
            "case {case:?}: expected the registrar to hold the registration, got {status}: {detail}"
        );
        let month = charged_month
            .get_or_insert_with(|| charged_billing_month(case, &detail["CreationDate"]))
            .clone();

        expected_minor += minor(standard_registration_rate(tld)) * years;
        let charge = account_charge(&router, case, &month).await;
        assert_eq!(
            charge["accountId"].as_str(),
            Some(account_id()),
            "case {case:?}: expected the charge to be billed to the calling account, got {charge}"
        );
        assert_eq!(
            charge["supportPlanName"].as_str(),
            Some(BASIC_SUPPORT),
            "case {case:?}: expected the plan of an account with no subscription, got {charge}"
        );
        assert_eq!(
            charge["totalUsageBasis"].as_str(),
            Some(amount(expected_minor).as_str()),
            "case {case:?}: expected the fees charged so far ({}), got {charge}",
            amount(expected_minor)
        );
        // However many registrations were charged, they are ONE line: the
        // service that charged them, carrying their sum.
        let lines = charge["supportEligibleSpendByService"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected spend lines, got {charge}"));
        assert_eq!(
            lines.len(),
            1,
            "case {case:?}: expected one line for the charging service, got {charge}"
        );
        assert_eq!(
            (
                lines[0]["contributingService"].as_str(),
                lines[0]["itemType"].as_str(),
                lines[0]["chargeAmount"].as_str(),
                lines[0]["currency"].as_str(),
            ),
            (
                Some(BILLED_SERVICE),
                Some(ITEM_TYPE_USAGE),
                Some(amount(expected_minor).as_str()),
                Some("USD"),
            ),
            "case {case:?}: expected the registrar's own fees on one line, got {charge}"
        );
    }

    let month = charged_month.expect("the table registers at least one domain");

    // The month's own total is the same reading of the same bill.
    let (status, body) = billing(
        &router,
        "ListBusinessSupportAccountCharges",
        &json!({ "billingMonth": month.as_str() }),
    )
    .await;
    assert_eq!(
        (status, body["totalSupportEligibleSpend"].as_str()),
        (200, Some(amount(expected_minor).as_str())),
        "case \"the month's total\": expected every fee charged, got {status}: {body}"
    );
    assert_eq!(
        body["isEstimated"].as_bool(),
        Some(true),
        "case \"the month's total\": the month the clock is in is still accruing, got {body}"
    );

    // The same read on an emulator where no priced call was made reports the
    // empty month it always did: the charges above are what filled this one.
    let fresh = build_router();
    let (status, empty) = billing(
        &fresh,
        "ListBusinessSupportAccountCharges",
        &json!({ "billingMonth": month.as_str() }),
    )
    .await;
    assert_eq!(
        (status, empty["accountCount"].as_i64()),
        (200, Some(0)),
        "case \"nothing charged\": expected an empty month, got {status}: {empty}"
    );
    assert_eq!(
        empty["totalSupportEligibleSpend"].as_str(),
        Some("0.00"),
        "case \"nothing charged\": expected no spend, got {empty}"
    );

    // The month the account was charged in is a month it was subscribed to its
    // Support plan in, which is what the subscription history reports.
    let (status, history) = billing(
        &router,
        "ListBusinessSupportSubscriptionHistory",
        &json!({ "billingMonth": month.as_str() }),
    )
    .await;
    assert_eq!(status, 200, "case \"subscription history\": expected 200, got {status}: {history}");
    let contracts = history["subscriptionContracts"]
        .as_array()
        .unwrap_or_else(|| panic!("expected subscriptionContracts, got {history}"));
    assert_eq!(
        contracts.len(),
        1,
        "case \"subscription history\": expected the charged month to be one contract, got {history}"
    );
    assert_eq!(
        (
            contracts[0]["accountId"].as_str(),
            contracts[0]["planName"].as_str()
        ),
        (Some(account_id()), Some(BASIC_SUPPORT)),
        "case \"subscription history\": expected the charged account on its plan, got {history}"
    );
}

#[tokio::test]
async fn a_restoration_fee_is_charged_beside_the_registration_it_restores() {
    let router = build_router();
    let domain = "restore-charge.com";
    let tld = "com";

    let (status, registered) = route53domains(
        &router,
        "RegisterDomain",
        &json!({
            "DomainName": domain,
            "DurationInYears": 1,
            "AdminContact": person_contact(),
            "RegistrantContact": person_contact(),
            "TechContact": person_contact()
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"register\": expected 200, got {status}: {registered}"
    );

    // The month the registrar served the registration in is the month its fee
    // was charged in, and the month both reads below ask about.
    let (status, detail) =
        route53domains(&router, "GetDomainDetail", &json!({ "DomainName": domain })).await;
    assert_eq!(
        status, 200,
        "case \"register\": expected the registration to read back, got {status}: {detail}"
    );
    let month = charged_billing_month("register", &detail["CreationDate"]);

    let (status, deleted) =
        route53domains(&router, "DeleteDomain", &json!({ "DomainName": domain })).await;
    assert_eq!(status, 200, "case \"delete\": expected 200, got {status}: {deleted}");

    // A deletion is not a priced operation, so it charges nothing: the bill is
    // still the registration fee alone.
    let registration_minor = minor(standard_registration_rate(tld));
    let charge = account_charge(&router, "after the deletion", &month).await;
    assert_eq!(
        charge["totalUsageBasis"].as_str(),
        Some(amount(registration_minor).as_str()),
        "case \"after the deletion\": expected the registration fee alone, got {charge}"
    );

    let (status, restored) =
        route53domains(&router, "RestoreDomain", &json!({ "DomainName": domain })).await;
    assert_eq!(status, 200, "case \"restore\": expected 200, got {status}: {restored}");

    // The restoration fee is a line item of the registrar's price list in its
    // own right, not a multiple of the TLD's yearly rate, and it raises the same
    // service's line.
    let expected_minor = registration_minor + minor(restoration_fee(tld));
    let charge = account_charge(&router, "after the restoration", &month).await;
    assert_eq!(
        charge["totalUsageBasis"].as_str(),
        Some(amount(expected_minor).as_str()),
        "case \"after the restoration\": expected the registration and restoration fees ({}), \
         got {charge}",
        amount(expected_minor)
    );
    assert_eq!(
        charge["supportEligibleSpendByService"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "case \"after the restoration\": expected both fees on one service line, got {charge}"
    );
}
