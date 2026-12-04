// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION every instant this service reports is carried at on the wire.
//!
//! RULE: the timestamp members of this service all target the bare `Timestamp` shape, which
//! carries no `@timestampFormat` override (`smithy_query(query="shape",
//! shape="DescribePipelineResponse,DescribeEndpointOutput,DeployedImage,MetricData")`), and the
//! service speaks `awsJson1_1`, so each of them reaches the body in that protocol's default
//! `epoch-seconds` form: a JSON number of seconds since the epoch whose fractional part is the
//! sub-second remainder. The finest remainder this API states an instant to is the
//! MILLISECOND. So, whatever sub-second offset the host clock happened to be read at when a
//! record was written, every instant a response carries is a plain decimal count of epoch
//! seconds with at most three fractional digits — the whole millisecond the instant falls in —
//! on every read path, wherever the member sits: on the response itself, on an element of a
//! list, inside a nested structure, or inside the value of a map.
//!
//! The fractional digits are the subject, so they are read from the response BYTES as the
//! server wrote them rather than from a parsed float, whose own rounding would hide them.
//!
//! The rows differ along what the rule generalises over: which operation answers, which member
//! carries the instant, where in the body it sits, how many instants one body carries and —
//! round by round, and in the table over the shared projection — the sub-second offset the
//! instant was taken at.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`, `awsJson1_1`)
//! through the same `MultiServiceRouter` the production router uses, so what is asserted is
//! what a real SDK client reads.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_smithy_types::date_time::Format;
use serde_json::{json, Value};
use service_com_amazonaws_sagemaker_sagemaker::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::inference_deployment_lifecycle::{one_variant_config, primary_container};
use crate::pipeline_lifecycle::{create_body, definition, step, token};
use crate::training_job_admission::{image_specification, training_body};

/// The most fractional digits an instant of this API is carried with: the millisecond is the
/// finest remainder it states one to, and three digits is what a millisecond takes.
const MAX_FRACTIONAL_DIGITS: usize = 3;

/// One millisecond, and one second, in nanoseconds.
const NANOS_PER_MILLISECOND: u32 = 1_000_000;
const NANOS_PER_SECOND: u32 = 1_000_000_000;

/// The epoch-second window an instant stamped by this run falls in: generous on both sides, so
/// this is a check that the number counts epoch SECONDS of this era rather than milliseconds (a
/// thousand times larger), and never a check on how fast the host runs.
const EARLIEST_PLAUSIBLE_SECS: f64 = 1_600_000_000.0;
const LATEST_PLAUSIBLE_SECS: f64 = 4_102_444_800.0;

/// One whole epoch second the projection table below is anchored at — any second of this era
/// does, because the rule is about the remainder, not about which second carries it.
const ANCHOR_SECONDS: u64 = 1_700_000_000;

/// How long a training job is polled for before a case gives up, and how often it is looked at.
/// What is waited for is the CONDITION, re-read in a loop, so a loaded host cannot fail a case
/// the clock would have served.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const SETTLE_POLL: Duration = Duration::from_millis(25);

/// The Region every call below is signed for, so the records this suite writes are the ones its
/// reads address.
const REGION: &str = state::DEFAULT_REGION;

/// A container image reference for the model a hosted endpoint deploys, which is what gives the
/// endpoint's variant summary a `DeployedImages` entry to resolve — and so a `ResolutionTime`.
fn model_image() -> String {
    format!(
        "{}.dkr.ecr.{REGION}.amazonaws.com/inference:1",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// One emulator: the shared engine plus the SageMaker service mounted on the router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise handler behaviour, not SigV4; a request below carries a
        // credential scope only so the Region is the one it names.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// One call, answering the status and the response BYTES as the server wrote them.
    async fn call_text(&self, target: &str, body: &Value) -> (u16, String) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("SageMaker.{target}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sagemaker/\
                     aws4_request, SignedHeaders=host;x-amz-target, Signature=not-verified"
                ),
            )
            .body(bytes::Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, String::from_utf8_lossy(response.body()).to_string())
    }

    /// One call that must be served, answering the response text.
    async fn ok_text(&self, case: &str, target: &str, body: &Value) -> String {
        let (status, raw) = self.call_text(target, body).await;
        assert_eq!(
            status, 200,
            "case {case}: {target} must answer 200, got {status} with {raw}"
        );
        raw
    }

    /// One call that must be served, answering the parsed response.
    async fn ok(&self, case: &str, target: &str, body: &Value) -> Value {
        let raw = self.ok_text(case, target, body).await;
        serde_json::from_str(&raw).unwrap_or_else(|error| {
            panic!("case {case}: {target} must answer JSON ({error}), got {raw}")
        })
    }
}

/// The text of every number the body carries under `member`, exactly as the response serialised
/// it, wherever in the body it appears: a member of the response itself, a member of a nested
/// structure, or one entry per element of a list or map.
fn wire_numbers(raw: &str, member: &str) -> Vec<String> {
    let needle = format!("\"{member}\":");
    raw.match_indices(needle.as_str())
        .map(|(at, _)| {
            raw[at + needle.len()..]
                .trim_start()
                .chars()
                .take_while(|character| {
                    character.is_ascii_digit() || matches!(character, '.' | '-' | '+' | 'e' | 'E')
                })
                .collect::<String>()
        })
        .filter(|text: &String| !text.is_empty())
        .collect()
}

/// The digits after the decimal point of a serialised number.
fn fractional_digits(text: &str) -> usize {
    text.split_once('.')
        .map_or(0, |(_, fraction)| fraction.len())
}

/// Every member name the answer carries whose value is an instant: a member whose name ends in
/// `Time` or `Timestamp` and whose value is a JSON number, however deeply it is nested.
///
/// Collected from the answer itself rather than listed by hand, so a member a read reports
/// without this suite naming it is held to the rule too.
fn reported_instant_members(answer: &Value, into: &mut BTreeSet<String>) {
    match answer {
        Value::Object(members) => {
            for (name, held) in members {
                if held.is_number() && (name.ends_with("Time") || name.ends_with("Timestamp")) {
                    into.insert(name.clone());
                }
                reported_instant_members(held, into);
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                reported_instant_members(entry, into);
            }
        }
        _ => {}
    }
}

/// Assert that every occurrence of `member` in `raw` is a plain decimal count of epoch seconds
/// carried at millisecond resolution.
fn assert_member_resolution(case: &str, operation: &str, member: &str, raw: &str) {
    let reported = wire_numbers(raw, member);
    assert!(
        !reported.is_empty(),
        "case {case}: {operation} must carry {member} as a number, got {raw}"
    );
    for text in reported {
        assert!(
            !text.contains('e') && !text.contains('E'),
            "case {case}: {operation} must carry {member} as a plain decimal count of epoch \
             seconds, got {text:?}"
        );
        assert!(
            fractional_digits(&text) <= MAX_FRACTIONAL_DIGITS,
            "case {case}: {operation} must carry {member} at millisecond resolution, so with at \
             most {MAX_FRACTIONAL_DIGITS} fractional digits, got {text:?}"
        );
        let seconds: f64 = text.parse().unwrap_or_else(|error| {
            panic!("case {case}: {operation} must carry {member} as a number ({error}), got {text:?}")
        });
        assert!(
            (EARLIEST_PLAUSIBLE_SECS..=LATEST_PLAUSIBLE_SECS).contains(&seconds),
            "case {case}: {operation} must carry {member} as a count of epoch SECONDS, got \
             {seconds}"
        );
    }
}

/// Make one call and assert that it reports every one of `members`, at least once each, and
/// every other instant it carries of its own accord, at millisecond resolution.
async fn assert_millisecond_resolution(
    emulator: &Emulator,
    case: &str,
    operation: &str,
    request: &Value,
    members: &[&str],
) {
    let raw = emulator.ok_text(case, operation, request).await;
    let answer: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|error| panic!("case {case}: {operation} must answer JSON ({error}): {raw}"));
    let mut reported = BTreeSet::new();
    reported_instant_members(&answer, &mut reported);
    for member in members {
        assert!(
            reported.contains(*member),
            "case {case}: {operation} must report {member}, got {raw}"
        );
    }
    // The members this case names, plus every other instant the answer carries: the rule holds
    // of all of them, not only of the ones the rows list.
    for member in reported.iter().map(String::as_str).chain(members.iter().copied()) {
        assert_member_resolution(case, operation, member, &raw);
    }
}

/// Stand up one of each resource this suite reads back, named for `round`, and answer the
/// rows to read: the operation, its request and the instants it must report.
async fn written_round(emulator: &Emulator, round: usize) -> Vec<(&'static str, Value, Vec<&'static str>)> {
    let case = format!("round {round}");
    let pipeline = format!("pipeline-{round}");
    let model = format!("model-{round}");
    let config = format!("config-{round}");
    let endpoint = format!("endpoint-{round}");
    let group = format!("group-{round}");
    let job = format!("job-{round}");

    emulator
        .ok(
            &case,
            "CreatePipeline",
            &create_body(
                &pipeline,
                &definition(json!([step("Only", &[])])),
                &token(&format!("stamp{round}")),
            ),
        )
        .await;
    emulator
        .ok(
            &case,
            "CreateModel",
            &json!({ "ModelName": &model, "PrimaryContainer": primary_container(&model_image()) }),
        )
        .await;
    emulator
        .ok(&case, "CreateEndpointConfig", &one_variant_config(&config, &model))
        .await;
    emulator
        .ok(
            &case,
            "CreateEndpoint",
            &json!({ "EndpointName": &endpoint, "EndpointConfigName": &config }),
        )
        .await;
    emulator
        .ok(
            &case,
            "CreateModelPackageGroup",
            &json!({ "ModelPackageGroupName": &group }),
        )
        .await;
    let registered = emulator
        .ok(
            &case,
            "CreateModelPackage",
            &json!({ "ModelPackageGroupName": &group }),
        )
        .await;
    let package_arn = registered
        .get("ModelPackageArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: a registration answers its ARN, got {registered}"))
        .to_string();
    emulator
        .ok(
            &case,
            "CreateTrainingJob",
            &training_body(&job, image_specification(), "s3://demo/output/"),
        )
        .await;

    vec![
        (
            "DescribePipeline",
            json!({ "PipelineName": &pipeline }),
            vec!["CreationTime", "LastModifiedTime"],
        ),
        (
            "ListPipelines",
            json!({}),
            vec!["CreationTime", "LastModifiedTime"],
        ),
        (
            "DescribeEndpoint",
            json!({ "EndpointName": &endpoint }),
            // The endpoint's own instants, and the one its variant's deployed image was
            // resolved at — an instant nested two structures and a list deep.
            vec!["CreationTime", "LastModifiedTime", "ResolutionTime"],
        ),
        (
            "ListEndpoints",
            json!({}),
            vec!["CreationTime", "LastModifiedTime"],
        ),
        ("DescribeModel", json!({ "ModelName": &model }), vec!["CreationTime"]),
        (
            "DescribeEndpointConfig",
            json!({ "EndpointConfigName": &config }),
            vec!["CreationTime"],
        ),
        (
            "DescribeModelPackage",
            json!({ "ModelPackageName": package_arn.clone() }),
            vec!["CreationTime"],
        ),
        (
            "BatchDescribeModelPackage",
            // The summary map's value carries the instant, so the member sits inside a map.
            json!({ "ModelPackageArnList": [package_arn.clone()] }),
            vec!["CreationTime"],
        ),
        (
            "DescribeTrainingJob",
            json!({ "TrainingJobName": &job }),
            // The job's own instants, and the window of each secondary status it has been
            // in — one instant per element of a list.
            vec!["CreationTime", "LastModifiedTime", "StartTime"],
        ),
    ]
}

/// RULE: every read path of this service reports its instants as a count of epoch seconds at
/// millisecond resolution, whatever sub-second offset the host clock was read at when the
/// record was written.
#[tokio::test]
async fn every_read_path_reports_its_instants_at_millisecond_resolution() {
    let emulator = Emulator::new();

    // One row per round, each round writing its own records back to back so they land at
    // different sub-second offsets of the host clock: whatever offset a record was written at,
    // every read of it carries the instant at millisecond resolution.
    for round in 0..6 {
        let case = format!("round {round}");
        for (operation, request, members) in written_round(&emulator, round).await {
            assert_millisecond_resolution(&emulator, &case, operation, &request, &members).await;
        }
    }
}

/// RULE: the instants a job reports for work that has FINISHED are carried the same way — the
/// windows of the statuses it moved through, and whatever the run itself measured.
#[tokio::test]
async fn a_settled_training_job_reports_its_instants_at_millisecond_resolution() {
    let emulator = Emulator::new();
    let job = "settled-stamps";
    emulator
        .ok(
            job,
            "CreateTrainingJob",
            &training_body(job, image_specification(), "s3://demo/output/"),
        )
        .await;

    // Waited for by looking again until the job has left its transient status, under a deadline
    // far longer than the span this state gives a run: nothing here is weighed against how fast
    // the host ran it.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let request = json!({ "TrainingJobName": job });
    loop {
        let described = emulator.ok(job, "DescribeTrainingJob", &request).await;
        let status = described
            .get("TrainingJobStatus")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if status != "InProgress" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {job}: the job must leave InProgress, last read {described}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }

    // A settled job's history reports the window of every status it has been in, so the read
    // carries both ends of a transition beside the job's own instants.
    assert_millisecond_resolution(
        &emulator,
        job,
        "DescribeTrainingJob",
        &request,
        &["CreationTime", "LastModifiedTime", "StartTime", "EndTime"],
    )
    .await;
}

/// RULE: reducing an instant to the millisecond it falls in is done on the STORED instant, so
/// every read of one record answers the same number.
#[tokio::test]
async fn a_reported_instant_is_the_same_on_every_read() {
    let emulator = Emulator::new();
    let pipeline = "stable-stamps";
    emulator
        .ok(
            pipeline,
            "CreatePipeline",
            &create_body(
                pipeline,
                &definition(json!([step("Only", &[])])),
                &token("stable"),
            ),
        )
        .await;

    let request = json!({ "PipelineName": pipeline });
    let first_raw = emulator.ok_text(pipeline, "DescribePipeline", &request).await;
    let first = wire_numbers(&first_raw, "CreationTime");
    assert_eq!(
        first.len(),
        1,
        "case {pipeline}: a read reports exactly one CreationTime, got {first:?}"
    );
    for read in 0..4 {
        let raw = emulator.ok_text(pipeline, "DescribePipeline", &request).await;
        let again = wire_numbers(&raw, "CreationTime");
        assert_eq!(
            again, first,
            "case {pipeline} read {read}: a reported instant must not change between reads, got \
             {again:?} after {first:?}"
        );
    }
}

/// RULE: the shared projection every reported instant of this service goes through reduces a
/// clock reading to the whole millisecond it falls in, and never past it.
#[test]
fn the_shared_projection_reduces_an_instant_to_whole_milliseconds() {
    // Each row is a sub-second offset a clock read can land at: the whole second, one
    // nanosecond past it, one microsecond, the last nanosecond before the first whole
    // millisecond, one whole millisecond, a nanosecond-resolution offset of the kind a clock
    // read really returns, the half second (so reducing is told apart from rounding up), and
    // the last nanosecond of the second.
    let offsets: [(&str, u32); 8] = [
        ("the whole second", 0),
        ("one nanosecond", 1),
        ("one microsecond", 1_000),
        (
            "the last nanosecond before the first millisecond",
            NANOS_PER_MILLISECOND - 1,
        ),
        ("one millisecond", NANOS_PER_MILLISECOND),
        ("a nanosecond-resolution offset", 384_209_157),
        ("the half second", NANOS_PER_SECOND / 2),
        ("the last nanosecond of the second", NANOS_PER_SECOND - 1),
    ];
    // The second the offsets are added to: the epoch itself, a second of this era and one far
    // in the future — the rule is about the remainder, so which second carries it is free.
    let seconds: [(&str, u64); 3] = [
        ("the epoch itself", 0),
        ("a second of this era", ANCHOR_SECONDS),
        ("a second far in the future", 4_102_444_800),
    ];

    for (second_case, whole) in seconds {
        for (offset_case, nanos) in offsets {
            let case = format!("{second_case} plus {offset_case}");
            let reported = state::timestamp(UNIX_EPOCH + Duration::new(whole, nanos));
            assert_eq!(
                reported.subsec_nanos() % NANOS_PER_MILLISECOND,
                0,
                "case {case}: a reported instant carries whole milliseconds, got {} ns",
                reported.subsec_nanos()
            );
            assert_eq!(
                reported.subsec_nanos(),
                nanos / NANOS_PER_MILLISECOND * NANOS_PER_MILLISECOND,
                "case {case}: the remainder is the whole millisecond the instant falls in, so it \
                 never runs ahead of the clock, got {} ns for {nanos} ns",
                reported.subsec_nanos()
            );
            assert_eq!(
                u64::try_from(reported.secs()).expect("an instant at or after the epoch"),
                whole,
                "case {case}: reducing the remainder must not move the second, got {}",
                reported.secs()
            );
            let text = reported
                .fmt(Format::EpochSeconds)
                .unwrap_or_else(|error| panic!("case {case}: epoch seconds must format: {error}"));
            assert!(
                fractional_digits(&text) <= MAX_FRACTIONAL_DIGITS,
                "case {case}: at most {MAX_FRACTIONAL_DIGITS} fractional digits reach the wire, \
                 got {text:?}"
            );
            assert!(
                !text.contains('e') && !text.contains('E'),
                "case {case}: the instant is written as a plain decimal, got {text:?}"
            );
        }
    }

    // A clock set BEFORE the epoch keeps its sign, and is reduced in the same direction: the
    // millisecond step at or below the reading, never the one above it.
    for (case, nanos) in [
        ("one nanosecond before the epoch", 1_u64),
        ("one millisecond before the epoch", 1_000_000),
        ("a sub-millisecond reading before the epoch", 1_500_000),
    ] {
        let at = UNIX_EPOCH - Duration::from_nanos(nanos);
        let reported = state::timestamp(at);
        assert_eq!(
            reported.subsec_nanos() % NANOS_PER_MILLISECOND,
            0,
            "case {case}: a reported instant carries whole milliseconds, got {reported:?}"
        );
        let reported_nanos = i128::from(reported.secs()) * i128::from(NANOS_PER_SECOND)
            + i128::from(reported.subsec_nanos());
        let read_nanos = -i128::from(nanos);
        assert!(
            reported_nanos <= read_nanos
                && read_nanos - reported_nanos < i128::from(NANOS_PER_MILLISECOND),
            "case {case}: the instant reported is the millisecond step at or below {read_nanos} \
             ns, got {reported_nanos} ns"
        );
    }
}

/// RULE: the projection is a function of the stored instant alone — applying it to what it
/// already answered changes nothing, and it never reorders two instants.
#[test]
fn reducing_an_instant_is_stable_and_keeps_the_order_of_two_readings() {
    let mut previous: Option<::aws_smithy_types::DateTime> = None;
    // Readings that only ever move forward, a nanosecond, a microsecond, a millisecond and a
    // second apart, so no later reading may report earlier than an earlier one.
    for step in 0..24_u64 {
        let case = format!("reading {step}");
        let at = UNIX_EPOCH
            + Duration::new(ANCHOR_SECONDS, 0)
            + Duration::from_nanos(step * 41_666_667 + step);
        let reported = state::timestamp(at);
        let again = state::timestamp(
            UNIX_EPOCH
                + Duration::new(
                    u64::try_from(reported.secs()).expect("an instant after the epoch"),
                    reported.subsec_nanos(),
                ),
        );
        assert_eq!(
            (again.secs(), again.subsec_nanos()),
            (reported.secs(), reported.subsec_nanos()),
            "case {case}: reducing an already reduced instant changes nothing, got {:?}",
            (again.secs(), again.subsec_nanos())
        );
        if let Some(earlier) = previous {
            assert!(
                (reported.secs(), reported.subsec_nanos())
                    >= (earlier.secs(), earlier.subsec_nanos()),
                "case {case}: a later reading must not report earlier than {:?}, got {:?}",
                (earlier.secs(), earlier.subsec_nanos()),
                (reported.secs(), reported.subsec_nanos())
            );
        }
        previous = Some(reported);
    }

    // The projection of the instant a call is served at is the instant itself reduced: a read
    // of the clock is not rewritten into one the clock never showed.
    let now = SystemTime::now();
    let reported = state::timestamp(now);
    let read_nanos = i128::try_from(
        now.duration_since(UNIX_EPOCH)
            .expect("a host clock after the epoch")
            .as_nanos(),
    )
    .expect("an instant inside the representable range");
    let reported_nanos = i128::from(reported.secs()) * i128::from(NANOS_PER_SECOND)
        + i128::from(reported.subsec_nanos());
    assert!(
        reported_nanos <= read_nanos
            && read_nanos - reported_nanos < i128::from(NANOS_PER_MILLISECOND),
        "case the clock now: the instant reported is the millisecond step at or below the \
         reading, got {reported_nanos} ns for {read_nanos} ns"
    );
}
