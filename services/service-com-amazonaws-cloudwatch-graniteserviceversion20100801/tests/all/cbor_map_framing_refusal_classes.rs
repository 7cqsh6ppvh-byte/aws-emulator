// SPDX-License-Identifier: CC0-1.0

//! The two layers of an `rpcv2Cbor` request — what could not be READ and what was read and then
//! WEIGHED — asserted over the two ways this wire frames a collection.
//!
//! The rule under test: **on the `rpcv2Cbor` route, a body member whose CBOR item is of a major
//! type the modelled type of that member is never read from never becomes a value at all, so the
//! request is refused by the PROTOCOL — HTTP 400 under the fully qualified, coral
//! service-namespaced `SerializationException` of the framework in front of the service, with
//! `__type` and nothing else in the map — before the constraint walk runs and with no state
//! written; a value that WAS read and then broke a rule the model declares keeps the
//! request-validation class and the clause stating the member and the requirement.** Which of
//! the two a client is answered tells it whether to fix its serializer or fix a value, so the
//! two must not be answered alike.
//!
//! CBOR frames a map and an array either with a COUNT or with a break item, and both framings
//! encode the same request: the class a request earns follows from the item's major type, never
//! from how the body was framed or from where in the map the item sat. The suite beside this one
//! (`cbor_mistyped_members`) spans the modelled types and the item classes over the break-framed
//! form; these rows span the framing, the POSITION of the item inside the map and the operation,
//! with the counted framing — the one a client that knows its own body sends — as every row's
//! first half.
//!
//! The controls are the other half: the same counted bodies carrying items those members ARE read
//! from are served and the model they create is read back, and a statistic that was READ and then
//! fell outside the expression its shape declares keeps the request-validation class with the
//! clause that quotes the expression — the expression the whole value must satisfy, read off the
//! model and rendered by the one reading the suite beside this one owns
//! (`pattern_requirement_over_the_wires`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The entries a client decodes out of an answer on this route: the service's own reader, so this
// suite holds no second definition of it.
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::ops::types::PUT_ANOMALY_DETECTOR_INPUT_SCHEMA;
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::service::cbor_error_envelope::error_entries;

use crate::harness::{build_router, ok};
// The requirement a `@pattern` refusal states, and the two readings it is rendered from: the
// suite that drives the same requirement over the text wires owns them, so this one states
// neither the clause nor the rendering a second time.
use crate::pattern_requirement_over_the_wires::{
    declared_pattern, whole_value_expression, PATTERN_CLAUSE,
};

/// The Smithy service shape this route addresses, as the path names one.
const SERVICE_SHAPE: &str = "GraniteServiceVersion20100801";

/// The member an error envelope names the class in.
const TYPE_MEMBER: &str = "__type";

/// The class the protocol refuses a request it could not read under, as a client resolves it.
const SERIALIZATION: &str = "com.amazon.coral.service#SerializationException";

/// The class a value that WAS read and then broke a rule the model declares is refused under: a
/// different package and a different shape from the one above.
const VALIDATION: &str = "com.amazon.coral.validate#ValidationException";

/// The status both refusals travel under: the caller sent it, so the fault is the caller's.
const REFUSED_STATUS: u16 = 400;

/// The namespace every metric and model of this suite lives in.
const NAMESPACE: &str = "MyApp/CborFraming";

/// How a body frames its maps and arrays: with the number of entries, or with a break item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// The counted form: the header states how many entries follow.
    Counted,
    /// The break-terminated form: the header states no count and a break item closes it.
    Broken,
}

impl Framing {
    /// The name a case states this framing by.
    fn named(self) -> &'static str {
        match self {
            Self::Counted => "a counted map",
            Self::Broken => "a break-framed map",
        }
    }
}

/// One item of a request body, as a client encoded it.
///
/// Built by hand because the generated input TYPE cannot express the request under test: a member
/// given an item of a type the model does not declare for it is exactly what no typed client can
/// send.
enum Item {
    Text(&'static str),
    Whole(i64),
    Decimal(f64),
    Flag(bool),
    List(Vec<Item>),
    Map(Vec<(&'static str, Item)>),
}

/// `item` written as the CBOR it stands for, framed as `framing` frames a collection, with the
/// maintained CBOR implementation the framework's own codec for this protocol is built on.
fn write(encoder: &mut minicbor::Encoder<Vec<u8>>, item: &Item, framing: Framing) {
    match item {
        Item::Text(text) => {
            encoder.str(text).expect("a text item encodes");
        }
        Item::Whole(number) => {
            encoder.i64(*number).expect("a whole number encodes");
        }
        Item::Decimal(number) => {
            encoder.f64(*number).expect("a floating-point number encodes");
        }
        Item::Flag(flag) => {
            encoder.bool(*flag).expect("a flag encodes");
        }
        Item::List(elements) => {
            match framing {
                Framing::Counted => {
                    encoder
                        .array(elements.len() as u64)
                        .expect("a counted array opens");
                }
                Framing::Broken => {
                    encoder.begin_array().expect("an array opens");
                }
            }
            for element in elements {
                write(encoder, element, framing);
            }
            if framing == Framing::Broken {
                encoder.end().expect("an array closes");
            }
        }
        Item::Map(entries) => {
            match framing {
                Framing::Counted => {
                    encoder
                        .map(entries.len() as u64)
                        .expect("a counted map opens");
                }
                Framing::Broken => {
                    encoder.begin_map().expect("a map opens");
                }
            }
            for (name, value) in entries {
                encoder.str(name).expect("a member name encodes");
                write(encoder, value, framing);
            }
            if framing == Framing::Broken {
                encoder.end().expect("a map closes");
            }
        }
    }
}

/// `members` as the body of a request: a CBOR map keyed by the member names the model declares,
/// framed as `framing` frames one.
fn body(members: Vec<(&'static str, Item)>, framing: Framing) -> bytes::Bytes {
    let mut encoder = minicbor::Encoder::new(Vec::new());
    write(&mut encoder, &Item::Map(members), framing);
    bytes::Bytes::from(encoder.into_writer())
}

/// One call on this route: `POST /service/{service}/operation/{operation}` with the protocol's own
/// discriminator, answering the HTTP status and the body as answered.
async fn cbor_call(
    router: &MultiServiceRouter,
    operation: &str,
    payload: bytes::Bytes,
) -> (u16, bytes::Bytes) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("/service/{SERVICE_SHAPE}/operation/{operation}"))
        .header("content-type", "application/cbor")
        .header("accept", "application/cbor")
        .header("smithy-protocol", "rpc-v2-cbor")
        // The SigV4 credential scope is what routes the request to the `monitoring` signing name,
        // exactly as it does for this service's JSON and query calls.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/us-east-1/monitoring/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=deadbeef",
        )
        .body(payload)
        .expect("a well-formed rpcv2Cbor request");
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.into_body())
}

/// The entries the answer's error map carries, as a client decoding it reads them.
fn answered_entries(case: &str, payload: &[u8]) -> Vec<(String, String)> {
    error_entries(payload).unwrap_or_else(|| {
        panic!("case {case:?}: the error body must decode as a CBOR map, got {payload:?}")
    })
}

/// The class the answer names, as a client resolves it.
fn named_class(case: &str, payload: &[u8]) -> String {
    answered_entries(case, payload)
        .into_iter()
        .find(|(member, _)| member == TYPE_MEMBER)
        .map(|(_, value)| value)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the error map must name its class, got {payload:?}")
        })
}

/// The sentence the answer states, or the empty string where it states none.
fn stated_message(case: &str, payload: &[u8]) -> String {
    answered_entries(case, payload)
        .into_iter()
        .find(|(member, _)| member == "message" || member == "Message")
        .map(|(_, value)| value)
        .unwrap_or_default()
}

/// One row of the table: the case, the operation called, and the members of the body it sends in
/// whichever framing the row is run under.
struct Unreadable {
    case: &'static str,
    operation: &'static str,
    members: fn() -> Vec<(&'static str, Item)>,
}

#[tokio::test]
async fn an_item_no_member_reads_is_a_serialization_refusal_in_either_framing() {
    let rows: &[Unreadable] = &[
        Unreadable {
            // The recorded case: a whole number where the string member `Namespace` is modelled,
            // sent as the first entry of the map.
            case: "a whole number at a string member, first in the map",
            operation: "PutMetricData",
            members: || {
                vec![
                    ("Namespace", Item::Whole(5)),
                    ("MetricData", Item::List(Vec::new())),
                ]
            },
        },
        Unreadable {
            // The same two members with the unreadable one LAST: the walk reaches it after an
            // entry it could read, which a counted frame and a broken frame close differently.
            case: "a whole number at a string member, last in the map",
            operation: "PutMetricData",
            members: || {
                vec![
                    ("MetricData", Item::List(Vec::new())),
                    ("Namespace", Item::Whole(5)),
                ]
            },
        },
        Unreadable {
            case: "a map at a list member",
            operation: "PutMetricData",
            members: || {
                vec![
                    ("Namespace", Item::Text(NAMESPACE)),
                    (
                        "MetricData",
                        Item::Map(vec![("MetricName", Item::Text("Latency"))]),
                    ),
                ]
            },
        },
        Unreadable {
            // The member whose shape declares a `@pattern`: the item's type is judged by the
            // reading layer, so the expression is never weighed at all.
            case: "a whole number at the string member a pattern is declared on",
            operation: "PutAnomalyDetector",
            members: || {
                vec![
                    ("Namespace", Item::Text(NAMESPACE)),
                    ("MetricName", Item::Text("Unreadable-Stat")),
                    ("Stat", Item::Whole(5)),
                ]
            },
        },
        Unreadable {
            case: "text at an integer member of a read",
            operation: "DescribeAlarms",
            members: || vec![("MaxRecords", Item::Text("10"))],
        },
        Unreadable {
            case: "a flag at a string member of a read",
            operation: "DescribeAlarmsForMetric",
            members: || {
                vec![
                    ("Namespace", Item::Flag(true)),
                    ("MetricName", Item::Text("Latency")),
                ]
            },
        },
    ];

    let router = build_router();
    for row in rows {
        for framing in [Framing::Counted, Framing::Broken] {
            let case = format!("{} in {}", row.case, framing.named());
            let (status, payload) =
                cbor_call(&router, row.operation, body((row.members)(), framing)).await;
            assert_eq!(
                status, REFUSED_STATUS,
                "case {case:?}: expected HTTP {REFUSED_STATUS}, got {status} with body {:?}",
                String::from_utf8_lossy(&payload)
            );
            let named = named_class(&case, &payload);
            assert_eq!(
                named, SERIALIZATION,
                "case {case:?}: expected the class {SERIALIZATION:?}, got {named:?}"
            );
            let entries = answered_entries(&case, &payload);
            let stated: Vec<&str> = entries.iter().map(|(member, _)| member.as_str()).collect();
            assert_eq!(
                stated,
                vec![TYPE_MEMBER],
                "case {case:?}: expected the map to carry {TYPE_MEMBER:?} alone, got {entries:?}"
            );
        }
    }

    // The refusals above are made before anything is read into an operation's input, so no model
    // one of them named exists — asserted through the implemented read on this service's other
    // wire, which is what a client can see.
    let described = ok(
        &router,
        "DescribeAnomalyDetectors",
        &json!({"Namespace": NAMESPACE, "MetricName": "Unreadable-Stat"}),
    )
    .await;
    let detectors = described
        .get("AnomalyDetectors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        detectors.is_empty(),
        "expected the refused write to leave no anomaly detector behind, got {described}"
    );
}

#[tokio::test]
async fn an_item_the_member_reads_is_served_in_either_framing_and_read_back() {
    // The positive control: each call differs from a refused one only in the item's major type,
    // and what it wrote is read back through the implemented read.
    let router = build_router();
    for framing in [Framing::Counted, Framing::Broken] {
        let case = framing.named();
        let (status, payload) = cbor_call(
            &router,
            "PutMetricData",
            body(
                vec![
                    ("Namespace", Item::Text(NAMESPACE)),
                    (
                        "MetricData",
                        Item::List(vec![Item::Map(vec![
                            ("MetricName", Item::Text("Latency")),
                            ("Value", Item::Decimal(1.5)),
                        ])]),
                    ),
                ],
                framing,
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the metric publish to be served, got {status} with body {:?}",
            String::from_utf8_lossy(&payload)
        );

        let metric_name = match framing {
            Framing::Counted => "Counted-Stat",
            Framing::Broken => "Broken-Stat",
        };
        let (status, payload) = cbor_call(
            &router,
            "PutAnomalyDetector",
            body(
                vec![
                    ("Namespace", Item::Text(NAMESPACE)),
                    ("MetricName", Item::Text(metric_name)),
                    ("Stat", Item::Text("Average")),
                ],
                framing,
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the model to be created, got {status} with body {:?}",
            String::from_utf8_lossy(&payload)
        );

        let described = ok(
            &router,
            "DescribeAnomalyDetectors",
            &json!({"Namespace": NAMESPACE, "MetricName": metric_name}),
        )
        .await;
        let stats: Vec<&str> = described
            .get("AnomalyDetectors")
            .and_then(Value::as_array)
            .map(|detectors| {
                detectors
                    .iter()
                    .filter_map(|detector| {
                        detector
                            .pointer("/SingleMetricAnomalyDetector/Stat")
                            .and_then(Value::as_str)
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            stats,
            vec!["Average"],
            "case {case:?}: expected the read to report the statistic the CBOR call named, got \
             {described}"
        );
    }
}

#[tokio::test]
async fn a_value_that_was_read_keeps_the_request_validation_refusal_and_its_clause() {
    // The other half of the rule: an item the member IS read from becomes a value, so a value
    // outside the expression its shape declares is the WEIGHING layer's refusal — another class,
    // and one that states a clause quoting that expression as the service publishes it.
    let router = build_router();
    for framing in [Framing::Counted, Framing::Broken] {
        let case = format!("a statistic outside the expression in {}", framing.named());
        let (status, payload) = cbor_call(
            &router,
            "PutAnomalyDetector",
            body(
                vec![
                    ("Namespace", Item::Text(NAMESPACE)),
                    ("MetricName", Item::Text("Weighed-Stat")),
                    ("Stat", Item::Text("NotARealStatistic")),
                ],
                framing,
            ),
        )
        .await;
        assert_eq!(
            status, REFUSED_STATUS,
            "case {case:?}: expected HTTP {REFUSED_STATUS}, got {status} with body {:?}",
            String::from_utf8_lossy(&payload)
        );
        let named = named_class(&case, &payload);
        assert_eq!(
            named, VALIDATION,
            "case {case:?}: a value that was READ is the request-validation class, got {named:?}"
        );
        let stated = stated_message(&case, &payload);
        assert!(
            stated.contains(PATTERN_CLAUSE),
            "case {case:?}: the weighing layer states the requirement, got {stated:?}"
        );
        // The expression the clause quotes is the one the whole value must satisfy, read off
        // the model rather than written out here.
        let published =
            whole_value_expression(declared_pattern(PUT_ANOMALY_DETECTOR_INPUT_SCHEMA, "Stat"));
        for quoted in stated.split(PATTERN_CLAUSE).skip(1) {
            assert_eq!(
                quoted, published,
                "case {case:?}: the quoted expression must be what the model's anchors enclosed, \
                 with no anchor kept and no group added"
            );
        }
    }
}
