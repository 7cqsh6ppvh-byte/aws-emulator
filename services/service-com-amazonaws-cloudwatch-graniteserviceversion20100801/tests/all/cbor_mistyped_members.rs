// SPDX-License-Identifier: CC0-1.0

//! The class this service's `rpcv2Cbor` route answers a body member it could not READ with.
//!
//! The rule under test: **on the `rpcv2Cbor` route, a body member whose CBOR item is of a major
//! type the modelled type of that member is never read from never becomes a value at all, so
//! the request is refused by the protocol — HTTP 400 under the fully qualified, coral-namespaced
//! `SerializationException` of the framework in front of the service, with `__type` and NOTHING
//! else in the map — before the constraint walk runs and with no state written.** A value that
//! WAS read and then broke a rule the model declares is the other layer's refusal: it keeps the
//! request-validation class and the clause that states the member and the requirement. A client
//! branching on the class decides from it whether to fix its serializer or fix a value, so the
//! two must never be answered alike — and the serialization class carries no message, so a
//! codec's internal diagnostic never reaches a client.
//!
//! The rows differ along what the rule generalises over: the MODELLED TYPE of the member (a
//! double, an integer, a string, an enumerated string, a boolean, a timestamp, a list, a
//! structure), the CLASS of item the request sent for it (text, a whole number, a fraction, a
//! flag, a byte string, an array, a map), and the OPERATION the member belongs to — the
//! recorded case (a text `Threshold` on `PutMetricAlarm`) being one row of it.
//!
//! The controls are the other half: the same calls with items those members ARE read from are
//! served, a key the input shape does not declare is ignored as the codec ignores it, and a
//! value that was read and then fell outside its declared range keeps the request-validation
//! class with its sentence.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The entries a client decodes out of an answer on this route: the service's own reader, so
// this suite holds no second definition of it.
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::service::cbor_error_envelope::error_entries;

use crate::harness::{build_router, call};

/// The Smithy service shape this route addresses, as the path names one.
const SERVICE_SHAPE: &str = "GraniteServiceVersion20100801";

/// The member an error envelope names the class in.
const TYPE_MEMBER: &str = "__type";

/// The class the protocol refuses a request it could not read under, as a client resolves it.
const SERIALIZATION: &str = "com.amazon.coral.service#SerializationException";

/// The class a value that WAS read and then broke a rule the model declares is refused under:
/// the request-validation layer in front of the service, which is a DIFFERENT class in a
/// different package (`service::query_compatible_errors::VALIDATION`).
const VALIDATION: &str = "com.amazon.coral.validate#ValidationException";

/// The status such a refusal travels under: the caller sent something no operation could be
/// given, so it is the caller's own error.
const UNREADABLE_STATUS: u16 = 400;

/// One item of a request body, as a client encoded it.
///
/// Built by hand because the generated input TYPE cannot express the request under test: a
/// member given an item of a type the model does not declare for it is exactly what no typed
/// client can send.
enum Item {
    Text(&'static str),
    Whole(i64),
    Decimal(f64),
    Flag(bool),
    Bytes(&'static [u8]),
    List(Vec<Item>),
    Map(Vec<(&'static str, Item)>),
}

/// `item` written as the CBOR it stands for, with the maintained CBOR implementation the
/// framework's own codec for this protocol is built on.
fn write(encoder: &mut minicbor::Encoder<Vec<u8>>, item: &Item) {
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
        Item::Bytes(bytes) => {
            encoder.bytes(bytes).expect("a byte string encodes");
        }
        Item::List(elements) => {
            encoder.begin_array().expect("an array opens");
            for element in elements {
                write(encoder, element);
            }
            encoder.end().expect("an array closes");
        }
        Item::Map(entries) => {
            encoder.begin_map().expect("a map opens");
            for (name, value) in entries {
                encoder.str(name).expect("a member name encodes");
                write(encoder, value);
            }
            encoder.end().expect("a map closes");
        }
    }
}

/// `members` as the body of a request: a CBOR map keyed by the member names the model declares,
/// which is how `rpcv2Cbor` names a structure's members.
fn body(members: Vec<(&'static str, Item)>) -> bytes::Bytes {
    let mut encoder = minicbor::Encoder::new(Vec::new());
    write(&mut encoder, &Item::Map(members));
    bytes::Bytes::from(encoder.into_writer())
}

/// A valid static-threshold alarm definition, with every member carrying an item its modelled
/// type IS read from, and `patch` replacing the one member a row is about.
///
/// Every row sends the same alarm and differs in that one member, so what each asserts is the
/// member it changed and nothing else.
fn alarm_body(name: &'static str, patch: Option<(&'static str, Item)>) -> bytes::Bytes {
    let mut members: Vec<(&'static str, Item)> = vec![
        ("AlarmName", Item::Text(name)),
        ("Namespace", Item::Text("Custom/Alarms")),
        ("MetricName", Item::Text("Latency")),
        ("Statistic", Item::Text("Average")),
        ("Period", Item::Whole(60)),
        ("EvaluationPeriods", Item::Whole(1)),
        ("Threshold", Item::Decimal(10.0)),
        ("ComparisonOperator", Item::Text("GreaterThanThreshold")),
    ];
    if let Some((member, item)) = patch {
        members.retain(|(declared, _)| *declared != member);
        members.push((member, item));
    }
    body(members)
}

/// One call on this route: `POST /service/{service}/operation/{operation}` with the protocol's
/// own discriminator, answering the HTTP status and the body as answered.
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
        // The SigV4 credential scope is what routes the request to the `monitoring` signing
        // name, exactly as it does for this service's JSON and query calls.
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
fn answered_entries(case: &str, body: &[u8]) -> Vec<(String, String)> {
    error_entries(body).unwrap_or_else(|| {
        panic!("case {case:?}: the error body must decode as a CBOR map, got {body:?}")
    })
}

/// The class the answer names, as a client resolves it.
fn named_class(case: &str, body: &[u8]) -> String {
    answered_entries(case, body)
        .into_iter()
        .find(|(member, _)| member == TYPE_MEMBER)
        .map(|(_, value)| value)
        .unwrap_or_else(|| panic!("case {case:?}: the error map must name its class, got {body:?}"))
}

/// One row of a control table: the case, and the request body that case sends.
///
/// The body is a function rather than a value because each row builds its own CBOR map, and a
/// named type because the tuple of the two is what a table of such rows holds.
type BodyCase = (&'static str, fn() -> bytes::Bytes);

/// One row of the table: the case, the operation called, the body sent.
struct Unreadable {
    case: &'static str,
    operation: &'static str,
    body: fn() -> bytes::Bytes,
}

#[tokio::test]
async fn an_item_no_modelled_member_reads_is_a_serialization_refusal_stating_nothing() {
    let rows: &[Unreadable] = &[
        Unreadable {
            // The recorded case: text where a `double` is modelled.
            case: "text at a double member",
            operation: "PutMetricAlarm",
            body: || alarm_body("cbor-mistyped-threshold", Some(("Threshold", Item::Text("high")))),
        },
        Unreadable {
            case: "a flag at a double member",
            operation: "PutMetricAlarm",
            body: || alarm_body("cbor-flag-threshold", Some(("Threshold", Item::Flag(true)))),
        },
        Unreadable {
            case: "text at an integer member",
            operation: "PutMetricAlarm",
            body: || alarm_body("cbor-text-period", Some(("Period", Item::Text("60")))),
        },
        Unreadable {
            case: "a number at a string member",
            operation: "PutMetricAlarm",
            body: || alarm_body("cbor-number-namespace", Some(("Namespace", Item::Whole(7)))),
        },
        Unreadable {
            case: "a number at an enumerated string member",
            operation: "PutMetricAlarm",
            body: || alarm_body("cbor-number-statistic", Some(("Statistic", Item::Whole(1)))),
        },
        Unreadable {
            case: "text at a boolean member",
            operation: "PutMetricAlarm",
            body: || {
                alarm_body(
                    "cbor-text-actions-enabled",
                    Some(("ActionsEnabled", Item::Text("true"))),
                )
            },
        },
        Unreadable {
            case: "text at a list member",
            operation: "PutMetricAlarm",
            body: || {
                alarm_body(
                    "cbor-text-alarm-actions",
                    Some(("AlarmActions", Item::Text("arn:aws:sns:us-east-1:000000000000:t"))),
                )
            },
        },
        Unreadable {
            case: "a byte string at a string member",
            operation: "PutMetricAlarm",
            body: || {
                alarm_body(
                    "cbor-bytes-alarm-name",
                    Some(("AlarmName", Item::Bytes(b"cbor-bytes-name"))),
                )
            },
        },
        Unreadable {
            case: "a map at a list member",
            operation: "PutMetricAlarm",
            body: || {
                alarm_body(
                    "cbor-map-dimensions",
                    Some((
                        "Dimensions",
                        Item::Map(vec![("Name", Item::Text("InstanceId"))]),
                    )),
                )
            },
        },
        Unreadable {
            case: "an array at a structure member of another operation",
            operation: "PutAlarmMuteRule",
            body: || {
                body(vec![
                    ("Name", Item::Text("cbor-array-rule")),
                    ("Rule", Item::List(vec![Item::Text("cron(0 0 * * ? *)")])),
                ])
            },
        },
        Unreadable {
            case: "text at an integer member of a read",
            operation: "DescribeAlarms",
            body: || body(vec![("MaxRecords", Item::Text("10"))]),
        },
        Unreadable {
            case: "a flag at a timestamp member of a read",
            operation: "GetMetricStatistics",
            body: || {
                body(vec![
                    ("Namespace", Item::Text("Custom/Alarms")),
                    ("MetricName", Item::Text("Latency")),
                    ("StartTime", Item::Flag(true)),
                    ("EndTime", Item::Whole(1_767_225_600)),
                    ("Period", Item::Whole(60)),
                ])
            },
        },
        Unreadable {
            case: "text at a list member of a write",
            operation: "PutMetricData",
            body: || {
                body(vec![
                    ("Namespace", Item::Text("Custom/Alarms")),
                    ("MetricData", Item::Text("Latency")),
                ])
            },
        },
    ];

    let router = build_router();
    for row in rows {
        let (status, payload) = cbor_call(&router, row.operation, (row.body)()).await;
        assert_eq!(
            status, UNREADABLE_STATUS,
            "case {:?}: expected HTTP {UNREADABLE_STATUS}, got {status} with body {:?}",
            row.case,
            String::from_utf8_lossy(&payload)
        );
        let named = named_class(row.case, &payload);
        assert_eq!(
            named, SERIALIZATION,
            "case {:?}: expected the class {SERIALIZATION:?}, got {named:?}",
            row.case
        );
        let entries = answered_entries(row.case, &payload);
        let stated: Vec<&str> = entries.iter().map(|(member, _)| member.as_str()).collect();
        assert_eq!(
            stated,
            vec![TYPE_MEMBER],
            "case {:?}: expected the map to carry {TYPE_MEMBER:?} alone, got {entries:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_refused_write_leaves_no_alarm_behind() {
    // The refusal is made before anything is read into the operation's input, so nothing of the
    // request takes effect — asserted through the implemented read, on this service's other
    // wire, so what is checked is the state a client can see rather than a layer's own report.
    let router = build_router();
    let name = "cbor-mistyped-threshold-no-alarm";
    let (status, payload) = cbor_call(
        &router,
        "PutMetricAlarm",
        alarm_body(name, Some(("Threshold", Item::Text("high")))),
    )
    .await;
    assert_eq!(
        status, UNREADABLE_STATUS,
        "expected HTTP {UNREADABLE_STATUS}, got {status} with body {:?}",
        String::from_utf8_lossy(&payload)
    );
    let (described, answer) = call(&router, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
    assert_eq!(
        described, 200,
        "expected the read to be served, got {described} with {answer}"
    );
    let alarms = answer["MetricAlarms"].as_array().cloned().unwrap_or_default();
    assert!(
        alarms.is_empty(),
        "expected no alarm named {name:?} to exist, got {answer}"
    );
}

#[tokio::test]
async fn an_item_the_member_reads_is_served() {
    // The positive control: each row carries an item the member's modelled type IS read from —
    // including the two forms a number takes at a floating-point member, and a key the input
    // shape does not declare, which the codec ignores.
    let rows: &[BodyCase] = &[
        ("a fraction at the double member", || {
            alarm_body("cbor-read-fraction", Some(("Threshold", Item::Decimal(10.5))))
        }),
        ("a whole number at the double member", || {
            alarm_body("cbor-read-whole", Some(("Threshold", Item::Whole(10))))
        }),
        ("a flag at the boolean member", || {
            alarm_body(
                "cbor-read-actions-enabled",
                Some(("ActionsEnabled", Item::Flag(false))),
            )
        }),
        ("an array at the list member", || {
            alarm_body(
                "cbor-read-dimensions",
                Some((
                    "Dimensions",
                    Item::List(vec![Item::Map(vec![
                        ("Name", Item::Text("InstanceId")),
                        ("Value", Item::Text("i-0123456789abcdef0")),
                    ])]),
                )),
            )
        }),
        ("a key the input shape does not declare", || {
            alarm_body("cbor-read-undeclared", Some(("NotAModelledMember", Item::Text("x"))))
        }),
    ];

    let router = build_router();
    for (case, body) in rows {
        let (status, payload) = cbor_call(&router, "PutMetricAlarm", body()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the call to be served, got {status} with body {:?}",
            String::from_utf8_lossy(&payload)
        );
    }
}

#[tokio::test]
async fn a_value_that_was_read_keeps_the_request_validation_refusal() {
    // The other half of the rule: an item the member IS read from becomes a value, so a value
    // outside the range the model declares for it is the WEIGHING layer's refusal — another
    // class, and one that states a sentence. The rows span the two members of this request the
    // model declares a range on.
    let router = build_router();
    let rows: &[BodyCase] = &[
        ("a period below its declared minimum", || {
            alarm_body("cbor-read-period-zero", Some(("Period", Item::Whole(0))))
        }),
        ("an evaluation count below its declared minimum", || {
            alarm_body(
                "cbor-read-evaluation-zero",
                Some(("EvaluationPeriods", Item::Whole(0))),
            )
        }),
    ];
    for (case, body) in rows {
        let (status, payload) = cbor_call(&router, "PutMetricAlarm", body()).await;
        assert_eq!(
            status, UNREADABLE_STATUS,
            "case {case:?}: expected HTTP {UNREADABLE_STATUS}, got {status} with body {:?}",
            String::from_utf8_lossy(&payload)
        );
        let named = named_class(case, &payload);
        assert_eq!(
            named, VALIDATION,
            "case {case:?}: a value that was READ is the request-validation class, got {named:?}"
        );
        let entries = answered_entries(case, &payload);
        let message = entries
            .iter()
            .find(|(member, _)| member == "message" || member == "Message")
            .map(|(_, value)| value.clone());
        assert!(
            message.is_some_and(|stated| !stated.is_empty()),
            "case {case:?}: the weighing layer states a sentence, got {entries:?}"
        );
    }
}
