// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal Lightsail answers a request whose own VALUES it does not accept
//! with, driven over the wire through the same front door a client uses: `POST /`
//! with `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk, the
//! handler and the awsJson error envelope are all exercised rather than bypassed.
//!
//! The rule under test: Lightsail judges its own input. The only client-input
//! error its operations model is `InvalidInputException` — "Lightsail throws this
//! exception when user input does not conform to the validation rules of an input
//! field" (`smithy_query(query="shape",shape="InvalidInputException")`, which also
//! reports `httpError 400` and the members `{code, docs, message, tip}`) — and the
//! generic Smithy constraint error is modelled on NO Lightsail operation. So a
//! value the service does not accept is refused with HTTP 400, the wire error
//! `InvalidInputException`, a body `code` naming the fault class, and the
//! service's own prose; a machine-generated constraint sentence is never the
//! answer.
//!
//! Four fault classes are pinned here, each over a TABLE whose rows differ along
//! what the rule generalises over:
//!
//! * a value that is no resource NAME — `code` `InvalidResourceName` and the
//!   naming rule in words — over every reader that addresses a resource by a
//!   `ResourceName` member, crossed with names that break the rule in different
//!   ways, and with names that satisfy it (which are NOT refused this way);
//! * a `period` outside the published `MetricPeriod` range, or inside it but not a
//!   whole number of minutes — `code` `InvalidInputException` and the sentence that
//!   operation words the bound with, at each published bound and one past it;
//! * a value outside a modelled value set, on the one operation whose refusal
//!   states the whole set it had to choose from;
//! * a required member the request supplied NO value for — the same sentence
//!   whether the member was left out of the request or arrived carrying nothing.

use serde_json::{json, Value};

use crate::instance_lifecycle::{error_code, Emulator};

/// The wire error (awsJson `__type`) of every refusal in this suite: the modelled
/// shape's own name.
const INVALID_INPUT: &str = "InvalidInputException";

/// The body `code` Lightsail reports for a value that is no resource name.
const INVALID_RESOURCE_NAME: &str = "InvalidResourceName";

/// The body `code` Lightsail reports for a required member the request supplied no
/// value for.
const MISSING_PARAMS: &str = "MissingParams";

/// The sentence the DISTRIBUTION family states the Region restriction with: every
/// character is fixed text, and it names the Region plainly and the records it
/// covers.
///
/// SOURCE: the recorded refusal of a distribution call made outside `us-east-1`.
/// The model documents the same restriction for this family separately from the
/// domain one — `smithy_query(query="doc",shape="SetIpAddressTypeRequest",\
/// member="resourceType")` reads "Distribution-related APIs are available only in
/// the N. Virginia (us-east-1) Amazon Web Services Region." — and the sentence the
/// endpoint answers with is this one.
///
/// `pub(crate)` so the distribution suites drive the same sentence rather than
/// keeping a copy each.
pub(crate) const DISTRIBUTION_REGION_REFUSAL: &str =
    "Distribution-related APIs are only available in the us-east-1 Region. Please set your \
     Region configuration to us-east-1 to create, view, or edit distribution resources.";

/// The lowest and highest granularity a metric read may ask for.
///
/// SOURCE: the modelled `MetricPeriod` range,
/// `smithy_query(query="shape",shape="MetricPeriod")` — `@range(min: 60, max:
/// 86400)` — which every metric reader's `period` member targets.
const MIN_PERIOD: i64 = 60;
/// See [`MIN_PERIOD`].
const MAX_PERIOD: i64 = 86_400;

/// A window every row of this suite asks over: well formed, so the only thing a
/// refusal can be about is the value the row varies.
const WINDOW_START: i64 = 1_760_000_000;
/// See [`WINDOW_START`].
const WINDOW_END: i64 = WINDOW_START + 3_600;

/// Values that are NO resource name, differing along what the rule generalises
/// over: a leading and a trailing separator, a leading separator alone, a single
/// character, a dotted name, one carrying a space, one carrying a slash and one
/// carrying a character outside ASCII.
///
/// SOURCE: the modelled `ResourceName` pattern `^\w[\w\-]*\w$`
/// (`smithy_query(query="shape",shape="ResourceName")`), which is the same rule
/// the service states in prose. The recorded `-…-` form is one row of this class,
/// not the class.
const MALFORMED_NAMES: &[&str] = &[
    "-bad-name-",
    "-leading",
    "trailing-",
    "x",
    "dotted.name",
    "two words",
    "a/b",
    "caf\u{e9}",
];

/// Values that ARE resource names, so the naming rule passes them through to the
/// resource lookup: the shortest form the pattern admits, an underscore-separated
/// name, a hyphenated one, a mixed-case one and a long one carrying digits.
const WELL_FORMED_NAMES: &[&str] = &[
    "ab",
    "name_with_underscores",
    "a-hyphenated-name",
    "MixedCase9",
    "a-name-with-many-hyphen-separated-words-and-digits-0123456789",
];

/// The sentence Lightsail refuses a value that is no resource name with: fixed
/// text after the rejected value, which is copied from the request.
fn invalid_resource_name_message(name: &str) -> String {
    format!(
        "{name} is not a valid resource name. Resource names must be at least 2 characters long \
         and contain only alphanumerics, -, _, and ."
    )
}

/// The sentence Lightsail refuses a request that supplied no value for a required
/// member with.
fn missing_parameters_message(members: &[&str]) -> String {
    format!("These parameters are required: {}", members.join(", "))
}

/// One reader that addresses a resource by a `ResourceName` member, as
/// `(operation, the member carrying the name, the rest of the request body)`.
///
/// SOURCE: `smithy_query(query="operation",operation="GetInstanceMetricData,\
/// GetRelationalDatabaseMetricData,GetLoadBalancerMetricData,\
/// GetDistributionMetricData,GetRelationalDatabaseLogStreams,\
/// GetRelationalDatabaseLogEvents")` — each names one `@required` member whose
/// target is `ResourceName`.
fn name_readers() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "GetInstanceMetricData",
            "instanceName",
            metric_body("CPUUtilization", "Percent", 300, &["Average"]),
        ),
        (
            "GetRelationalDatabaseMetricData",
            "relationalDatabaseName",
            metric_body("CPUUtilization", "Percent", 300, &["Average"]),
        ),
        (
            "GetLoadBalancerMetricData",
            "loadBalancerName",
            metric_body("RequestCount", "Count", 300, &["Sum"]),
        ),
        (
            "GetDistributionMetricData",
            "distributionName",
            metric_body("Requests", "None", 300, &["Sum"]),
        ),
        (
            "GetRelationalDatabaseLogStreams",
            "relationalDatabaseName",
            json!({}),
        ),
        (
            "GetRelationalDatabaseLogEvents",
            "relationalDatabaseName",
            json!({"logStreamName": "error/mysql-error.log"}),
        ),
    ]
}

/// The members of a metric read other than the resource name, well formed in
/// every respect.
fn metric_body(metric: &str, unit: &str, period: i64, statistics: &[&str]) -> Value {
    json!({
        "metricName": metric,
        "unit": unit,
        "period": period,
        "startTime": WINDOW_START,
        "endTime": WINDOW_END,
        "statistics": statistics,
    })
}

/// `body` with `member` set to `value`.
fn with_member(body: &Value, member: &str, value: &Value) -> Value {
    let mut request = body.clone();
    request[member] = value.clone();
    request
}

/// Assert `status`/`body` is a 400 `InvalidInputException` carrying `code` and
/// `message`.
fn assert_invalid_input(case: &str, status: u16, body: &Value, code: &str, message: &str) {
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        INVALID_INPUT,
        "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        Some(code),
        "case {case}: expected the body code {code}, got {body:?}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(message),
        "case {case}: expected the message {message:?}, got {body:?}"
    );
}

/// RULE: a value that is no resource name is refused with the modelled
/// `InvalidInputException`, the `InvalidResourceName` discriminator and the naming
/// rule stated in words — on every reader that addresses a resource by a
/// `ResourceName` member, and never with the pattern the rule comes from.
#[tokio::test]
async fn a_value_that_is_no_resource_name_is_refused_in_the_services_own_words() {
    let emulator = Emulator::new();

    for (operation, member, rest) in name_readers() {
        for name in MALFORMED_NAMES {
            let case = format!("{operation} addressing {name:?}");
            let (status, body) = emulator
                .call(operation, with_member(&rest, member, &json!(name)))
                .await;
            assert_invalid_input(
                &case,
                status,
                &body,
                INVALID_RESOURCE_NAME,
                &invalid_resource_name_message(name),
            );
            let message = body["message"].as_str().unwrap_or("<no message>");
            assert!(
                !message.contains('^') && !message.contains("\\w"),
                "case {case}: expected the naming rule in words, not the pattern, got \
                 {message:?}"
            );
        }
    }
}

/// RULE: a value that IS a resource name is not refused by the naming rule — it
/// reaches the resource lookup, which answers for a resource this account does not
/// hold. The two refusals are told apart by the body `code`, so a client knows
/// whether to rename or to create.
#[tokio::test]
async fn a_well_formed_name_reaches_the_resource_lookup() {
    let emulator = Emulator::new();

    for (operation, member, rest) in name_readers() {
        for name in WELL_FORMED_NAMES {
            let case = format!("{operation} addressing {name:?}");
            let (status, body) = emulator
                .call(operation, with_member(&rest, member, &json!(name)))
                .await;
            // The distribution read answers a name nothing was published under
            // with the empty series it is, rather than refusing; every other
            // reader refuses. Either way the naming rule did not fire.
            assert!(
                status == 200 || status == 400,
                "case {case}: expected the request to reach the handler, got {status} {body:?}"
            );
            assert_ne!(
                body["code"].as_str(),
                Some(INVALID_RESOURCE_NAME),
                "case {case}: expected a resource name to pass the naming rule, got {body:?}"
            );
        }
    }
}

/// RULE: a `period` outside the published `MetricPeriod` range is refused with the
/// modelled `InvalidInputException`, the exception's own name in `code` and the
/// sentence that operation words the bound with — each published bound of the
/// range is itself accepted, and one past each bound is refused.
#[tokio::test]
async fn a_period_outside_the_published_range_is_refused_in_the_services_own_words() {
    let emulator = Emulator::new();

    // (the operation, the rest of the request, the word it puts between the
    // bounds). The two differ in that one word, and both sentences are fixed text
    // of their own operation.
    let readers: &[(&str, Value, &str)] = &[
        (
            "GetBucketMetricData",
            json!({
                "bucketName": "period-bound-store",
                "metricName": "NumberOfObjects",
                "unit": "Count",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Average"],
            }),
            "and",
        ),
        (
            "GetDistributionMetricData",
            json!({
                "distributionName": "period-bound-cdn",
                "metricName": "Requests",
                "unit": "None",
                "startTime": WINDOW_START,
                "endTime": WINDOW_END,
                "statistics": ["Sum"],
            }),
            "to",
        ),
    ];

    for (operation, rest, joiner) in readers {
        let expected =
            format!("Invalid period, must be between {MIN_PERIOD} {joiner} {MAX_PERIOD}.");
        // One past each published bound, and far outside each of them.
        for period in [
            MIN_PERIOD - 1,
            MAX_PERIOD + 1,
            0,
            -60,
            MAX_PERIOD * 2,
            i64::from(i32::MAX),
        ] {
            let case = format!("{operation} at a period of {period}");
            let (status, body) = emulator
                .call(operation, with_member(rest, "period", &json!(period)))
                .await;
            assert_invalid_input(&case, status, &body, INVALID_INPUT, &expected);
        }
        // Each published bound is inside the range, so the granularity is not what
        // such a request is refused for.
        for period in [MIN_PERIOD, MAX_PERIOD] {
            let case = format!("{operation} at the published bound {period}");
            let (_, body) = emulator
                .call(operation, with_member(rest, "period", &json!(period)))
                .await;
            assert_ne!(
                body["message"].as_str(),
                Some(expected.as_str()),
                "case {case}: expected a published bound to be inside the range, got {body:?}"
            );
        }
    }
}

/// RULE: a `period` inside the published range still has to be a whole number of
/// minutes, which the service states in its own second sentence about the same
/// member.
#[tokio::test]
async fn a_period_that_is_not_a_whole_number_of_minutes_is_refused() {
    let emulator = Emulator::new();
    let expected = format!("Invalid period, must be a multiple of {MIN_PERIOD}.");

    // Granularities inside the range that no whole minute divides: one past the
    // minimum, one short of twice it, a prime, and one short of the maximum.
    for period in [MIN_PERIOD + 1, 2 * MIN_PERIOD - 1, 301, MAX_PERIOD - 1] {
        let case = format!("GetDistributionMetricData at a period of {period}");
        let (status, body) = emulator
            .call(
                "GetDistributionMetricData",
                json!({
                    "distributionName": "granularity-cdn",
                    "metricName": "Requests",
                    "unit": "None",
                    "period": period,
                    "startTime": WINDOW_START,
                    "endTime": WINDOW_END,
                    "statistics": ["Sum"],
                }),
            )
            .await;
        assert_invalid_input(&case, status, &body, INVALID_INPUT, &expected);
    }

    // Whole numbers of minutes inside the range are not refused for it.
    for period in [MIN_PERIOD, 2 * MIN_PERIOD, 300, 3_600, MAX_PERIOD] {
        let case = format!("GetDistributionMetricData at a period of {period}");
        let (_, body) = emulator
            .call(
                "GetDistributionMetricData",
                json!({
                    "distributionName": "granularity-cdn",
                    "metricName": "Requests",
                    "unit": "None",
                    "period": period,
                    "startTime": WINDOW_START,
                    "endTime": WINDOW_END,
                    "statistics": ["Sum"],
                }),
            )
            .await;
        assert_ne!(
            body["message"].as_str(),
            Some(expected.as_str()),
            "case {case}: expected a whole number of minutes to be accepted, got {body:?}"
        );
    }
}

/// RULE: a value outside a modelled value set is refused with the modelled
/// `InvalidInputException` naming the rejected value AND the whole set it had to
/// choose from — never with the generated "must satisfy enum value set" sentence.
///
/// The set is the modelled `ContactMethodVerificationProtocol`, whose only member
/// is `Email` (`smithy_query(query="shape",\
/// shape="ContactMethodVerificationProtocol")`).
#[tokio::test]
async fn a_value_outside_a_modelled_value_set_is_refused_with_the_whole_set() {
    let emulator = Emulator::new();

    // Values outside the set, differing along what the rule generalises over: a
    // member of the WIDER `ContactProtocol` enum, the right member in the wrong
    // case, a value of no Lightsail enum, and one carrying a separator. An EMPTY
    // protocol is not one of them: it supplies no value, so it is the
    // required-parameter refusal below.
    for protocol in ["SMS", "email", "Slack", "Email-2"] {
        let case = format!("verifying the {protocol:?} protocol");
        let (status, body) = emulator
            .call(
                "SendContactMethodVerification",
                json!({"protocol": protocol}),
            )
            .await;
        assert_invalid_input(
            &case,
            status,
            &body,
            INVALID_INPUT,
            &format!(
                "The contact protocol {protocol} is not supported. The valid contact protocol \
                 values are [Email]."
            ),
        );
    }
}

/// RULE: a required member the request supplied NO value for earns one refusal
/// naming every parameter it is missing — the same sentence whether the member was
/// left out of the request altogether (answered at the request boundary) or
/// arrived carrying nothing (answered by the handler).
#[tokio::test]
async fn a_required_member_with_no_value_is_refused_by_naming_the_parameter() {
    let emulator = Emulator::new();

    // The member left out altogether, on each reader that addresses a resource by
    // name.
    for (operation, member, rest) in name_readers() {
        let case = format!("{operation} without {member}");
        let (status, body) = emulator.call(operation, rest.clone()).await;
        assert_eq!(
            status, 400,
            "case {case}: expected HTTP 400, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_INPUT,
            "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(missing_parameters_message(&[member]).as_str()),
            "case {case}: expected the required-parameter sentence, got {body:?}"
        );

        // The same member arriving EMPTY supplies no value either, so it reads the
        // same — and this one is answered by the handler, so it carries the body
        // `code` a client branches on.
        let case = format!("{operation} with an empty {member}");
        let (status, body) = emulator
            .call(operation, with_member(&rest, member, &json!("")))
            .await;
        assert_invalid_input(
            &case,
            status,
            &body,
            MISSING_PARAMS,
            &missing_parameters_message(&[member]),
        );
    }

    // Several missing members are reported TOGETHER, in the order the model
    // declares them, rather than one per call.
    let (status, body) = emulator
        .call("GetRelationalDatabaseLogEvents", json!({}))
        .await;
    assert_eq!(
        status, 400,
        "case the log read without either member: expected HTTP 400, got {status} {body:?}"
    );
    let message = body["message"].as_str().unwrap_or("<no message>");
    assert!(
        message.contains("relationalDatabaseName"),
        "case the log read without either member: expected the missing name to be named, got \
         {message:?}"
    );

    // The rule is about any required member, not only an identifier: a protocol
    // carrying no value is the missing parameter rather than a value outside the
    // set the operation admits.
    let (status, body) = emulator
        .call("SendContactMethodVerification", json!({"protocol": ""}))
        .await;
    assert_invalid_input(
        "SendContactMethodVerification with an empty protocol",
        status,
        &body,
        MISSING_PARAMS,
        &missing_parameters_message(&["protocol"]),
    );
}
