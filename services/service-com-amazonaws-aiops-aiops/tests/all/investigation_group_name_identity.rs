// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how closely an `{identifier}` must match to address a
//! group.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`,
//! restJson1 serialization, the modelled-constraint walk and the handlers — so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: a group is addressed by its own ARN and by nothing else, so
//! every bare label the modelled `InvestigationGroupIdentifier`
//! (`smithy_query(query="shape",shape="InvestigationGroupIdentifier")`) admits beside
//! the ARN resolves no group — the name a stored group carries, and every neighbour of
//! that name a caller might try instead, alike — and the call is answered with the
//! modelled `ResourceNotFoundException` (404). The rule is tabulated across all six
//! `{identifier}` operations in
//! `investigation_group_identifier_resolves_the_arn_alone.rs`; this suite pins the
//! MATCHING side of it: no spelling of the stored name, and no spelling near it, becomes
//! an address, and none of those refusals reaches the record.
//!
//! Rows span the names the label class admits (hyphenated, mixed case, underscores and
//! digits, the shortest the class admits) and, for each, the derivations of that name a
//! caller might try: its two case foldings, a character added at either end, a character
//! dropped, and its separators removed.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A role ARN that satisfies the modelled `RoleArn` (len 20..2048, `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// The error code this service's resource operations report an unresolvable identifier
/// with (`smithy_query(query="shape",shape="ResourceNotFoundException")`: `@httpError
/// 404`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// Real AWS Regions, one per row that needs a group of its own: an account holds one
/// investigation group per Region.
const REGIONS: &[&str] = &[
    "us-west-2",
    "us-east-1",
    "eu-central-1",
    "ap-southeast-4",
    "us-gov-west-1",
    "ca-central-1",
];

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
        // An error `__type` may be namespaced (`com.amazonaws.aiops#Foo`).
        .rsplit('#')
        .next()
        .unwrap_or("<no __type>")
        .to_string()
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

/// `GetInvestigationGroup` addressed by `identifier` in `region`.
async fn get_group(router: &MultiServiceRouter, region: &str, identifier: &str) -> (u16, Value) {
    call_in(
        router,
        region,
        "GET",
        &format!("/investigationGroups/{}", urlencode(identifier)),
        None,
    )
    .await
}

/// Percent-encode everything a URI component may not carry literally — what an SDK does
/// for a non-greedy `@httpLabel` path segment (a bare label carries no reserved
/// character, so this only matters for the ARN form).
fn urlencode(value: &str) -> String {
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

/// The names the rows span, each inside the bare-label alternative of
/// `InvestigationGroupIdentifier` (`[\-_A-Za-z0-9]{1,512}`) so it can travel as the
/// `{identifier}` path segment: a hyphenated label, a mixed-case label, an
/// underscore-and-digit label, and the shortest label the class admits.
const NAMES: &[&str] = &["my-group", "MyGroup", "group_42_prod", "a"];

/// A label derived from the group's own name: how a failure names the row, and how to
/// derive it. Each derived label still satisfies the bare-label class, so it reaches the
/// handler as a well-formed identifier and the answer is the resolver's, not the
/// constraint walk's.
struct Label {
    case: &'static str,
    derive: fn(&str) -> String,
}

/// The labels every row is probed with: the stored name itself and the neighbours of it
/// a caller might try instead. None of them is an address, so each is the modelled 404.
const LABELS: &[Label] = &[
    Label {
        case: "the name itself",
        derive: str::to_string,
    },
    Label {
        case: "the name upper-cased",
        derive: |name| name.to_uppercase(),
    },
    Label {
        case: "the name lower-cased",
        derive: |name| name.to_lowercase(),
    },
    Label {
        case: "the name with one more character",
        derive: |name| format!("{name}X"),
    },
    Label {
        case: "the name with one more leading character",
        derive: |name| format!("X{name}"),
    },
    Label {
        case: "the name with its last character dropped",
        derive: |name| {
            let mut shorter = name.to_string();
            shorter.pop();
            // The class admits no empty label, so a one-character name shortens to a
            // different one-character label instead.
            if shorter.is_empty() {
                "z".to_string()
            } else {
                shorter
            }
        },
    },
    Label {
        case: "the name with its separators removed",
        derive: |name| name.replace(['-', '_'], ""),
    },
];

/// Neither the group's own name nor any neighbour of it addresses the group: each is the
/// modelled 404, while the group's ARN reports the record throughout and the record is
/// untouched by the refusals.
#[tokio::test]
async fn neither_a_stored_name_nor_a_neighbour_of_it_addresses_the_group() {
    for (index, name) in NAMES.iter().enumerate() {
        let router = emulator();
        let region = region(index);
        let arn = create_ok(&router, &region, name).await;

        let (status, body) = get_group(&router, &region, &arn).await;
        assert_eq!(
            (status, body.get("arn").and_then(Value::as_str)),
            (200, Some(arn.as_str())),
            "case {name:?}: the ARN must address the group, got {status} / {body:?}"
        );

        for Label { case, derive } in LABELS {
            let probe = derive(name);
            let case = format!("{name:?} probed by {case} ({probe:?})");
            let (status, answer) = get_group(&router, &region, &probe).await;
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (404, RESOURCE_NOT_FOUND),
                "case {case}: expected 404 {RESOURCE_NOT_FOUND}, got {status} / {answer:?}"
            );
        }

        // The probes above left the group exactly where it was.
        let (status, after) = get_group(&router, &region, &arn).await;
        assert_eq!(
            (status, &after),
            (200, &body),
            "case {name:?}: the refused probes must leave the group as it was, \
             got {status} / {after:?}"
        );
    }
}
