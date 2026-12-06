// SPDX-License-Identifier: CC0-1.0

//! What the MAPS a `PutTargets` entry carries have to satisfy, and WHERE the refusal of one
//! is reported — driven over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`, so routing,
//! deserialization, the modelled-constraint validator and the handler are all exercised.
//!
//! Two rules, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A constraint a map's KEY shape declares is enforced where the map is WRITTEN — the walk
//!    in front of the handler treats a map's key as a path segment rather than as a
//!    constrained leaf — and is reported at the MAP MEMBER, quoting the map the request
//!    carried and listing the key shape's WHOLE declared set inside
//!    `Map keys must satisfy constraint: [ … ]`.
//! 2. A constraint a map's VALUE shape declares is reported at the same MAP MEMBER, quoting
//!    the same map and listing the value shape's whole declared set inside
//!    `Map value must satisfy constraint: [ … ]` — while a constraint the MAP ITSELF broke
//!    keeps its own single clause and quotes the map too.
//!
//! The rows differ along what each rule generalises over: which of the three maps a target
//! can carry is offended (`InputTransformer$InputPathsMap`,
//! `HttpParameters$HeaderParameters`, `HttpParameters$QueryStringParameters`), which
//! constraint of the key or value shape is broken (a length bound, the expression), the SIZE
//! of the offending text (one past the bound, and the bound itself, which is admitted), how
//! many entries the map holds, and the POSITION of the offending target in the request — so
//! the member path is read off the request rather than off a constant.
//!
//! Every bound and expression the rows expect is the MODEL's, written out here rather than
//! imported, so a wrong constant in the implementation cannot make a row pass. Each is cited
//! on the constant that carries it.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The error code every refused input member of this service answers under.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The event pattern every rule below carries.
const PATTERN: &str = r#"{"source":["com.demo.orders"]}"#;

/// `TransformerPaths`: `@length 0..100` over keys targeting `InputTransformerPathKey`
/// (`@length 1..256`, `@pattern ^[A-Za-z0-9\_\-]+$`) and values targeting `TargetInputPath`
/// (`@length 0..256`) — `smithy_query(query="shape",
/// shape="TransformerPaths,InputTransformerPathKey,TargetInputPath")`.
const PATHS_MAP_MAX: usize = 100;
const PATH_KEY_MAX: usize = 256;
const PATH_KEY_MIN: usize = 1;
const PATH_KEY_PATTERN_BODY: &str = r"[A-Za-z0-9\_\-]+";
const PATH_VALUE_MAX: usize = 256;
const PATH_VALUE_MIN: usize = 0;

/// `HeaderParametersMap`: keys target `HeaderKey` (`@length 0..512`,
/// `@pattern ^[!#$%&'*+-.^_`|~0-9a-zA-Z]+$`) and values target `HeaderValue`
/// (`@length 0..512`, `@pattern ^[ \t]*[\x20-\x7E]+([ \t]+[\x20-\x7E]+)*[ \t]*$`) —
/// `smithy_query(query="shape", shape="HeaderParametersMap,HeaderKey,HeaderValue")`. The KEY
/// shape's expression is the one this service publishes as the model declares it, the
/// whole-value pair included (`src/state/published_pattern.rs` holds that reference data);
/// every other expression below is quoted without the pair.
const HEADER_MAX: usize = 512;
const HEADER_MIN: usize = 0;
const HEADER_KEY_PATTERN_BODY: &str = r"^[!#$%&'*+-.^_`|~0-9a-zA-Z]+$";
const HEADER_VALUE_PATTERN_BODY: &str = r"[ \t]*[\x20-\x7E]+([ \t]+[\x20-\x7E]+)*[ \t]*";

/// `QueryStringParametersMap`: keys target `QueryStringKey` (`@length 0..512`,
/// `@pattern ^[^\x00-\x1F\x7F]+$`) and values target `QueryStringValue` (`@length 0..512`,
/// `@pattern ^[^\x00-\x09\x0B\x0C\x0E-\x1F\x7F]+$`) — `smithy_query(query="shape",
/// shape="QueryStringParametersMap,QueryStringKey,QueryStringValue")`.
const QUERY_KEY_PATTERN_BODY: &str = r"[^\x00-\x1F\x7F]+";
const QUERY_VALUE_PATTERN_BODY: &str = r"[^\x00-\x09\x0B\x0C\x0E-\x1F\x7F]+";

/// The template every transformer below renders with: a quoted string, which states a JSON
/// document and names no placeholder, so nothing about these rows turns on the template.
const TEMPLATE: &str = r#""rendered""#;

fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let credential = format!(
        "AKIDTESTTESTTEST/20260101/{REGION}/events/aws4_request, SignedHeaders=host, \
         Signature=0000"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!("AWS4-HMAC-SHA256 Credential={credential}"),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        })
    };
    (status, parsed)
}

/// The wire error code of a failure body (`__type` on awsJson), without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
        .unwrap_or_default()
}

/// The `message` a failure body carries.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The account every ARN below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The ARN of a standard queue of this account in the Region every request is signed for —
/// the target kind these rows use, because none of them is about the target's own resource.
fn queue_arn(name: &str) -> String {
    format!("arn:aws:sqs:{REGION}:{}:{name}", account())
}

/// The ARN of an api destination of this service — the target class `HttpParameters`
/// configures a delivery to, which is what a row carrying that block has to name.
fn api_destination_arn() -> String {
    format!(
        "arn:aws:events:{REGION}:{}:api-destination/map-target/0000-1111",
        account()
    )
}

/// The whole message a refusal of ONE constraint carries: the counted envelope over one
/// clause naming the value, the member and the requirement.
fn one_error(value: &str, member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: {requirement}"
    )
}

/// The `@length` maximum requirement, as a clause states it.
fn at_most(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}

/// The `@length` minimum requirement, as a clause states it.
fn at_least(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// The `@pattern` requirement, as a clause states it: this service publishes an expression
/// without the whole-value anchoring pair the model writes around it
/// (`tests/all/published_pattern_expression.rs` is the rule's own suite).
fn matching(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirement a clause states at a MAP member for a constraint one of its KEYS broke:
/// the key shape's whole declared set, nested.
fn key_set(requirements: &[String]) -> String {
    format!(
        "Map keys must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// The requirement a clause states at a MAP member for a constraint one of its VALUES broke:
/// the value shape's whole declared set, nested.
fn value_set(requirements: &[String]) -> String {
    format!(
        "Map value must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// A map as the value half of a clause quotes one: its entries in KEY order, each
/// `<key>=<value>`, in braces.
fn quoted_map(entries: &[(&str, &str)]) -> String {
    let mut ordered: Vec<(&str, &str)> = entries.to_vec();
    ordered.sort_by_key(|(key, _)| *key);
    let rendered: Vec<String> = ordered
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    format!("{{{}}}", rendered.join(", "))
}

/// The member path a clause about the map at `below_target` of the target at `index` (0-based)
/// is stated at, written out here rather than imported.
fn map_member(index: usize, below_target: &str) -> String {
    format!("targets.{}.member.{below_target}", index + 1)
}

/// A rule on the default bus carrying [`PATTERN`], asserted to be accepted.
async fn given_rule(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = call(
        router,
        "PutRule",
        &json!({ "Name": name, "EventPattern": PATTERN }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRule {name} answered {status} {body}"
    );
}

/// The ids of the targets `rule` carries.
async fn listed_target_ids(router: &MultiServiceRouter, case: &str, rule: &str) -> Vec<String> {
    let (status, body) = call(router, "ListTargetsByRule", &json!({ "Rule": rule })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule answered {status} {body}"
    );
    body["Targets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|target| target["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The stored target `id` of `rule`, as a read reports it.
async fn listed_target(router: &MultiServiceRouter, case: &str, rule: &str, id: &str) -> Value {
    let (status, body) = call(router, "ListTargetsByRule", &json!({ "Rule": rule })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTargetsByRule answered {status} {body}"
    );
    body["Targets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|target| target["Id"].as_str() == Some(id))
        .unwrap_or(Value::Null)
}

/// One row of either table: the map the target carries, the entries it holds, where in the
/// request the target sits, and the whole message the refusal must carry (`None` for a row
/// the service takes).
struct Row {
    case: &'static str,
    /// The `Target` member tree the map sits at, as the clause's member path spells it.
    below_target: &'static str,
    /// The entries the map holds.
    entries: Vec<(String, String)>,
    /// How many targets precede the one carrying the map, so the clause's position is read
    /// off the request.
    preceding: usize,
    /// The whole refusal message, or `None` when the target must be installed.
    refusal: Option<String>,
}

/// The `Target` the row writes: the map it carries, under the member tree it sits at.
///
/// The target's ARN is the one its own map BELONGS to: `HttpParameters` configures a
/// delivery to an API Gateway endpoint or an API destination and is refused outright on a
/// target of any other class (`tests/all/target_parameter_block_applicability.rs` is that
/// rule's own table), so these rows carry it on an api destination and the transformer's
/// rows — a member every class of target shares — on a queue.
fn target_with(row: &Row, id: &str) -> Value {
    let map: Value = row
        .entries
        .iter()
        .map(|(key, value)| (key.clone(), Value::String(value.clone())))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    let mut target = json!({ "Id": id, "Arn": queue_arn("map-target") });
    match row.below_target {
        "inputTransformer.inputPathsMap" => {
            target["InputTransformer"] =
                json!({ "InputPathsMap": map, "InputTemplate": TEMPLATE });
        }
        "httpParameters.headerParameters" => {
            target["Arn"] = json!(api_destination_arn());
            target["HttpParameters"] = json!({ "HeaderParameters": map });
        }
        "httpParameters.queryStringParameters" => {
            target["Arn"] = json!(api_destination_arn());
            target["HttpParameters"] = json!({ "QueryStringParameters": map });
        }
        other => panic!("case {:?}: no map is written at {other}", row.case),
    }
    target
}

/// Run one row: write the target (behind `preceding` sound ones) and assert the answer.
async fn run(router: &MultiServiceRouter, index: usize, row: &Row) {
    let case = row.case;
    let rule = format!("map-member-{index}");
    given_rule(router, case, &rule).await;
    let offender = "offending-target";
    let mut targets: Vec<Value> = (0..row.preceding)
        .map(|position| {
            json!({
                "Id": format!("sound-{position}"),
                "Arn": queue_arn(&format!("sound-{position}")),
            })
        })
        .collect();
    targets.push(target_with(row, offender));

    let (status, body) = call(
        router,
        "PutTargets",
        &json!({ "Rule": rule, "Targets": targets }),
    )
    .await;

    match &row.refusal {
        Some(expected) => {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the request to be refused, got {status} {body}"
            );
            assert_eq!(
                error_code(&body),
                VALIDATION_EXCEPTION,
                "case {case:?}: expected {VALIDATION_EXCEPTION}, got {body}"
            );
            let actual = error_message(&body);
            assert_eq!(
                &actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            // A refused request is refused WHOLE: not even the sound targets ahead of the
            // offender are installed.
            let listed = listed_target_ids(router, case, &rule).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: a refused request installs no target, got {listed:?}"
            );
        }
        None => {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the target to be installed, got {status} {body}"
            );
            assert_eq!(
                body["FailedEntryCount"],
                json!(0),
                "case {case:?}: PutTargets reported a failed entry: {body}"
            );
            // The map that was accepted is the map a reader gets back, entry for entry.
            let stored = listed_target(router, case, &rule, offender).await;
            let read = read_map(&stored, row.below_target);
            let expected: Vec<(String, String)> = sorted(&row.entries);
            assert_eq!(
                read, expected,
                "case {case:?}: expected the stored map {expected:?}, got {read:?}"
            );
        }
    }
}

/// The map the stored target `target` carries at `below_target`, entries sorted by key.
fn read_map(target: &Value, below_target: &str) -> Vec<(String, String)> {
    let member = match below_target {
        "inputTransformer.inputPathsMap" => &target["InputTransformer"]["InputPathsMap"],
        "httpParameters.headerParameters" => &target["HttpParameters"]["HeaderParameters"],
        _ => &target["HttpParameters"]["QueryStringParameters"],
    };
    let held: Vec<(String, String)> = member
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    (key.clone(), value.as_str().unwrap_or_default().to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    sorted(&held)
}

/// `entries` in key order.
fn sorted(entries: &[(String, String)]) -> Vec<(String, String)> {
    let mut ordered = entries.to_vec();
    ordered.sort();
    ordered
}

/// One entry, as a row states it.
fn entry(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// A JSON reference path of exactly `length` characters, which is a path this service
/// evaluates: `$.detail.` followed by a member name of the remaining width.
fn path_of_length(length: usize) -> String {
    let head = "$.detail.";
    format!("{head}{}", "p".repeat(length - head.len()))
}

/// RULE 1: a constraint a map's KEY shape declares is refused where the map is written, and
/// reported at the MAP MEMBER over the key shape's whole declared set.
#[tokio::test]
async fn a_map_key_constraint_is_reported_at_the_map_member_over_the_whole_key_set() {
    let router = emulator();
    let path_key_set = key_set(&[
        at_most(PATH_KEY_MAX),
        at_least(PATH_KEY_MIN),
        matching(PATH_KEY_PATTERN_BODY),
    ]);
    let header_key_set = key_set(&[
        at_most(HEADER_MAX),
        at_least(HEADER_MIN),
        matching(HEADER_KEY_PATTERN_BODY),
    ]);
    let query_key_set = key_set(&[
        at_most(HEADER_MAX),
        at_least(HEADER_MIN),
        matching(QUERY_KEY_PATTERN_BODY),
    ]);

    let over_long_key = "k".repeat(PATH_KEY_MAX + 1);
    let longest_key = "k".repeat(PATH_KEY_MAX);
    let over_long_header_key = "h".repeat(HEADER_MAX + 1);
    let longest_header_key = "h".repeat(HEADER_MAX);
    let path = "$.detail.amount";

    let rows = [
        Row {
            case: "an InputPathsMap key one character past InputTransformerPathKey's maximum",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry(&over_long_key, path)],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[(over_long_key.as_str(), path)]),
                &map_member(0, "inputTransformer.inputPathsMap"),
                &path_key_set,
            )),
        },
        Row {
            case: "an InputPathsMap key of exactly that maximum, which is admitted",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry(&longest_key, path)],
            preceding: 0,
            refusal: None,
        },
        Row {
            case: "an InputPathsMap key outside the key shape's expression",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("has space", path)],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("has space", path)]),
                &map_member(0, "inputTransformer.inputPathsMap"),
                &path_key_set,
            )),
        },
        Row {
            case: "an InputPathsMap key naming a member in dot notation, which the \
                   expression excludes",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("detail.amount", path)],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("detail.amount", path)]),
                &map_member(0, "inputTransformer.inputPathsMap"),
                &path_key_set,
            )),
        },
        Row {
            case: "an EMPTY InputPathsMap key, which is past the key shape's minimum",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("", path)],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("", path)]),
                &map_member(0, "inputTransformer.inputPathsMap"),
                &path_key_set,
            )),
        },
        Row {
            case: "every character class the key expression admits",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("aZ9_-", path)],
            preceding: 0,
            refusal: None,
        },
        Row {
            case: "one sound entry beside an offending one: one offending map is one error",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("sound", path), entry("bad key", path)],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("sound", path), ("bad key", path)]),
                &map_member(0, "inputTransformer.inputPathsMap"),
                &path_key_set,
            )),
        },
        Row {
            case: "the offending target SECOND in the request: the position is the request's",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("bad key", path)],
            preceding: 1,
            refusal: Some(one_error(
                &quoted_map(&[("bad key", path)]),
                &map_member(1, "inputTransformer.inputPathsMap"),
                &path_key_set,
            )),
        },
        Row {
            case: "a header parameter key one character past HeaderKey's maximum",
            below_target: "httpParameters.headerParameters",
            entries: vec![entry(&over_long_header_key, "v")],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[(over_long_header_key.as_str(), "v")]),
                &map_member(0, "httpParameters.headerParameters"),
                &header_key_set,
            )),
        },
        Row {
            case: "a header parameter key of exactly that maximum, which is admitted",
            below_target: "httpParameters.headerParameters",
            entries: vec![entry(&longest_header_key, "v")],
            preceding: 0,
            refusal: None,
        },
        Row {
            case: "a header parameter key outside HeaderKey's expression",
            below_target: "httpParameters.headerParameters",
            entries: vec![entry("bad header", "v")],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("bad header", "v")]),
                &map_member(0, "httpParameters.headerParameters"),
                &header_key_set,
            )),
        },
        Row {
            case: "a query string key outside QueryStringKey's expression",
            below_target: "httpParameters.queryStringParameters",
            entries: vec![entry("\u{1}", "v")],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("\u{1}", "v")]),
                &map_member(0, "httpParameters.queryStringParameters"),
                &query_key_set,
            )),
        },
        Row {
            case: "a query string key the expression admits, spaces and all",
            below_target: "httpParameters.queryStringParameters",
            entries: vec![entry("a key", "v")],
            preceding: 0,
            refusal: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        run(&router, index, row).await;
    }
}

/// RULE 2: a constraint a map's VALUE shape declares is reported at the MAP MEMBER over the
/// value shape's whole declared set, and a constraint the MAP ITSELF broke keeps its own
/// single clause — both quoting the map the request carried.
#[tokio::test]
async fn a_map_value_constraint_is_reported_at_the_map_member_over_the_whole_value_set() {
    let router = emulator();
    let path_value_set = value_set(&[at_most(PATH_VALUE_MAX), at_least(PATH_VALUE_MIN)]);
    let header_value_set = value_set(&[
        at_most(HEADER_MAX),
        at_least(HEADER_MIN),
        matching(HEADER_VALUE_PATTERN_BODY),
    ]);
    let query_value_set = value_set(&[
        at_most(HEADER_MAX),
        at_least(HEADER_MIN),
        matching(QUERY_VALUE_PATTERN_BODY),
    ]);

    let over_long_path = "p".repeat(PATH_VALUE_MAX + 1);
    let longest_path = path_of_length(PATH_VALUE_MAX);
    let over_long_header_value = "v".repeat(HEADER_MAX + 1);
    let longest_header_value = "v".repeat(HEADER_MAX);

    let rows = [
        Row {
            case: "an InputPathsMap value one character past TargetInputPath's maximum",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("amount", &over_long_path)],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("amount", over_long_path.as_str())]),
                &map_member(0, "inputTransformer.inputPathsMap"),
                &path_value_set,
            )),
        },
        Row {
            case: "an InputPathsMap value of exactly that maximum, which is admitted",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("amount", &longest_path)],
            preceding: 0,
            refusal: None,
        },
        Row {
            case: "one sound value beside an over-long one: one offending map is one error",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![
                entry("amount", "$.detail.amount"),
                entry("zone", &over_long_path),
            ],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[
                    ("amount", "$.detail.amount"),
                    ("zone", over_long_path.as_str()),
                ]),
                &map_member(0, "inputTransformer.inputPathsMap"),
                &path_value_set,
            )),
        },
        Row {
            case: "the offending target SECOND in the request: the position is the request's",
            below_target: "inputTransformer.inputPathsMap",
            entries: vec![entry("amount", &over_long_path)],
            preceding: 1,
            refusal: Some(one_error(
                &quoted_map(&[("amount", over_long_path.as_str())]),
                &map_member(1, "inputTransformer.inputPathsMap"),
                &path_value_set,
            )),
        },
        Row {
            case: "a header parameter value one character past HeaderValue's maximum",
            below_target: "httpParameters.headerParameters",
            entries: vec![entry("h", &over_long_header_value)],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("h", over_long_header_value.as_str())]),
                &map_member(0, "httpParameters.headerParameters"),
                &header_value_set,
            )),
        },
        Row {
            case: "a header parameter value of exactly that maximum, which is admitted",
            below_target: "httpParameters.headerParameters",
            entries: vec![entry("h", &longest_header_value)],
            preceding: 0,
            refusal: None,
        },
        Row {
            case: "a query string value outside QueryStringValue's expression",
            below_target: "httpParameters.queryStringParameters",
            entries: vec![entry("q", "\u{1}")],
            preceding: 0,
            refusal: Some(one_error(
                &quoted_map(&[("q", "\u{1}")]),
                &map_member(0, "httpParameters.queryStringParameters"),
                &query_value_set,
            )),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        run(&router, index, row).await;
    }
}

/// A constraint the MAP ITSELF broke keeps its own single clause — the one bound that failed,
/// not the entry shape's set — and quotes the map the request carried, entry for entry: the
/// rows differ along how many entries the map holds, one past the bound and the bound itself.
#[tokio::test]
async fn the_maps_own_bound_is_one_clause_quoting_every_entry_sent() {
    let router = emulator();
    let member = map_member(0, "inputTransformer.inputPathsMap");

    // (case, how many entries, the whole refusal or `None`)
    let sizes: [(&str, usize, bool); 3] = [
        ("one entry past TransformerPaths' maximum", PATHS_MAP_MAX + 1, true),
        ("exactly that maximum, which is admitted", PATHS_MAP_MAX, false),
        ("one entry", 1, false),
    ];

    for (index, &(case, count, refused)) in sizes.iter().enumerate() {
        let entries: Vec<(String, String)> = (0..count)
            .map(|position| entry(&format!("p{position}"), &format!("$.detail.p{position}")))
            .collect();
        let quoted: Vec<(&str, &str)> = entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let row = Row {
            case,
            below_target: "inputTransformer.inputPathsMap",
            entries: entries.clone(),
            preceding: 0,
            refusal: refused.then(|| {
                one_error(&quoted_map(&quoted), &member, &at_most(PATHS_MAP_MAX))
            }),
        };
        run(&router, 100 + index, &row).await;
    }
}
