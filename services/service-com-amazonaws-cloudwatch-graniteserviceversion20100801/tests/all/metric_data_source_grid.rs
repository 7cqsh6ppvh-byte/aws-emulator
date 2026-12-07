// SPDX-License-Identifier: CC0-1.0

//! Where a `LAMBDA()` data source's datapoints are REPORTED: the grid the query asks over.
//!
//! Driven end to end over the wire through the real `MultiServiceRouter` with CloudWatch and
//! AWS Lambda on one engine, so what is asserted is what a client sees after a RUNNING
//! connector answered.
//!
//! The rule asserted: a data source answers with the series itself rather than with
//! observations CloudWatch aggregates, so a point it returned is a datapoint of the answer only
//! where it falls ON a slot of the request's own grid — the `Period`-wide steps of the
//! requested range. A point outside the range, one that falls between two slots and a second
//! point for a slot already answered are none of the series the query asked for: they are
//! dropped, and the result then SAYS that points were dropped rather than reporting a shorter
//! series with nothing said about it.
//!
//! The rows differ along what the rule generalises over: WHERE the connector's points sit
//! relative to the grid (exactly on it, finer than it, before the range, at and past its end,
//! half a period off every slot, half a period off ONE slot with the rest on it, a quarter of a
//! period off a later slot, twice on one slot) and the GRANULARITY the query asks at (one set of
//! points read at the period it was produced at and at two coarser ones), so the expected series
//! of each row follows from the rule rather than from one recorded answer.
//!
//! A row whose answer is only PARTLY off the grid is the one a client notices: the slots it hit
//! are reported, the instant between two of them is not, and the single note about the dropping
//! arrives beside the points that survived.

use std::io::Write as _;

use base64::Engine as _;
use serde_json::{json, Value};

use crate::harness::{Emulator, REGION};
use crate::lambda_alarm_actions::{emulator_with_lambda, lambda, until_active};
use crate::metric_data_source_queries::{
    grant_data_source, messages_of, result_of, timestamps_of,
};

/// One minute, in the epoch seconds the windows below are measured in.
const MINUTE: f64 = 60.0;

/// The module and attribute the deployment package carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The role the created connector names. No IAM store is mounted here, so it is a value the
/// create carries rather than a record this suite relies on.
const ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";

/// What a result says when the connector returned points that are no datapoints of the series
/// the query asked for, written as AWS words it rather than as the crate's own constant.
const DROPPED_NOTE: &str = "One or more data points were dropped from the time series returned \
     by the Lambda function as not aligned with request range and period";

/// The `Code` that note carries: the data-source FUNCTION is what the result is attributed to.
const DROPPED_CODE: &str = "Lambda";

/// The connector this suite deploys: it lays its points out according to the first argument the
/// call passed it, each MEASURED off the window and the granularity the event handed it, so one
/// function serves every row and no row depends on the instant it ran at.
///
/// The values are a ramp of a tenth per point, so WHICH points a result carries is readable off
/// the values alone.
const CONNECTOR_SOURCE: &str = r#"
def lambda_handler(event, context):
    request = event.get("GetMetricDataRequest") or {}
    arguments = request.get("Arguments") or []
    mode = arguments[0] if arguments else "on-the-grid"
    start = int(request.get("StartTime") or 0)
    end = int(request.get("EndTime") or 0)
    period = int(request.get("Period") or 60)
    if mode == "on-the-grid":
        stamps = [start + index * period for index in range(3)]
    elif mode == "every-minute":
        stamps = [start + index * 60 for index in range(15)]
    elif mode == "outside-the-range":
        stamps = [start - period, start, end, end + period]
    elif mode == "half-a-period-off":
        stamps = [start + period // 2 + index * period for index in range(3)]
    elif mode == "one-point-between-slots":
        stamps = [start, start + period // 2, start + period, start + 2 * period]
    elif mode == "a-quarter-off-a-later-slot":
        stamps = [start, start + period + period // 4, start + 2 * period]
    elif mode == "twice-on-one-slot":
        stamps = [start, start, start + period]
    elif mode == "out-of-order-repeat":
        stamps = [start, start + period, start]
    else:
        stamps = []
    values = [round(0.1 * (index + 1), 4) for index in range(len(stamps))]
    return {"MetricDataResults": [{
        "StatusCode": "Complete",
        "Label": "grid " + str(mode),
        "Timestamps": stamps,
        "Values": values,
    }]}
"#;

/// A .zip deployment package holding the connector as `lambda_function.py`, base64-encoded the
/// way `FunctionCode$ZipFile` carries one.
fn package() -> String {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(CONNECTOR_SOURCE.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    base64::engine::general_purpose::STANDARD.encode(buffer.into_inner())
}

/// Create the connector this suite reads through.
async fn create_connector(emulator: &Emulator, case: &str, name: &str) {
    let (status, created) = lambda(
        emulator,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": 20,
            "Code": {"ZipFile": package()},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from Lambda CreateFunction, got {status} ({created})"
    );
}

/// One `GetMetricData` naming the connector over `[start, start + span)` at `period`.
async fn read(
    emulator: &Emulator,
    function: &str,
    mode: &str,
    start: f64,
    span: f64,
    period: f64,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("monitoring.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header(
            "x-amz-target",
            format!("{}.GetMetricData", crate::harness::TARGET_PREFIX),
        )
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/monitoring/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            json!({
                "MetricDataQueries": [{
                    "Id": "source",
                    "Expression": format!("LAMBDA('{function}', '{mode}')"),
                    "Period": period,
                }],
                "StartTime": start,
                "EndTime": start + span,
                "ScanBy": "TimestampAscending",
            })
            .to_string(),
        ))
        .expect("the test request is well formed");
    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered = response.into_body();
    let parsed: Value = serde_json::from_slice(&answered).unwrap_or(Value::Null);
    (status, parsed)
}

/// One row: how the connector lays its points out, the granularity the query reads at, and
/// which of those points the grid of that query reports.
struct Row {
    case: &'static str,
    mode: &'static str,
    /// The `Period` the query asks at, in seconds.
    period: f64,
    /// How wide the requested range is, in `period`s.
    slots: f64,
    /// The points the answer must carry: each the slot's distance from the range's start, in
    /// seconds, paired with the connector value that landed on it.
    expected: &'static [(f64, f64)],
    /// Whether the answer must say that points were dropped.
    dropped: bool,
}

/// The rows. Between them: points exactly on the grid, points finer than it read at their own
/// granularity and at two coarser ones, points outside the range on both sides, points half a
/// period off every slot, an answer only PARTLY off the grid read at two offsets, two points for
/// one slot, and a slot repeated out of order.
const ROWS: &[Row] = &[
    Row {
        case: "points exactly on the grid",
        mode: "on-the-grid",
        period: 60.0,
        slots: 5.0,
        expected: &[(0.0, 0.1), (60.0, 0.2), (120.0, 0.3)],
        dropped: false,
    },
    Row {
        case: "minute-spaced points read at one minute",
        mode: "every-minute",
        period: 60.0,
        slots: 15.0,
        expected: &[
            (0.0, 0.1),
            (60.0, 0.2),
            (120.0, 0.3),
            (180.0, 0.4),
            (240.0, 0.5),
            (300.0, 0.6),
            (360.0, 0.7),
            (420.0, 0.8),
            (480.0, 0.9),
            (540.0, 1.0),
            (600.0, 1.1),
            (660.0, 1.2),
            (720.0, 1.3),
            (780.0, 1.4),
            (840.0, 1.5),
        ],
        dropped: false,
    },
    Row {
        // The same answer read at five minutes: only the points that fall on the coarser grid
        // are datapoints of it, and the rest are dropped.
        case: "minute-spaced points read at five minutes",
        mode: "every-minute",
        period: 300.0,
        slots: 3.0,
        expected: &[(0.0, 0.1), (300.0, 0.6), (600.0, 1.1)],
        dropped: true,
    },
    Row {
        case: "points before the range and at and past its end",
        mode: "outside-the-range",
        period: 60.0,
        slots: 4.0,
        expected: &[(0.0, 0.2)],
        dropped: true,
    },
    Row {
        case: "points half a period off every slot",
        mode: "half-a-period-off",
        period: 60.0,
        slots: 5.0,
        expected: &[],
        dropped: true,
    },
    Row {
        // The answer of the class a client reads through a dashboard or an alarm: three points
        // ON the grid and one instant between the first two. The slots are reported, the
        // instant between them is not, and ONE note says points were dropped.
        case: "one point between the first two slots, the rest on the grid",
        mode: "one-point-between-slots",
        period: 300.0,
        slots: 3.0,
        expected: &[(0.0, 0.1), (300.0, 0.3), (600.0, 0.4)],
        dropped: true,
    },
    Row {
        // How FAR off a slot an instant sits does not change that it is no slot of the grid.
        case: "a point a quarter of a period past a later slot",
        mode: "a-quarter-off-a-later-slot",
        period: 60.0,
        slots: 4.0,
        expected: &[(0.0, 0.1), (120.0, 0.3)],
        dropped: true,
    },
    Row {
        // A third granularity over the same answer: the coarser the grid, the fewer of the
        // connector's points are datapoints of it.
        case: "minute-spaced points read at ten minutes",
        mode: "every-minute",
        period: 600.0,
        slots: 2.0,
        expected: &[(0.0, 0.1), (600.0, 1.1)],
        dropped: true,
    },
    Row {
        case: "two points for one slot",
        mode: "twice-on-one-slot",
        period: 60.0,
        slots: 4.0,
        expected: &[(0.0, 0.1), (60.0, 0.3)],
        dropped: true,
    },
    Row {
        // Nothing obliges a connector to return its points in order, so a slot answered
        // earlier in the answer stays answered however late the repeat arrives.
        case: "a slot repeated out of order",
        mode: "out-of-order-repeat",
        period: 60.0,
        slots: 4.0,
        expected: &[(0.0, 0.1), (60.0, 0.2)],
        dropped: true,
    },
];

/// RULE: a data source's points are reported on the grid the query asks over and on no other
/// instant; what did not fall on it is dropped, and the result says so.
#[tokio::test]
async fn a_data_sources_points_are_reported_on_the_requested_grid() {
    let emulator = emulator_with_lambda();
    let function = "grid-connector";
    create_connector(&emulator, "the connector every row reads", function).await;
    grant_data_source(&emulator, "the connector every row reads", function, None).await;
    until_active(&emulator, "the connector every row reads", function).await;

    for row in ROWS {
        let case = row.case;
        let start = base_time();
        let (status, body) = read(
            &emulator,
            function,
            row.mode,
            start,
            row.period * row.slots,
            row.period,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );

        let (_label, found_status, values) = result_of(&body, "source");
        let expected_values: Vec<f64> = row.expected.iter().map(|(_at, value)| *value).collect();
        assert_eq!(
            values, expected_values,
            "case {case:?}: expected the values {expected_values:?}, got {values:?} in {body}"
        );
        let stamps: Vec<f64> = timestamps_of(&body, "source")
            .iter()
            .filter_map(Value::as_f64)
            .collect();
        let expected_stamps: Vec<f64> = row
            .expected
            .iter()
            .map(|(at, _value)| start + at)
            .collect();
        assert_eq!(
            stamps, expected_stamps,
            "case {case:?}: expected the time stamps {expected_stamps:?}, got {stamps:?} in \
             {body}"
        );
        assert_eq!(
            found_status, "Complete",
            "case {case:?}: expected the status Complete, got {found_status:?} in {body}"
        );

        let messages = messages_of(&body, "source");
        let expected_messages: Vec<Value> = if row.dropped {
            vec![json!({"Code": DROPPED_CODE, "Value": DROPPED_NOTE})]
        } else {
            Vec::new()
        };
        assert_eq!(
            messages, expected_messages,
            "case {case:?}: expected the messages {expected_messages:?}, got {messages:?} in \
             {body}"
        );
    }
}

/// A minute-aligned instant half an hour in the past, where the documented `StartTime` rounding
/// leaves it as the request wrote it — so the grid of every row above opens exactly there.
fn base_time() -> f64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64();
    (now / MINUTE).floor() * MINUTE - 30.0 * MINUTE
}
