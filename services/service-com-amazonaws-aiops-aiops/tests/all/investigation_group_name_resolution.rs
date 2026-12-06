// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what a group's NAME resolves to at a regional endpoint.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`,
//! restJson1 serialization, the modelled-constraint walk and the handlers — so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: a group is addressed by its own ARN alone, so a name resolves no
//! group at ANY endpoint of this regional service — not at the endpoint of the Region
//! that holds the group carrying it, not where another Region holds a group of the same
//! name, and not where the Region holds no group at all. Every one of the six operations
//! that take an `{identifier}` answers such a call with the modelled
//! `ResourceNotFoundException` (404,
//! `smithy_query(query="shape",shape="ResourceNotFoundException")`), and none of them
//! reaches any Region's record. The ARN control is what shows the endpoints themselves
//! serve the calls: each resolves its OWN Region's group through that group's ARN
//! (`tests/all/regional_identifier_resolution.rs` is the whole regional-scope rule for
//! the ARN form).
//!
//! Rows differ along the relation between the Region signed for and the name probed: the
//! Region that holds a group of that name, a Region that holds a group of the SAME name,
//! a Region that holds a group of a different name, and a Region that holds nothing.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A role ARN that satisfies the modelled `RoleArn` (len 20..2048, `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// A second role ARN, so an update that wrongly resolved would be visible in the record.
const OTHER_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRoleTwo";

/// A policy document a policy put that wrongly resolved would attach.
const POLICY: &str = r#"{"Version":"2012-10-17","Sid":"by-name"}"#;

/// The error code this service's resource operations report an unresolvable identifier
/// with (`smithy_query(query="shape",shape="ResourceNotFoundException")`: `@httpError
/// 404`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// Real AWS Regions, one per group the suite creates.
const REGIONS: &[&str] = &["us-west-2", "us-east-1", "eu-central-1", "ap-southeast-4"];

/// The Region row `n` signs for; past [`REGIONS`] a synthetic name inside what a SigV4
/// credential scope admits (`[a-zA-Z0-9-]`).
fn region(n: usize) -> String {
    REGIONS
        .get(n)
        .map_or_else(|| format!("region-{n:04}"), |name| (*name).to_string())
}

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_aiops_aiops::EmulatedService::new(
        engine,
    ));
    router
}

/// A request signed for `aiops` in `region`, the signal the router routes on and the
/// handlers read the request's Region from.
fn request(
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> http::Request<bytes::Bytes> {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("aiops.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDAIOPSTEST/20260101/{region}/aiops/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        );
    let payload = match body {
        Some(value) => {
            builder = builder.header("content-type", "application/json");
            bytes::Bytes::from(serde_json::to_vec(value).expect("serialize the request body"))
        }
        None => bytes::Bytes::new(),
    };
    builder.body(payload).expect("a well-formed test request")
}

/// Status and parsed body of one call. An empty body reads as `Value::Null`.
async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let response = router.dispatch(request(region, method, uri, body)).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    // restJson1 carries the error shape in `__type`, and the framework also sets the
    // `x-amzn-errortype` header; fold the header in so one accessor reads either.
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The modelled error shape a failed call reported.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// Percent-encode everything a URI component may not carry literally — what an SDK does
/// for a non-greedy `@httpLabel` path segment.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Create a group named `name` in `region` that must succeed, and answer its ARN.
async fn create_ok(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let (status, created) = call_in(
        router,
        region,
        "POST",
        "/investigationGroups",
        Some(&json!({ "name": name, "roleArn": ROLE_ARN })),
    )
    .await;
    assert_eq!(
        status, 201,
        "create {name:?} in {region}: expected 201, got {status} / {created:?}"
    );
    created
        .get("arn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("create {name:?} in {region}: response carried no arn, got {created:?}")
        })
        .to_string()
}

/// One operation that addresses a group through `{identifier}`, as
/// `(name, method, uri template, body)`. The reporting ones come first, so a row drives
/// each operation once without a mutating one hiding what the others would have
/// answered.
fn identifier_operations() -> Vec<(&'static str, &'static str, &'static str, Option<Value>)> {
    vec![
        (
            "GetInvestigationGroup",
            "GET",
            "/investigationGroups/{}",
            None,
        ),
        (
            "GetInvestigationGroupPolicy",
            "GET",
            "/investigationGroups/{}/policy",
            None,
        ),
        (
            "PutInvestigationGroupPolicy",
            "POST",
            "/investigationGroups/{}/policy",
            Some(json!({ "policy": POLICY })),
        ),
        (
            "DeleteInvestigationGroupPolicy",
            "DELETE",
            "/investigationGroups/{}/policy",
            None,
        ),
        (
            "UpdateInvestigationGroup",
            "PATCH",
            "/investigationGroups/{}",
            Some(json!({ "roleArn": OTHER_ROLE_ARN })),
        ),
        (
            "DeleteInvestigationGroup",
            "DELETE",
            "/investigationGroups/{}",
            None,
        ),
    ]
}

/// A name resolves no group at any endpoint of this regional service, whichever Region
/// holds a group carrying it — while each endpoint still resolves its own Region's group
/// through that group's ARN, and every record survives the refusals untouched.
#[tokio::test]
async fn a_name_resolves_no_group_at_any_regional_endpoint() {
    let router = emulator();
    let shared = "held-in-two-regions";
    let only_here = "held-in-one-region";

    // Two Regions hold a group of the SAME name, a third holds a group of its own name,
    // and a fourth holds nothing.
    let first = region(0);
    let second = region(1);
    let third = region(2);
    let empty = region(3);
    let first_arn = create_ok(&router, &first, shared).await;
    let second_arn = create_ok(&router, &second, shared).await;
    let third_arn = create_ok(&router, &third, only_here).await;
    assert_ne!(
        first_arn, second_arn,
        "the two Regions hold distinct records, got {first_arn} twice"
    );

    // Rows: every (endpoint, name) pair — including the endpoint of the Region that
    // holds a group of exactly that name, which is the pair a name lookup would be
    // expected to resolve if a name were an address at all.
    for (where_from, probe) in [
        (&first, shared),
        (&second, shared),
        (&third, only_here),
        (&first, only_here),
        (&second, only_here),
        (&third, shared),
        (&empty, shared),
        (&empty, only_here),
    ] {
        for (operation, method, template, body) in identifier_operations() {
            let case = format!("{operation} in {where_from} addressed by {probe:?}");
            let (status, answer) = call_in(
                &router,
                where_from,
                method,
                &template.replace("{}", &encode(probe)),
                body.as_ref(),
            )
            .await;
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (404, RESOURCE_NOT_FOUND),
                "case {case}: expected 404 {RESOURCE_NOT_FOUND}, got {status} / {answer:?}"
            );
        }
    }

    // None of those refusals reached any Region's record: each endpoint still reads its
    // own group back through that group's ARN, with the role it was created with, and
    // none of them carries a policy.
    for (region, want) in [
        (&first, (&first_arn, shared)),
        (&second, (&second_arn, shared)),
        (&third, (&third_arn, only_here)),
    ] {
        let (arn, name) = want;
        let (status, body) = call_in(
            &router,
            region,
            "GET",
            &format!("/investigationGroups/{}", encode(arn)),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                body.get("arn").and_then(Value::as_str),
                body.get("name").and_then(Value::as_str),
                body.get("roleArn").and_then(Value::as_str)
            ),
            (200, Some(arn.as_str()), Some(name), Some(ROLE_ARN)),
            "case {region}: the refusals must leave this Region's group as it was, \
             got {status} / {body:?}"
        );
        let (status, policy) = call_in(
            &router,
            region,
            "GET",
            &format!("/investigationGroups/{}/policy", encode(arn)),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&policy).as_str()),
            (404, RESOURCE_NOT_FOUND),
            "case {region}: a refused put must have attached no policy, \
             got {status} / {policy:?}"
        );
    }
}
