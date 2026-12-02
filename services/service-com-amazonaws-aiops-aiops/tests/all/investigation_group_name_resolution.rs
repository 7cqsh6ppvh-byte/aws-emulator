// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the NAME form of `InvestigationGroupIdentifier`, the
//! address every `{identifier}` member documents beside the ARN.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`,
//! restJson1 serialization, the modelled-constraint walk and the handlers — so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: an operation whose identifier member documents both forms —
//! "Specify either the name or the ARN of the investigation group …"
//! (`smithy_query(query="doc",shape="GetInvestigationGroupRequest",member="identifier")`,
//! and the same sentence on the Delete, Update, PutInvestigationGroupPolicy,
//! GetInvestigationGroupPolicy and DeleteInvestigationGroupPolicy requests) resolves
//! the group that carries the identifier as its NAME exactly as it resolves the group
//! whose ARN is that identifier, so the two forms are interchangeable: for the same
//! stored state each of the six answers the same status and the same body whichever
//! form carried the call.
//!
//! Two suites here:
//! * the two forms answer alike, tabulated over all six operations, over the name forms
//!   the label class admits (each published length bound, its character classes, its
//!   case, a name shaped like a group id), and over a group that exists and one that
//!   does not;
//! * the name form is scoped to the Region the request was signed for, exactly as the
//!   ARN form is, because this service is reached through per-Region endpoints.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A role ARN that satisfies the modelled `RoleArn` (len 20..2048, `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// A second role ARN, so an update is visible in the stored record.
const OTHER_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRoleTwo";

/// A policy document the policy operations attach and read back.
const POLICY: &str = r#"{"Version":"2012-10-17","Sid":"by-name-or-arn"}"#;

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
    "eu-west-3",
    "sa-east-1",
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

/// One operation that resolves a group through `{identifier}`, as
/// `(name, method, uri template, body)`. The reporting ones come first, so a row can
/// drive each operation once without the mutating ones hiding the others' answers.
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

/// The names the rows span. Each is inside the modelled `name`
/// (`StringWithPatternAndLengthLimits`, len 1..512,
/// `^[\-_A-Za-z0-9\[\]\(\)\{\}\.: ]+$`) AND inside the bare alternative of
/// `InvestigationGroupIdentifier` (`[\-_A-Za-z0-9]{1,512}`), which is what lets the name
/// travel as the `{identifier}` path segment: both published length bounds of that class
/// (1 and 512), the hyphen, underscore and digit characters it admits, mixed case, and a
/// name shaped exactly like a 16-character group id.
fn name_cases() -> Vec<(&'static str, String)> {
    vec![
        ("a hyphenated lowercase name", "my-group".to_string()),
        ("the shortest name the class admits", "a".to_string()),
        ("the longest name the class admits", "n".repeat(512)),
        ("underscores and digits", "group_42_prod".to_string()),
        ("mixed case", "MyGroupName".to_string()),
        ("a name shaped like a group id", "AbCdEfGhIjKlMnOp".to_string()),
    ]
}

/// For the same stored state, every `{identifier}` operation answers the same status and
/// the same body whether it was addressed by the group's NAME or by its ARN — on a group
/// that exists and on one that was never created alike.
///
/// Each operation is driven twice against two SEPARATE emulators left in the identical
/// state, one call addressed by the name and one by the ARN, so the two answers are
/// about the identifier form and nothing else.
#[tokio::test]
async fn the_name_and_the_arn_answer_alike_on_every_identifier_operation() {
    for (index, (case, name)) in name_cases().into_iter().enumerate() {
        let home = region(index);
        for (operation, method, template, body) in identifier_operations() {
            for created in [true, false] {
                // Two stores in the identical state: one is addressed by the name, the
                // other by the ARN.
                let by_name_router = emulator();
                let by_arn_router = emulator();
                let arn = create_ok(&by_arn_router, &home, &name).await;
                let other_arn = if created {
                    create_ok(&by_name_router, &home, &name).await
                } else {
                    // Nothing is stored in either Region, so both calls address a group
                    // that does not exist.
                    let gone = call_in(
                        &by_arn_router,
                        &home,
                        "DELETE",
                        &format!("/investigationGroups/{}", encode(&arn)),
                        None,
                    )
                    .await;
                    assert_eq!(
                        gone.0, 200,
                        "case {case:?}: clearing the store must succeed, got {gone:?}"
                    );
                    arn.clone()
                };

                let probe = format!(
                    "{operation} addressed by {case} (group {})",
                    if created { "present" } else { "absent" }
                );
                let (name_status, name_answer) = call_in(
                    &by_name_router,
                    &home,
                    method,
                    &template.replace("{}", &encode(&name)),
                    body.as_ref(),
                )
                .await;
                let (arn_status, arn_answer) = call_in(
                    &by_arn_router,
                    &home,
                    method,
                    &template.replace("{}", &encode(&arn)),
                    body.as_ref(),
                )
                .await;

                assert_eq!(
                    name_status, arn_status,
                    "case {probe:?}: the two forms must answer the same status, \
                     got {name_status} by name / {arn_status} by ARN \
                     ({name_answer:?} / {arn_answer:?})"
                );
                // The group's own ARN is the one member whose value differs between the
                // two stores, so it is compared against the store's own group.
                let normalize = |answer: &Value, arn: &str| -> Value {
                    let mut answer = answer.clone();
                    if let Value::Object(map) = &mut answer {
                        for member in ["arn", "investigationGroupArn"] {
                            if map.get(member).and_then(Value::as_str) == Some(arn) {
                                map.insert(member.to_string(), Value::String("<group>".to_string()));
                            }
                        }
                        // A write stamps the record with the instant it ran, which the
                        // two calls need not share.
                        for stamp in ["createdAt", "lastModifiedAt"] {
                            map.remove(stamp);
                        }
                    }
                    answer
                };
                assert_eq!(
                    normalize(&name_answer, &other_arn),
                    normalize(&arn_answer, &arn),
                    "case {probe:?}: the two forms must answer the same body, \
                     got {name_answer:?} by name / {arn_answer:?} by ARN"
                );
                if !created {
                    assert_eq!(
                        (name_status, error_code(&name_answer).as_str()),
                        (404, RESOURCE_NOT_FOUND),
                        "case {probe:?}: an absent group is the modelled 404, \
                         got {name_status} / {name_answer:?}"
                    );
                }
            }
        }
    }
}

/// The NAME form is scoped to the Region the request was signed for, exactly as the ARN
/// form is: each regional endpoint resolves a name against its OWN Region's groups, and
/// a name only another Region holds addresses nothing.
#[tokio::test]
async fn the_name_form_resolves_only_within_the_region_it_is_signed_for() {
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

    // Each endpoint resolves the shared name to its own Region's record.
    for (region, want) in [(&first, &first_arn), (&second, &second_arn)] {
        let (status, body) = call_in(
            &router,
            region,
            "GET",
            &format!("/investigationGroups/{}", encode(shared)),
            None,
        )
        .await;
        assert_eq!(
            (status, body.get("arn").and_then(Value::as_str)),
            (200, Some(want.as_str())),
            "case {region}: the name must resolve this Region's group, \
             got {status} / {body:?}"
        );
    }

    // And a name another Region holds addresses nothing here — through every operation
    // that takes an identifier, so no mutating one reaches across Regions either.
    for (where_from, probe) in [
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

    // None of those refusals reached any Region's record: each still reads back through
    // its own name, with the role it was created with.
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
            &format!("/investigationGroups/{}", encode(name)),
            None,
        )
        .await;
        assert_eq!(
            (
                status,
                body.get("arn").and_then(Value::as_str),
                body.get("roleArn").and_then(Value::as_str)
            ),
            (200, Some(arn.as_str()), Some(ROLE_ARN)),
            "case {region}: the refusals must leave this Region's group as it was, \
             got {status} / {body:?}"
        );
    }
}
