// SPDX-License-Identifier: CC0-1.0

//! The request, retry and backup members an HTTP endpoint destination description reports
//! when the create named none.
//!
//! The rule under test: `DescribeDeliveryStream` reports the configuration an HTTP endpoint
//! destination is actually called under, so the members that are in force whether or not
//! the create spelled them out come back materialised — the `RequestConfiguration` Firehose
//! encodes and annotates the request with ("Firehose uses the content encoding to compress
//! the body of a request before sending the request to the destination", `CommonAttributes`
//! "the metadata sent to the HTTP endpoint destination"), the `RetryOptions` window ("the
//! total amount of time that Firehose spends on retries") and the `S3BackupMode` deciding
//! what is parked in Amazon S3 ("You can back up all documents (AllData) or only the
//! documents that Firehose could not deliver" — `FailedDataOnly`). A value the create DID
//! supply is reported as given.
//!
//! The rows differ along what the rule generalises over: WHICH of the three members the
//! create supplies, which half of a partly-supplied `RequestConfiguration` it names, the
//! enum value it names (every value of `ContentEncoding` and of `HttpEndpointS3BackupMode`,
//! from `smithy_query(query="shape",shape="ContentEncoding,HttpEndpointS3BackupMode,
//! HttpEndpointRequestConfiguration,HttpEndpointRetryOptions")`), the retry window at each
//! published bound of its range (`DurationInSeconds` 0..7200) and the number of common
//! attributes, at both bounds of the list's published length (0..50).
//!
//! Every request goes through the real router, so what is asserted is the wire body a
//! client sees. The harness (`Emulator`, `s3_configuration`, `at`) is the lifecycle suite's.

use serde_json::{json, Value};

use crate::delivery_stream_lifecycle::{at, s3_configuration, Emulator};

/// The URL every row's endpoint is called at.
const ENDPOINT_URL: &str = "https://example.com/firehose";

/// The longest `CommonAttributes` list the member admits: "@length min 0 max 50".
const MOST_COMMON_ATTRIBUTES: usize = 50;

/// `count` distinct common attributes, each a name/value pair the member's own constraints
/// admit.
fn common_attributes(count: usize) -> Value {
    let attributes: Vec<Value> = (0..count)
        .map(|index| {
            json!({
                "AttributeName": format!("attribute-{index}"),
                "AttributeValue": format!("value-{index}"),
            })
        })
        .collect();
    Value::Array(attributes)
}

/// One create, and what the description it reads back as must report.
struct Case {
    case: &'static str,
    stream: &'static str,
    /// The members the create adds beside the endpoint and the Amazon S3 location.
    supplied: Value,
    /// `(path inside `HttpEndpointDestinationDescription`, the value it must report)`.
    expected: Vec<(&'static str, Value)>,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "an endpoint destination that supplied none of the three members",
            stream: "http-defaults-none-supplied",
            supplied: json!({}),
            expected: vec![
                ("RequestConfiguration/ContentEncoding", json!("NONE")),
                ("RequestConfiguration/CommonAttributes", json!([])),
                ("RetryOptions/DurationInSeconds", json!(300)),
                ("S3BackupMode", json!("FailedDataOnly")),
            ],
        },
        Case {
            case: "an endpoint destination that named only the content encoding",
            stream: "http-defaults-encoding-only",
            supplied: json!({ "RequestConfiguration": { "ContentEncoding": "GZIP" } }),
            expected: vec![
                ("RequestConfiguration/ContentEncoding", json!("GZIP")),
                ("RequestConfiguration/CommonAttributes", json!([])),
                ("RetryOptions/DurationInSeconds", json!(300)),
                ("S3BackupMode", json!("FailedDataOnly")),
            ],
        },
        Case {
            case: "an endpoint destination that named only one common attribute",
            stream: "http-defaults-attributes-only",
            supplied: json!({
                "RequestConfiguration": { "CommonAttributes": common_attributes(1) },
            }),
            expected: vec![
                ("RequestConfiguration/ContentEncoding", json!("NONE")),
                (
                    "RequestConfiguration/CommonAttributes",
                    common_attributes(1),
                ),
                ("RetryOptions/DurationInSeconds", json!(300)),
            ],
        },
        Case {
            case: "an endpoint destination that named the whole request configuration, \
                   with as many common attributes as the list admits",
            stream: "http-defaults-request-configured",
            supplied: json!({
                "RequestConfiguration": {
                    "ContentEncoding": "NONE",
                    "CommonAttributes": common_attributes(MOST_COMMON_ATTRIBUTES),
                },
            }),
            expected: vec![
                ("RequestConfiguration/ContentEncoding", json!("NONE")),
                (
                    "RequestConfiguration/CommonAttributes",
                    common_attributes(MOST_COMMON_ATTRIBUTES),
                ),
                ("S3BackupMode", json!("FailedDataOnly")),
            ],
        },
        // A retry window of zero is a value, not an absence: it must not be read as
        // "nothing supplied" and replaced by the window Firehose would have applied.
        Case {
            case: "an endpoint destination that asked for no retries at all",
            stream: "http-defaults-no-retries",
            supplied: json!({ "RetryOptions": { "DurationInSeconds": 0 } }),
            expected: vec![
                ("RetryOptions/DurationInSeconds", json!(0)),
                ("RequestConfiguration/ContentEncoding", json!("NONE")),
                ("S3BackupMode", json!("FailedDataOnly")),
            ],
        },
        Case {
            case: "an endpoint destination retrying for the longest window its range admits",
            stream: "http-defaults-longest-retry",
            supplied: json!({ "RetryOptions": { "DurationInSeconds": 7200 } }),
            expected: vec![("RetryOptions/DurationInSeconds", json!(7200))],
        },
        Case {
            case: "an endpoint destination backing up every record",
            stream: "http-defaults-all-data",
            supplied: json!({ "S3BackupMode": "AllData" }),
            expected: vec![
                ("S3BackupMode", json!("AllData")),
                ("RetryOptions/DurationInSeconds", json!(300)),
                ("RequestConfiguration/CommonAttributes", json!([])),
            ],
        },
        Case {
            case: "an endpoint destination that named every one of the three members",
            stream: "http-defaults-all-supplied",
            supplied: json!({
                "RequestConfiguration": {
                    "ContentEncoding": "GZIP",
                    "CommonAttributes": common_attributes(2),
                },
                "RetryOptions": { "DurationInSeconds": 1800 },
                "S3BackupMode": "FailedDataOnly",
            }),
            expected: vec![
                ("RequestConfiguration/ContentEncoding", json!("GZIP")),
                (
                    "RequestConfiguration/CommonAttributes",
                    common_attributes(2),
                ),
                ("RetryOptions/DurationInSeconds", json!(1800)),
                ("S3BackupMode", json!("FailedDataOnly")),
            ],
        },
    ]
}

#[tokio::test]
async fn an_http_endpoint_description_reports_the_request_retry_and_backup_in_force() {
    let emulator = Emulator::new();

    for case in cases() {
        let mut config = json!({
            "EndpointConfiguration": { "Url": ENDPOINT_URL, "Name": "example" },
            "S3Configuration": s3_configuration(),
        });
        for (member, value) in case
            .supplied
            .as_object()
            .expect("the supplied members are an object")
        {
            config[member] = value.clone();
        }

        let (status, created) = emulator
            .call(
                "CreateDeliveryStream",
                json!({
                    "DeliveryStreamName": case.stream,
                    "DeliveryStreamType": "DirectPut",
                    "HttpEndpointDestinationConfiguration": config,
                }),
            )
            .await;
        assert_eq!(status, 200, "case {:?}: create got {created:?}", case.case);

        let (status, described) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": case.stream }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: describe got {described:?}",
            case.case
        );
        // A Firehose stream has one destination, so the description under test is the
        // first.
        let description = described["DeliveryStreamDescription"]["Destinations"][0]
            ["HttpEndpointDestinationDescription"]
            .clone();
        for (path, expected) in &case.expected {
            let actual = at(&description, path);
            assert_eq!(
                actual, expected,
                "case {:?}: expected {path} to be {expected:?}, got {actual:?} in \
                 {description:?}",
                case.case
            );
        }

        // Describing is reporting: a second read answers the same effective configuration,
        // so the first wrote nothing into the store.
        let (status, again) = emulator
            .call(
                "DescribeDeliveryStream",
                json!({ "DeliveryStreamName": case.stream }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {:?}: second describe got {again:?}",
            case.case
        );
        let repeated = again["DeliveryStreamDescription"]["Destinations"][0]
            ["HttpEndpointDestinationDescription"]
            .clone();
        assert_eq!(
            repeated, description,
            "case {:?}: two reads in a row report the same destination, got {repeated:?}",
            case.case
        );
    }
}
