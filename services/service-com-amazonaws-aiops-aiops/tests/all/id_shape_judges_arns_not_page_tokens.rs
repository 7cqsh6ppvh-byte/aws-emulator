// SPDX-License-Identifier: CC0-1.0

//! Which judge decides what, for the two surfaces that take text a caller says names a
//! group: the id segment of an ARN, and the `nextToken` a page resumes at.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`,
//! restJson1 serialization, the modelled-constraint walk and the handlers — so what is
//! asserted is what a signed AWS SDK request observes.
//!
//! The rule under test: the id SHAPE rule (`state::is_group_id`, read off the last
//! segment of the modelled `InvestigationGroupArn`,
//! `smithy_query(query="shape",shape="InvestigationGroupArn")`) decides whether an ARN
//! addresses a group at all, and nothing else; a resume position is decided by the
//! STORE, so it is served exactly when the Region the request is signed for still holds
//! a group with that id. The two judgements are independent, and each row below drives
//! BOTH surfaces with the same text: `GetInvestigationGroup`, where the shape rule
//! decides whether the text is an address at all, and `ListInvestigationGroups`, where
//! store membership alone decides whether the page resumes. The rows differ along both
//! dimensions the rules generalise over — whether the text is id-shaped (each
//! sub-alphabet the pattern admits, each published length bound and one step past it,
//! characters the pattern excludes) and whether a group of this Region carries it (its
//! own group, another Region's group, a group since deleted, an id no group ever had) —
//! so the rows where the two judges disagree are in the table too.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_aiops_aiops::state;
use smithy_server_runtime::MultiServiceRouter;

/// A role ARN that satisfies the modelled `RoleArn` (len 20..2048, `^arn:.*$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/AIOpsAssistantRole";

/// The canonical emulator account (`engine::EMULATOR_ACCOUNT_ID`) every ARN carries.
const ACCOUNT: &str = "000000000000";

/// The error code an identifier that addresses no group is reported with: this service's
/// modelled `ResourceNotFoundException`
/// (`smithy_query(query="shape",shape="ResourceNotFoundException")`: `@httpError 404`).
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The error code a request the modelled constraints refuse carries
/// (`smithy_query(query="shape",shape="ValidationException")`: `@httpError 400`).
const VALIDATION: &str = "ValidationException";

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

/// Percent-encode everything a URI component may not carry literally — what an SDK does
/// for an `@httpLabel` path segment or an `@httpQuery` value.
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

/// Create a group in `region` that must succeed, and answer its ARN.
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
        .unwrap_or_else(|| panic!("create {name:?} in {region}: no arn in {created:?}"))
        .to_string()
}

/// The id segment of an investigation-group ARN.
fn id_of(arn: &str) -> String {
    arn.rsplit('/')
        .next()
        .unwrap_or_else(|| panic!("an investigation-group ARN carries an id segment: {arn:?}"))
        .to_string()
}

/// An investigation-group ARN in `region` whose id segment is `id`, built the way
/// `state::group_arn` builds one.
fn group_arn(region: &str, id: &str) -> String {
    format!("arn:aws:aiops:{region}:{ACCOUNT}:investigation-group/{id}")
}

/// One text a caller can present as a group id, on either surface.
struct Row {
    /// How a failure names the row.
    case: String,
    /// The text itself.
    text: String,
    /// Whether it is id-shaped: 16 characters from `[A-Za-z0-9]`, the last segment of
    /// the modelled `InvestigationGroupArn`.
    id_shaped: bool,
    /// Whether the Region under test holds a group whose id is exactly this text.
    stored_here: bool,
}

/// Texts no group of the Region under test carries. Their shapes span every published
/// bound of the modelled `[A-Za-z0-9]{16}` segment and one step past it (15 and 17
/// characters, the empty text), each sub-alphabet the pattern admits (upper, lower,
/// digits, mixed) and characters it excludes (hyphen, underscore, slash, space, and a
/// multi-byte character that makes the BYTE length right while the text is still not
/// alphanumeric).
fn unstored_rows() -> Vec<Row> {
    let row = |case: &str, text: String, id_shaped: bool| Row {
        case: case.to_string(),
        text,
        id_shaped,
        stored_here: false,
    };
    vec![
        row("mixed case and digits, no group carries it", "aB3dE5fG7hJ9kL1m".to_string(), true),
        row("all upper case, no group carries it", "ABCDEFGHJKLMNPQR".to_string(), true),
        row("all lower case, no group carries it", "abcdefghjklmnpqr".to_string(), true),
        row("all digits, no group carries it", "0".repeat(state::GROUP_ID_LEN), true),
        row(
            "the largest id the alphabet admits",
            "z".repeat(state::GROUP_ID_LEN),
            true,
        ),
        row("one character short", "a".repeat(state::GROUP_ID_LEN - 1), false),
        row("one character long", "a".repeat(state::GROUP_ID_LEN + 1), false),
        row("empty", String::new(), false),
        row("a hyphen among 16 characters", "aaaaaaa-aaaaaaaa".to_string(), false),
        row(
            "an underscore among 16 characters",
            "aaaaaaa_aaaaaaaa".to_string(),
            false,
        ),
        row("a slash among 16 characters", "aaaaaaa/aaaaaaaa".to_string(), false),
        row("a space among 16 characters", "aaaaaaa aaaaaaaa".to_string(), false),
        // 15 characters, 16 BYTES: the length is right and the text is not alphanumeric.
        row("a multi-byte character", format!("é{}", "a".repeat(14)), false),
    ]
}

/// The id-shape rule judges ARNs and nothing else; a page token is judged by the store.
/// Each row drives both surfaces with the same text, and the rows where the two judges
/// disagree — a perfectly id-shaped id this Region does not hold, including one another
/// Region holds and one this Region held until it was deleted — show that neither
/// judgement can be read off the other.
#[tokio::test]
async fn the_id_shape_rule_judges_arns_while_the_store_judges_page_tokens() {
    let router = emulator();

    // An account holds `state::MAX_INVESTIGATION_GROUPS_PER_REGION` group per Region, so
    // each group below needs its own Region.
    let here = "us-west-2";
    let elsewhere = "eu-central-1";
    let transient = "ap-southeast-4";

    let held = create_ok(&router, here, "the-regions-own-group").await;
    let held_id = id_of(&held);
    let elsewhere_id = id_of(&create_ok(&router, elsewhere, "another-regions-group").await);
    let deleted = create_ok(&router, transient, "since-deleted-group").await;
    let deleted_id = id_of(&deleted);
    let (status, body) = call_in(
        &router,
        transient,
        "DELETE",
        &format!("/investigationGroups/{}", encode(&deleted)),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "the delete that empties {transient} must succeed, got {status} / {body:?}"
    );

    let mut rows = vec![
        Row {
            case: "the Region's own stored id".to_string(),
            text: held_id.clone(),
            id_shaped: true,
            stored_here: true,
        },
        Row {
            case: "an id another Region's group carries".to_string(),
            text: elsewhere_id,
            id_shaped: true,
            stored_here: false,
        },
        Row {
            case: "an id a Region held until the group was deleted".to_string(),
            text: deleted_id,
            id_shaped: true,
            stored_here: false,
        },
    ];
    rows.extend(unstored_rows());

    for Row {
        case,
        text,
        id_shaped,
        stored_here,
    } in &rows
    {
        // The shape judge itself, on the text each surface below is driven with.
        assert_eq!(
            state::is_group_id(text),
            *id_shaped,
            "case {case:?}: the id-shape rule is 16 characters from [A-Za-z0-9], \
             got {:?} for {text:?}",
            state::is_group_id(text)
        );

        // Surface 1 — the ARN resolver, reached through `GetInvestigationGroup`'s
        // `identifier`. The shape rule decides whether the text is an address at all:
        // text that is not id-shaped is no identifier the model admits (400), id-shaped
        // text reaches the resolver and is answered from the Region's store (200 for the
        // group it holds, 404 otherwise).
        let (status, body) = call_in(
            &router,
            here,
            "GET",
            &format!("/investigationGroups/{}", encode(&group_arn(here, text))),
            None,
        )
        .await;
        let (want_status, want_code) = match (*id_shaped, *stored_here) {
            (false, _) => (400, Some(VALIDATION)),
            (true, false) => (404, Some(RESOURCE_NOT_FOUND)),
            (true, true) => (200, None),
        };
        assert_eq!(
            status, want_status,
            "case {case:?}: an ARN whose id segment is {text:?} answers {want_status}, \
             got {status} / {body:?}"
        );
        if let Some(want_code) = want_code {
            assert_eq!(
                error_code(&body),
                want_code,
                "case {case:?}: expected {want_code}, got {body:?}"
            );
        } else {
            assert_eq!(
                body.get("arn").and_then(Value::as_str),
                Some(held.as_str()),
                "case {case:?}: the Region's own group is reported back, got {body:?}"
            );
        }

        // Surface 2 — the page token, which the store judges: it is served exactly when
        // this Region holds a group with that id, whatever shape the text has.
        let (status, body) = call_in(
            &router,
            here,
            "GET",
            &format!(
                "/investigationGroups?nextToken={}",
                encode(&hex::encode(text))
            ),
            None,
        )
        .await;
        if *stored_here {
            assert_eq!(
                status, 200,
                "case {case:?}: a token naming a position this Region holds is served, \
                 got {status} / {body:?}"
            );
            let arns: Vec<&str> = body
                .get("investigationGroups")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: no investigationGroups in {body:?}"))
                .iter()
                .filter_map(|item| item.get("arn").and_then(Value::as_str))
                .collect();
            assert_eq!(
                arns,
                vec![held.as_str()],
                "case {case:?}: the page resumes at that position, got {body:?}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: no group of this Region carries {text:?}, so the token \
                 names no position of this listing, got {status} / {body:?}"
            );
            assert_eq!(
                error_code(&body),
                VALIDATION,
                "case {case:?}: expected {VALIDATION}, got {body:?}"
            );
        }
    }

    // Nothing above changed what a later caller sees: the Region still reports exactly
    // the group it held.
    let (status, body) = call_in(&router, here, "GET", "/investigationGroups", None).await;
    assert_eq!(
        status, 200,
        "after every judgement the listing still answers, got {status} / {body:?}"
    );
    let arns: Vec<&str> = body
        .get("investigationGroups")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("no investigationGroups in {body:?}"))
        .iter()
        .filter_map(|item| item.get("arn").and_then(Value::as_str))
        .collect();
    assert_eq!(
        arns,
        vec![held.as_str()],
        "a judged ARN and a refused token leave the Region's listing as it was, \
         got {body:?}"
    );
}
