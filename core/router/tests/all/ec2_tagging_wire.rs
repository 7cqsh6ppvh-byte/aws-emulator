// SPDX-License-Identifier: CC0-1.0

//! The ONE harness the suites that cross Amazon EC2 and the Resource Groups Tagging API
//! share: the router carrying both services over one engine, the two wires they speak, the
//! ARN form EC2 mints, the readings of each service's own tag report, and the poll loop a
//! tag change is waited for through.
//!
//! Here, once, for the reason `query_wire` is: a suite that writes its own emulator, its own
//! `Authorization` scope or its own reading of a tag report asserts something slightly
//! different from the suite beside it — one copy routing to another Region, or reading the
//! first `<key>` of the whole document rather than of one `<item>`, changes what is actually
//! being checked. The suites that read through this one differ in what they ASSERT, not in
//! how they talk.
//!
//! This module holds no test of its own; it is reached as `super::ec2_tagging_wire` from the
//! suites that do.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2_amazonec2 as owner_ec2;
use service_com_amazonaws_resourcegroupstaggingapi_resourcegroupstaggingapi_20170126 as tagging_api;

use super::query_wire::{elements, form_encode, items_of};

/// The Region every request below is signed for, and therefore the one both endpoints serve.
pub(crate) const REGION: &str = "us-east-1";

/// The account segment every ARN this emulator mints carries.
pub(crate) const ACCOUNT_ID: &str = engine::EMULATOR_ACCOUNT_ID;

/// The EC2 API version an ec2Query body carries.
const EC2_API_VERSION: &str = "2016-11-15";

/// The SigV4 signing names the router routes a request to a service by.
const TAGGING: &str = "tagging";
const EC2: &str = "ec2";

/// How long a poll loop keeps looking before it gives up. Generous on purpose: it bounds a
/// condition a tag change owes, so a loaded or slow host still settles well inside it.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop waits between looks — short relative to the deadline, so the loop
/// observes the change rather than the deadline.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The router carrying Amazon EC2 and the tagging API over ONE engine, the arrangement
/// `core/router` builds.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These suites exercise handler behaviour, not SigV4: the `Authorization` header below is
    // present because its credential scope is what routes a request to a signing name and
    // names the Region, not to be verified.
    router.set_request_authentication(false);
    router.register_service(owner_ec2::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(tagging_api::EmulatedService::new(engine));
    router
}

/// The credential scope that routes a request to `signing_name` in [`REGION`].
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One form field of an ec2Query body.
pub(crate) fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One Amazon EC2 call over its ec2Query wire: `Action=<action>` with `params` as extra form
/// fields, which must answer 200, as the XML answer's text.
pub(crate) async fn ec2_ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, answer) = ec2_call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {answer}"
    );
    answer
}

/// The same call as `(HTTP status, the XML answer's text)`, asserting nothing about either —
/// what [`ec2_ok`] is built on, and what a suite that asserts the REFUSAL that service
/// answers for a request reads it through.
pub(crate) async fn ec2_call(
    router: &MultiServiceRouter,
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
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(EC2))
        .body(Bytes::from(body))
        .expect("a well-formed ec2Query request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer = String::from_utf8_lossy(response.body()).to_string();
    (status, answer)
}

/// One tagging-API call, which must answer 200, as its parsed body.
pub(crate) async fn tagging_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("ResourceGroupsTaggingAPI_20170126.{operation}"),
        )
        .header("authorization", authorization(TAGGING))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer: Value = serde_json::from_slice(response.body()).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: {operation} answered a body that is not JSON ({error}): {}",
            String::from_utf8_lossy(response.body())
        )
    });
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with body {answer}"
    );
    answer
}

/// The ARN Amazon EC2 mints for one resource of this account in [`REGION`].
pub(crate) fn arn(resource_type: &str, resource_id: &str) -> String {
    format!("arn:aws:ec2:{REGION}:{ACCOUNT_ID}:{resource_type}/{resource_id}")
}

/// Write `tags` onto `resource_id` through EC2's own `CreateTags`.
pub(crate) async fn create_tags(
    router: &MultiServiceRouter,
    case: &str,
    resource_id: &str,
    tags: &[(&str, &str)],
) {
    let mut params = vec![p("ResourceId.1", resource_id)];
    for (index, (key, value)) in tags.iter().enumerate() {
        params.push(p(&format!("Tag.{}.Key", index + 1), key));
        params.push(p(&format!("Tag.{}.Value", index + 1), value));
    }
    ec2_ok(router, case, "CreateTags", &params).await;
}

/// What EC2's own `DescribeTags` reports for one resource, as key -> value.
///
/// Read off the `tagSet` entries the report carries, each pair taken from the ONE entry that
/// states both halves. "The order of the elements in the response … might vary"
/// (`DescribeTags`), so a map is what a suite compares, never a list.
pub(crate) async fn described_tags(
    router: &MultiServiceRouter,
    case: &str,
    resource_id: &str,
) -> BTreeMap<String, String> {
    let body = ec2_ok(
        router,
        case,
        "DescribeTags",
        &[
            p("Filter.1.Name", "resource-id"),
            p("Filter.1.Value.1", resource_id),
        ],
    )
    .await;
    items_of(&body)
        .into_iter()
        .filter_map(|item| {
            let key = elements(item, "key").into_iter().next()?;
            let value = elements(item, "value").into_iter().next()?;
            Some((key, value))
        })
        .collect()
}

/// The `(ARN -> tags)` map one `GetResources` answer reports.
pub(crate) fn reported(
    case: &str,
    body: &Value,
) -> BTreeMap<String, BTreeMap<String, String>> {
    body["ResourceTagMappingList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no ResourceTagMappingList in {body}"))
        .iter()
        .map(|mapping| {
            let arn = mapping["ResourceARN"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: a mapping with no ResourceARN: {mapping}")
                })
                .to_string();
            let tags = mapping["Tags"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: a mapping with no Tags: {mapping}"))
                .iter()
                .map(|tag| {
                    (
                        tag["Key"].as_str().unwrap_or_default().to_string(),
                        tag["Value"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect();
            (arn, tags)
        })
        .collect()
}

/// The ARNs one `GetResources` answer reports, in ARN order.
pub(crate) fn selected(case: &str, body: &Value) -> Vec<String> {
    reported(case, body).into_keys().collect()
}

/// A tag set as the `BTreeMap` a suite compares a reported one against.
pub(crate) fn expected(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// A tag set as the `TagMap` `TagResources` takes.
pub(crate) fn tag_map(pairs: &[(&str, &str)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), Value::String((*value).to_string())))
            .collect(),
    )
}

/// Look again until `settled` answers `Ok`, or [`POLL_DEADLINE`] passes, reporting the last
/// answer seen — the loop waits for the CONDITION rather than for a fixed time.
pub(crate) async fn poll_until<T, F, Fut>(case: &str, what: &str, mut settled: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let started = Instant::now();
    loop {
        let last = match settled().await {
            Ok(value) => return value,
            Err(seen) => seen,
        };
        if started.elapsed() >= POLL_DEADLINE {
            panic!("case {case:?}: {what} never settled; the last answer was {last}");
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
