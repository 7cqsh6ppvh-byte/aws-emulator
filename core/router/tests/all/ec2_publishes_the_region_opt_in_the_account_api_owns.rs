// SPDX-License-Identifier: CC0-1.0

//! What Amazon EC2 publishes and gates on for a Region is the opt-in the Account API holds.
//!
//! RULE: an account's Region opt-in is ONE fact, owned by the API that writes it
//! (`EnableRegion` / `DisableRegion`, reported by `GetRegionOptStatus`), so every service
//! that publishes that fact or gates an endpoint on it reads that owner's state rather than
//! answering from a copy of its own — and only a SETTLED opt-in counts, since a Region whose
//! opt-in or opt-out is still in flight is one the account cannot use. EC2 is the service
//! that publishes each Region's opt-in status (`DescribeRegions`) and refuses every request
//! signed for a Region the account has not turned on, so a Region enabled through the
//! Account API is published `opted-in` and served from the moment that opt-in settles, and
//! one disabled again is published `not-opted-in` and refused again.
//!
//! This suite lives beside the router because the rule spans three services that must agree
//! about which Regions this account can use: the Account API owns the opt-in, EC2 publishes
//! it and gates its regional endpoint on it, and the DynamoDB endpoint is gated on it too. A
//! Region one of them serves and another reports as not opted in is the defect pinned here —
//! a client sweeping the partition then reads one answer from the publisher and another from
//! the endpoint.
//!
//! The rows are DERIVED from what EC2 publishes rather than written out here, so every
//! published Region of each class is a row — one the emulator gains later included — and the
//! cases span what the rule generalises over: the Region (opt-in Regions taken from three
//! positions of the published list, plus a Region of each class), the account's opt-in state
//! (never enabled, enabled, disabled again), the operation class presented to the gated
//! endpoint (a partition read, a regional read and a regional mutation) and the two readings
//! of the published status (the member itself and the `opt-in-status` filter).
//!
//! Sources: `smithy_query(query="operation", operation="DescribeRegions")` on the EC2 model
//! for `Region$OptInStatus`'s three values and the `opt-in-status` filter;
//! `smithy_query(query="operation", operation="GetRegionOptStatus")` on the account model for
//! the `RegionOptStatus` values.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every call that reads the published catalogue is signed for: one AWS turns on
/// for every account, so the reads this suite judges the others by are never gated.
const SETUP_REGION: &str = "us-east-1";

/// The EC2 API version an ec2Query body carries.
const EC2_API_VERSION: &str = "2016-11-15";

/// The three values `Region$OptInStatus` carries ("The possible values are
/// `opt-in-not-required`, `opted-in`, and `not-opted-in`"), written out rather than imported
/// so a wrong value in the implementation cannot make these assertions pass.
const NOT_OPTED_IN: &str = "not-opted-in";
const OPTED_IN: &str = "opted-in";
const OPT_IN_NOT_REQUIRED: &str = "opt-in-not-required";

/// The `RegionOptStatus` values the Account API reports for a Region nobody has enabled, one
/// an opt-in has settled on, and one AWS turns on for every account.
const DISABLED: &str = "DISABLED";
const ENABLED: &str = "ENABLED";
const ENABLED_BY_DEFAULT: &str = "ENABLED_BY_DEFAULT";

/// How EC2 answers a request signed for a Region the account has not turned on: the code and
/// the whole sentence, neither of which names anything of the request.
const AUTH_FAILURE: &str = "AuthFailure";
const AUTH_FAILURE_MESSAGE: &str = "AWS was not able to validate the provided access credentials";

/// How long a case waits for an opt-in or an opt-out to be reflected by the publisher before
/// calling the propagation broken — generous slack over the Account API's own transition,
/// which this suite deliberately does not import: it polls for the OBSERVED answer to change
/// rather than for a duration it was told.
const SETTLE_DEADLINE: Duration = Duration::from_secs(10);

/// How long one poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator carrying Amazon EC2, the Account API and DynamoDB over ONE shared engine, as
/// the production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_account_account::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and `region`,
/// which is what addresses that service's endpoint in that Region; the signature itself is
/// never checked.
fn authorization(signing_name: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One ec2Query call signed for `region`, answered with the HTTP status and the XML body.
async fn ec2(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One `DescribeRegions` call that must succeed, answered with its body.
async fn describe_regions(
    router: &MultiServiceRouter,
    case: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = ec2(router, SETUP_REGION, "DescribeRegions", params).await;
    assert_eq!(
        status, 200,
        "case {case}: DescribeRegions must succeed, got {status} with {body}"
    );
    body
}

/// `Filter.1` naming the `opt-in-status` attribute with the one value `status`.
fn opt_in_status_filter(status: &str) -> Vec<(String, String)> {
    vec![
        ("Filter.1.Name".to_string(), "opt-in-status".to_string()),
        ("Filter.1.Value.1".to_string(), status.to_string()),
    ]
}

/// The Region codes EC2 publishes with the opt-in status `status`, read through the
/// operation's own `opt-in-status` filter so each class comes back as a listing of itself.
async fn published_regions(router: &MultiServiceRouter, status: &str) -> Vec<String> {
    let mut params = vec![("AllRegions".to_string(), "true".to_string())];
    params.extend(opt_in_status_filter(status));
    let body = describe_regions(router, status, &params).await;
    let mut names = elements(&body, "regionName");
    names.sort();
    names
}

/// The opt-in status EC2 publishes for the ONE Region `region`, read by naming it in
/// `RegionNames` — "you can specify any Regions, whether they are enabled and disabled for
/// your account", so the answer carries that Region whatever its status.
async fn published_status(router: &MultiServiceRouter, region: &str) -> String {
    let params = vec![("RegionName.1".to_string(), region.to_string())];
    let body = describe_regions(router, region, &params).await;
    assert_eq!(
        elements(&body, "regionName"),
        vec![region.to_string()],
        "case {region}: naming one Region must report exactly that Region, got {body}"
    );
    element(&body, "optInStatus")
}

/// The Region codes a listing that names no Region and does not ask for all Regions reports:
/// the Regions that are NOT disabled for the account.
async fn default_listing(router: &MultiServiceRouter) -> Vec<String> {
    let body = describe_regions(router, "the default listing", &[]).await;
    let mut names = elements(&body, "regionName");
    names.sort();
    names
}

/// One Account API call, answered with the HTTP status and the parsed body.
async fn account(router: &MultiServiceRouter, uri: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("host", format!("account.{SETUP_REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("account", SETUP_REGION))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The `RegionOptStatus` the Account API reports for `region`.
async fn account_status(router: &MultiServiceRouter, region: &str) -> String {
    let (status, reported) = account(
        router,
        "/getRegionOptStatus",
        &json!({"RegionName": region}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {region}: GetRegionOptStatus must succeed, got {status} with {reported}"
    );
    reported["RegionOptStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// One DynamoDB `ListTables` addressed to `region`, answered with its HTTP status.
async fn dynamodb_list_tables(router: &MultiServiceRouter, region: &str) -> u16 {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("dynamodb.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", "DynamoDB_20120810.ListTables")
        .header("authorization", authorization("dynamodb", region))
        .body(Bytes::from("{}"))
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// The operation classes each gated case presents to a Region: a read of the partition
/// itself, a read of the Region's resources and a mutation in it — so the gate is shown to
/// stand ahead of each class rather than only ahead of one read.
fn gated_calls() -> Vec<(&'static str, Vec<(String, String)>)> {
    vec![
        ("DescribeRegions", Vec::new()),
        ("DescribeVpcs", Vec::new()),
        (
            "CreateVpc",
            vec![("CidrBlock".to_string(), "10.99.0.0/16".to_string())],
        ),
    ]
}

/// Assert that an ec2Query answer is the refusal a Region the account has not turned on
/// gives: the status, the code and the whole sentence, and no result a client could read as
/// an available, empty Region.
fn assert_refused(case: &str, status: u16, body: &str) {
    assert_eq!(
        (
            status,
            opt_element(body, "Code").unwrap_or_default(),
            opt_element(body, "Message").unwrap_or_default(),
        ),
        (
            400,
            AUTH_FAILURE.to_string(),
            AUTH_FAILURE_MESSAGE.to_string(),
        ),
        "case {case}: expected 400 {AUTH_FAILURE} with EC2's own sentence, got {status} with \
         {body}"
    );
    assert!(
        !body.contains("<vpcId>") && !body.contains("<regionInfo>"),
        "case {case}: a Region the account cannot use must answer no result at all, got {body}"
    );
}

/// Assert that every gated operation class is SERVED in `region`.
async fn assert_served(router: &MultiServiceRouter, case: &str, region: &str) {
    for (action, params) in gated_calls() {
        let (status, body) = ec2(router, region, action, &params).await;
        assert_eq!(
            status, 200,
            "case {case}/{action}: a Region the account has turned on serves its requests, got \
             {status} with {body}"
        );
    }
}

/// Assert that every gated operation class is REFUSED in `region`.
async fn assert_closed(router: &MultiServiceRouter, case: &str, region: &str) {
    for (action, params) in gated_calls() {
        let (status, body) = ec2(router, region, action, &params).await;
        assert_refused(&format!("{case}/{action}"), status, &body);
    }
}

/// Poll the published status of `region` until it is `expected`, which is what waits out the
/// Account API's own transition without this suite being told how long that takes.
async fn poll_until_published(router: &MultiServiceRouter, region: &str, expected: &str) {
    let started = Instant::now();
    let mut last = String::new();
    while started.elapsed() < SETTLE_DEADLINE {
        last = published_status(router, region).await;
        if last == expected {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {region}: EC2 never published {expected} within {SETTLE_DEADLINE:?}, last {last:?}"
    );
}

/// Poll the opt status the OWNER reports for `region` until it is `expected`, for the same
/// reason: an opt call's terminal status is owed by the clock, and a transient one is a
/// status of its own ([`poll_until_published`] can settle first, because a Region whose
/// opt-out is in flight is already one the account cannot use).
async fn poll_until_account_reports(router: &MultiServiceRouter, region: &str, expected: &str) {
    let started = Instant::now();
    let mut last = String::new();
    while started.elapsed() < SETTLE_DEADLINE {
        last = account_status(router, region).await;
        if last == expected {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!(
        "case {region}: the Account API never reported {expected} within {SETTLE_DEADLINE:?}, \
         last {last:?}"
    );
}

/// Up to three Regions of the published opt-in class, taken from the start, the middle and
/// the end of that list, so the rows are spread over the catalogue rather than written here.
fn sampled(published: &[String]) -> Vec<String> {
    let mut picked: Vec<String> = Vec::new();
    for index in [0, published.len() / 2, published.len() - 1] {
        let region = published[index].clone();
        if !picked.contains(&region) {
            picked.push(region);
        }
    }
    picked
}

/// Every Region EC2 publishes falls in exactly one class, and the class it publishes is the
/// opt status the Account API holds for that Region: a Region published as needing no opt-in
/// is `ENABLED_BY_DEFAULT` there, and one published as not opted in is `DISABLED` until the
/// account enables it.
///
/// The listing that names no Region reports exactly the Regions that are not disabled, which
/// is the same fact read a third way.
#[tokio::test]
async fn each_published_class_is_the_opt_status_the_account_api_holds() {
    let router = emulator();
    let open = published_regions(&router, OPT_IN_NOT_REQUIRED).await;
    let closed = published_regions(&router, NOT_OPTED_IN).await;
    let opted_in = published_regions(&router, OPTED_IN).await;
    assert!(
        open.len() >= 10 && closed.len() >= 10,
        "setup: EC2 must publish both classes of the partition's Regions, got {open:?} and \
         {closed:?}"
    );
    assert_eq!(
        opted_in,
        Vec::<String>::new(),
        "case \"before any opt-in\": no Region can be published as opted in before the account \
         enables one, got {opted_in:?}"
    );
    let overlap: Vec<&String> = open.iter().filter(|region| closed.contains(region)).collect();
    assert!(
        overlap.is_empty(),
        "case \"the published classes\": a Region cannot be in two classes, got {overlap:?}"
    );

    assert_eq!(
        default_listing(&router).await,
        open,
        "case \"the default listing\": a listing that names no Region reports exactly the \
         Regions that are not disabled for the account"
    );

    for region in &open {
        assert_eq!(
            account_status(&router, region).await,
            ENABLED_BY_DEFAULT,
            "case {region}: a Region published as needing no opt-in is one AWS turns on for \
             every account"
        );
    }
    for region in &closed {
        assert_eq!(
            account_status(&router, region).await,
            DISABLED,
            "case {region}: a Region published as not opted in carries that opt status with the \
             API that owns it"
        );
    }
}

/// Every Region EC2 publishes as needing NO opt-in serves the account's EC2 requests, and
/// every Region it publishes as not opted in refuses them — so the publisher and the endpoint
/// never disagree about one Region.
#[tokio::test]
async fn the_published_status_decides_whether_the_region_serves_ec2() {
    let router = emulator();
    for region in published_regions(&router, OPT_IN_NOT_REQUIRED).await {
        assert_served(&router, &format!("{region} needs no opt-in"), &region).await;
    }
    for region in published_regions(&router, NOT_OPTED_IN).await {
        assert_closed(&router, &format!("{region} is not opted in"), &region).await;
    }
}

/// The opt-in the Account API writes is what EC2 publishes and gates on: enabling a published
/// opt-in Region makes EC2 publish it `opted-in` — by the member, by the `opt-in-status`
/// filter and by the listing that names no Region — and serve every operation class in it,
/// and disabling it again closes it. The DynamoDB endpoint, gated on the same fact, agrees at
/// each step, and another opt-in Region is untouched throughout.
///
/// The rows are three Regions of the published opt-in class, taken from three positions of
/// that list, so this case names no Region of its own.
#[tokio::test]
async fn an_account_opt_in_reaches_what_ec2_publishes_and_gates_on() {
    let router = emulator();
    let closed = published_regions(&router, NOT_OPTED_IN).await;
    assert!(
        closed.len() >= 4,
        "setup: EC2 must publish several opt-in Regions, got {closed:?}"
    );
    let rows = sampled(&closed);
    // The Region no row enables: an opt-in is a fact of ONE Region, so this one has to stay
    // closed however many others are opened.
    let control = closed
        .iter()
        .find(|region| !rows.contains(region))
        .cloned()
        .expect("setup: a published opt-in Region no row enables");

    for region in &rows {
        assert_eq!(
            published_status(&router, region).await,
            NOT_OPTED_IN,
            "case {region} before the opt-in: a Region nothing enabled is published as not \
             opted in"
        );
        assert_closed(&router, &format!("{region} before the opt-in"), region).await;

        let (status, enabled) = account(&router, "/enableRegion", &json!({"RegionName": region}))
            .await;
        assert_eq!(
            status, 200,
            "case {region}: the opt-in must be accepted, got {status} with {enabled}"
        );

        // The opt-in settles on the owner's own schedule, so this waits for the CONDITION.
        poll_until_published(&router, region, OPTED_IN).await;
        assert_eq!(
            account_status(&router, region).await,
            ENABLED,
            "case {region} after the opt-in: the API that owns the opt-in reports it settled"
        );
        assert_served(&router, &format!("{region} after the opt-in"), region).await;
        assert_eq!(
            dynamodb_list_tables(&router, region).await,
            200,
            "case {region} after the opt-in: an endpoint gated on the same fact serves it too"
        );

        let opted_in: BTreeSet<String> = published_regions(&router, OPTED_IN)
            .await
            .into_iter()
            .collect();
        assert!(
            opted_in.contains(region) && !opted_in.contains(&control),
            "case {region} after the opt-in: the opt-in-status filter must select exactly the \
             Regions enabled so far, got {opted_in:?}"
        );
        assert!(
            default_listing(&router).await.contains(region),
            "case {region} after the opt-in: a Region that is no longer disabled is listed \
             without AllRegions"
        );

        // An opt-in is a fact of ONE Region: the control Region is still published as not
        // opted in and still refuses everything.
        assert_eq!(
            published_status(&router, &control).await,
            NOT_OPTED_IN,
            "case {control} while {region} is enabled: another Region's opt-in is not this \
             Region's"
        );
        assert_closed(
            &router,
            &format!("{control} while {region} is enabled"),
            &control,
        )
        .await;

        let (status, disabled) = account(&router, "/disableRegion", &json!({"RegionName": region}))
            .await;
        assert_eq!(
            status, 200,
            "case {region}: the opt-out must be accepted, got {status} with {disabled}"
        );
        poll_until_published(&router, region, NOT_OPTED_IN).await;
        poll_until_account_reports(&router, region, DISABLED).await;
        assert_closed(&router, &format!("{region} after the opt-out"), region).await;
        assert!(
            !default_listing(&router).await.contains(region),
            "case {region} after the opt-out: a Region that is disabled again is left out of a \
             listing that names no Region"
        );
    }
}
