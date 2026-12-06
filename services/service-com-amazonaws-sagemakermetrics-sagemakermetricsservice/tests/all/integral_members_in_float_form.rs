// SPDX-License-Identifier: CC0-1.0

//! An integral member of either input carrying a whole number the request SPELLED as a
//! floating-point literal.
//!
//! The rule under test: what this service refuses ahead of the modelled operation is a value
//! that never became a value, and whether a number became one is decided by the number's
//! VALUE rather than by the form its text spelled it in. A whole number an integral member's
//! width holds is that whole number whether the body wrote it as `1`, as `1.0` or as `1e3`,
//! so such a request is SERVED — the point is ingested at that step, the query answered over
//! that window — while a value carrying a fraction, or a whole value past the member's
//! width, is refused as the deserialization failure it is.
//!
//! Every test drives the real wire path (`MultiServiceRouter::dispatch` with a restJson1
//! request) and sends the body as TEXT, so the spelling a row is about is the spelling the
//! request carries.

use std::sync::Arc;

use serde_json::Value;
use service_com_amazonaws_sagemakermetrics_sagemakermetricsservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// An epoch second the points in these tests are written at.
const T0: i64 = 1_700_000_000;

/// The sentence a value whose JSON type its member cannot be read from is refused with, for
/// a number: the class of value that arrived, then the fixed half.
const NUMBER_IS_NOT_EXPECTED: &str = "NUMBER_VALUE is not an expected Json type";

/// One emulator with this service mounted on a single shared engine, exactly as the router
/// mounts it in production.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are the framework's business and are not what these tests pin.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SageMaker trial-component ARN whose final path segment is `name`.
fn trial_component_arn(name: &str) -> String {
    format!("arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/{name}")
}

/// Dispatch one restJson1 request whose body is `body` exactly as written, and report the
/// status and the parsed answer.
async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> (u16, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://metrics.sagemaker.us-east-1.amazonaws.com{path}"))
        .header("host", "metrics.sagemaker.us-east-1.amazonaws.com")
        .header("content-type", "application/json")
        // The SigV4 credential scope is how the router picks the service; the signature
        // itself is not verified here (authentication is off above).
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20261127/us-east-1/sagemaker/aws4_request, \
             SignedHeaders=host, Signature=not-verified",
        )
        .body(bytes::Bytes::from(body.to_owned()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{method} {path}: the answer is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, parsed)
}

/// One `BatchPutMetrics` carrying a single point whose `Step` is spelled `step`, with the
/// rest of the point written out so only the spelling differs between rows.
fn one_point_body(trial_component: &str, metric: &str, step: &str) -> String {
    format!(
        r#"{{"TrialComponentName":"{trial_component}",
            "MetricData":[{{"MetricName":"{metric}","Timestamp":{T0},"Step":{step},"Value":2.5}}]}}"#
    )
}

/// One row of the window table: the case, the two bounds as the body spells them, the whole
/// numbers those spellings hold, and the bucket keys the window admits.
type WindowCase = (&'static str, &'static str, &'static str, i64, i64, Vec<i64>);

/// One `BatchGetMetrics` carrying a single query over the ITERATION axis, so the x values it
/// answers are the steps the points were stored at.
fn by_step_body(trial_component: &str, metric: &str) -> String {
    format!(
        r#"{{"MetricQueries":[{{"MetricName":"{metric}",
            "ResourceArn":"{arn}","MetricStat":"Last",
            "Period":"IterationNumber","XAxisType":"IterationNumber"}}]}}"#,
        arn = trial_component_arn(trial_component)
    )
}

/// One `BatchGetMetrics` carrying a single query over the TIMESTAMP axis, whose window bounds
/// are spelled `start` and `end` exactly as the row writes them.
fn window_body(trial_component: &str, metric: &str, start: &str, end: &str) -> String {
    format!(
        r#"{{"MetricQueries":[{{"MetricName":"{metric}",
            "ResourceArn":"{arn}","MetricStat":"Last",
            "Period":"OneHour","XAxisType":"Timestamp",
            "Start":{start},"End":{end}}}]}}"#,
        arn = trial_component_arn(trial_component)
    )
}

/// The one result of a single-query answer, for an answer that carries one.
fn only_result(case: &str, answer: &Value) -> Value {
    let results = answer["MetricQueryResults"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected MetricQueryResults, got {answer:?}"));
    assert_eq!(
        results.len(),
        1,
        "case {case:?}: expected one result for one query, got {results:?}"
    );
    results[0].clone()
}

/// The `XAxisValues` of a result, for a result that carries them.
fn x_axis_values(case: &str, result: &Value) -> Vec<i64> {
    result["XAxisValues"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected XAxisValues, got {result:?}"))
        .iter()
        .map(|value| {
            value
                .as_i64()
                .unwrap_or_else(|| panic!("case {case:?}: an x value is a long, got {value}"))
        })
        .collect()
}

/// RULE: a whole number an integral member's width holds is READ into that member whatever
/// numeric form the body spelled it in, so a point whose `Step` is written as a float literal
/// is ingested at that step and read back there.
///
/// The rows differ along what the rule generalises over: the spelling (an integer literal, a
/// fraction-free decimal, trailing zeros, an exponent, a decimal with an exponent), the sign
/// of the literal, and the magnitude (zero, a small number, the widest value the member's own
/// `Integer` width holds). `Step` is modelled `@range min 0`, so a negative step is a value
/// the member admits no spelling of — the signed literals here are the ones that hold a value
/// within that range, and the read side's own `Long` window covers a negative bound below.
#[tokio::test]
async fn a_whole_number_in_any_numeric_form_is_ingested_at_the_step_it_holds() {
    let router = emulator();
    let trial_component = "tc-step-forms";

    // (case, the text the body spells `Step` as, the whole number that text holds)
    let rows: [(&str, &str, i64); 8] = [
        ("an integer literal", "1", 1),
        ("a float literal", "1.0", 1),
        ("zero written as a float", "0.0", 0),
        ("a negative zero written as a float", "-0.0", 0),
        ("trailing zeros", "2.000", 2),
        ("an exponent", "1e3", 1_000),
        ("a decimal with an exponent", "1.7e1", 17),
        (
            // `Step` is modelled `Integer`, so its width is the signed 32-bit one.
            "the widest value the member's width holds, as a float",
            "2147483647.0",
            i64::from(i32::MAX),
        ),
    ];

    for (index, (case, spelled, held)) in rows.iter().enumerate() {
        // One series per row, so each row's point is read back on its own.
        let metric = format!("loss-{index}");
        let (status, answer) = call(
            &router,
            "PUT",
            "/BatchPutMetrics",
            &one_point_body(trial_component, &metric, spelled),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the point to be ingested, got {status}: {answer:?}"
        );
        assert_eq!(
            answer["Errors"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: expected no per-point error, got {answer:?}"
        );

        let (status, answer) = call(
            &router,
            "POST",
            "/BatchGetMetrics",
            &by_step_body(trial_component, &metric),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to be answered, got {status}: {answer:?}"
        );
        let result = only_result(case, &answer);
        assert_eq!(
            result["Status"].as_str(),
            Some("Complete"),
            "case {case:?}: expected a complete query, got {result:?}"
        );
        assert_eq!(
            x_axis_values(case, &result),
            vec![*held],
            "case {case:?}: expected the point stored at step {held}, got {result:?}"
        );
        assert_eq!(
            result["MetricValues"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: expected one reduced value beside the step, got {result:?}"
        );
    }
}

/// RULE, on the read side: a window bound sent as a whole number in float form selects
/// exactly what the same bound sent as an integer literal selects.
///
/// The rows differ along the spelling of each bound and along which points the window admits
/// (all of them, one hour's worth, none at all), and each row's answer is compared against
/// the same query with both bounds written as integer literals — the rule is that the two
/// forms cannot differ.
#[tokio::test]
async fn a_window_bound_in_float_form_selects_what_the_integer_form_selects() {
    let router = emulator();
    let trial_component = "tc-window-forms";
    let metric = "loss";

    // Two points an hour apart, so a window can admit both, one or neither.
    for (step, at) in [(0, T0), (1, T0 + 3_600)] {
        let body = format!(
            r#"{{"TrialComponentName":"{trial_component}",
                "MetricData":[{{"MetricName":"{metric}","Timestamp":{at},"Step":{step},
                "Value":{value}}}]}}"#,
            value = f64::from(step) + 0.5
        );
        let (status, answer) = call(&router, "PUT", "/BatchPutMetrics", &body).await;
        assert_eq!(
            status, 200,
            "the points these rows read must be ingested, got {status}: {answer:?}"
        );
    }

    // The hour buckets the two points fall in, as `floor(epoch_second / 3600) * 3600`.
    let first_hour = 1_699_999_200;
    let second_hour = 1_700_002_800;

    // (case, Start as spelled, End as spelled, Start as an integer, End as an integer, the
    // bucket keys the window admits)
    let rows: [WindowCase; 5] = [
        (
            "both bounds as float literals",
            "1700000000.0",
            "1700003600.0",
            T0,
            T0 + 3_600,
            vec![first_hour, second_hour],
        ),
        (
            "both bounds in exponent form",
            "1.7e9",
            "1.70000006e9",
            T0,
            T0 + 60,
            vec![first_hour],
        ),
        (
            "a lower bound of zero as a float",
            "0.0",
            "1700000060.0",
            0,
            T0 + 60,
            vec![first_hour],
        ),
        (
            "a negative lower bound as a float",
            "-5.0",
            "1700003600.0",
            -5,
            T0 + 3_600,
            vec![first_hour, second_hour],
        ),
        (
            "a window no point falls in",
            "1.0",
            "2.0",
            1,
            2,
            Vec::new(),
        ),
    ];

    for (case, start, end, start_held, end_held, buckets) in rows {
        let (status, answer) = call(
            &router,
            "POST",
            "/BatchGetMetrics",
            &window_body(trial_component, metric, start, end),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to be answered, got {status}: {answer:?}"
        );
        let result = only_result(case, &answer);
        assert_eq!(
            result["Status"].as_str(),
            Some("Complete"),
            "case {case:?}: expected a complete query, got {result:?}"
        );
        assert_eq!(
            x_axis_values(case, &result),
            buckets,
            "case {case:?}: expected the buckets {buckets:?}, got {result:?}"
        );

        // The same window written as integer literals: the two spellings are one window.
        let (integer_status, integer_answer) = call(
            &router,
            "POST",
            "/BatchGetMetrics",
            &window_body(
                trial_component,
                metric,
                &start_held.to_string(),
                &end_held.to_string(),
            ),
        )
        .await;
        assert_eq!(
            (integer_status, &integer_answer),
            (status, &answer),
            "case {case:?}: expected the same answer as the window written as integer \
             literals, got {integer_status}: {integer_answer:?}"
        );
    }
}

/// RULE: a number no whole value of the member's width came of is still refused ahead of the
/// operation, as the deserialization failure it is — HTTP 400 with the sentence naming the
/// class of JSON that arrived, in the body member spelled `Message`.
///
/// The rows differ along the member's width (the `Integer` of a point's `Step`, the `Long` of
/// a query's window), along why no whole value came of the number (a fraction, a magnitude
/// past the width) and along the form the text spelled it in — so the fix for the float form
/// above does not admit a value the codec would refuse.
#[tokio::test]
async fn a_number_no_whole_value_of_the_members_width_came_of_is_refused() {
    let router = emulator();
    let trial_component = "tc-refused-forms";

    // (case, method, path, the body as sent)
    let rows: [(&str, &str, &str, String); 7] = [
        (
            "a fraction at an integral member",
            "PUT",
            "/BatchPutMetrics",
            one_point_body(trial_component, "loss", "1.5"),
        ),
        (
            "a fraction however small",
            "PUT",
            "/BatchPutMetrics",
            one_point_body(trial_component, "loss", "1.0000001"),
        ),
        (
            "a fraction in exponent form",
            "PUT",
            "/BatchPutMetrics",
            one_point_body(trial_component, "loss", "1.5e0"),
        ),
        (
            "a whole number one past the member's width",
            "PUT",
            "/BatchPutMetrics",
            one_point_body(trial_component, "loss", "2147483648"),
        ),
        (
            "the same magnitude written as a float",
            "PUT",
            "/BatchPutMetrics",
            one_point_body(trial_component, "loss", "2147483648.0"),
        ),
        (
            "a whole number past the widest signed value",
            "POST",
            "/BatchGetMetrics",
            window_body(trial_component, "loss", "9223372036854775808", "0"),
        ),
        (
            "the same magnitude written in exponent form",
            "POST",
            "/BatchGetMetrics",
            window_body(trial_component, "loss", "1e19", "0"),
        ),
    ];

    for (case, method, path, body) in rows {
        let (status, answer) = call(&router, method, path, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected status 400, got {status}: {answer:?}"
        );
        assert_eq!(
            answer.get("Message").and_then(Value::as_str),
            Some(NUMBER_IS_NOT_EXPECTED),
            "case {case:?}: expected the sentence under Message, got {answer:?}"
        );
    }
}
