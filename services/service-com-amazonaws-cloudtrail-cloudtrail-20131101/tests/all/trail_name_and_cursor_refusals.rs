// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two refusal classes a CloudTrail read answers a reference
//! it cannot resolve with: a trail identifier that names no trail, and a pagination
//! token that does not continue the call it was sent with.
//!
//! Every case goes over the wire: an `awsJson1_1` `POST /` with
//! `X-Amz-Target: CloudTrail_20131101.<Operation>` through the same
//! `MultiServiceRouter` the production router serves, so what is asserted here is what a
//! client sees — the HTTP status, the error code and the refusal text.
//!
//! The rules under test:
//!
//! * `ListInsightsMetricData`'s `TrailName` is "the Amazon Resource Name(ARN) or name of
//!   the trail", and a trail name is scoped to one account and Region: an identifier
//!   naming no trail there names no series either, so the call is refused with
//!   `InvalidParameterException` — whichever of the two forms the identifier was written
//!   in, and whether the trail was never created or has since been deleted — while an
//!   identifier that DOES name a trail is answered with that trail's ARN echoed in
//!   `TrailARN`;
//! * a pagination token is the service's own to mint, so a token it cannot read back
//!   names the token alone and no other member of the request;
//! * `LookupEvents`' token "must be passed in with the same parameters that were
//!   specified in the original call", so a readable marker sent with different parameters
//!   is refused as a token/request mismatch rather than as an unreadable value.

use serde_json::{json, Value};

// The emulator-under-test harness is shared with this crate's other suites; see
// `tests/all/emulator.rs`.
use super::emulator::Emulator;

/// The bucket every trail in this suite delivers to; the harness records it in the one
/// object store before each call that names it.
const BUCKET: &str = "trail-reference-bucket";

/// Trail names the lifecycle table walks, differing in length and in which of the
/// punctuation characters a trail name may carry they use — the rules the model documents
/// for `CreateTrailRequest$Name` (a letter or digit at each end, no adjacent punctuation,
/// ASCII letters, digits, periods, underscores or dashes).
const NAMES: [&str; 3] = ["probe-one", "probe.two_2", "Probe3"];

/// How CloudTrail words a `TrailName` that names no trail: the fixed text around the one
/// variable part, the identifier the request sent, copied exactly as it was written.
fn unresolvable_trail_name(identifier: &str) -> String {
    format!("The TrailName {identifier} is not a valid trail name or ARN.")
}

/// How CloudTrail words a `NextToken` it cannot read back: the fixed text around the one
/// variable part, the token the request sent.
fn unreadable_next_token(token: &str) -> String {
    format!("NextToken could not be deserialized: {token}")
}

/// CloudTrail's fixed sentence for a marker it CAN read that belongs to another request.
const MISMATCHED_MARKER: &str = "Your pagination token does not match your request";

/// CloudTrail's fixed sentence for a value that is no marker at all.
const UNREADABLE_MARKER: &str = "Can't decrypt marker";

/// Ask for a series on the trail `identifier` names.
async fn report_series(emulator: &Emulator, identifier: &str) -> super::emulator::Reply {
    emulator
        .call(
            "ListInsightsMetricData",
            &json!({
                "EventSource": "s3.amazonaws.com",
                "EventName": "PutObject",
                "InsightType": "ApiCallRateInsight",
                "TrailName": identifier,
            }),
        )
        .await
}

/// A `TrailName` naming no trail is refused, in either form and whether the trail was
/// never created or has since been deleted; one that names a live trail reports its ARN.
#[tokio::test]
async fn a_trail_name_naming_no_trail_is_refused_whichever_form_names_it() {
    let emulator = Emulator::new();

    // The ARN form is built from an ARN the emulator itself minted, so this suite states
    // no ARN layout of its own.
    let anchor = emulator
        .call(
            "CreateTrail",
            &json!({ "Name": "arn-form-anchor", "S3BucketName": BUCKET }),
        )
        .await
        .expect_ok("CreateTrail for the ARN form")["TrailARN"]
        .as_str()
        .expect("a created trail carries its ARN")
        .to_string();
    let (prefix, _) = anchor
        .rsplit_once('/')
        .expect("a trail ARN ends in trail/<name>");
    let arn_of = |name: &str| format!("{prefix}/{name}");

    for name in NAMES {
        let forms = [
            ("a bare name", name.to_string()),
            ("the trail ARN", arn_of(name)),
        ];

        for (form, identifier) in &forms {
            let case = format!("{name}: {form} before the trail exists");
            let reply = report_series(&emulator, identifier).await;
            reply.expect_error(&case, 400, "InvalidParameterException");
            let expected = unresolvable_trail_name(identifier);
            assert_eq!(
                reply.message(),
                expected,
                "case {case}: expected {expected:?}, got {:?}",
                reply.body
            );
        }

        emulator
            .call(
                "CreateTrail",
                &json!({ "Name": name, "S3BucketName": BUCKET }),
            )
            .await
            .expect_ok(&format!("{name}: CreateTrail"));

        for (form, identifier) in &forms {
            let case = format!("{name}: {form} while the trail is live");
            let reply = report_series(&emulator, identifier).await;
            let body = reply.expect_ok(&case).clone();
            assert_eq!(
                body.get("TrailARN").and_then(Value::as_str),
                Some(arn_of(name).as_str()),
                "case {case}: expected the resolved trail's ARN, got {body:?}"
            );
        }

        emulator
            .call("DeleteTrail", &json!({ "Name": name }))
            .await
            .expect_ok(&format!("{name}: DeleteTrail"));

        for (form, identifier) in &forms {
            let case = format!("{name}: {form} after the trail is deleted");
            let reply = report_series(&emulator, identifier).await;
            reply.expect_error(&case, 400, "InvalidParameterException");
            let expected = unresolvable_trail_name(identifier);
            assert_eq!(
                reply.message(),
                expected,
                "case {case}: expected {expected:?}, got {:?}",
                reply.body
            );
        }
    }
}

/// An Insights-metric `NextToken` the service never issued is refused with the token
/// alone interpolated: no other member of the request is part of that refusal.
#[tokio::test]
async fn an_unissued_insights_metric_token_names_the_token_alone() {
    let emulator = Emulator::new();

    // (case, the Period the call asks for, the token it sends)
    let rows: [(&str, i64, &str); 6] = [
        ("a base64-looking cursor", 60, "Zm9yZ2VkLWN1cnNvcg"),
        ("the same cursor at another period", 300, "Zm9yZ2VkLWN1cnNvcg"),
        ("the same cursor at the default period", 3600, "forged"),
        ("an empty-looking cursor", 60, "-"),
        ("a cursor with a separator", 300, "60:0"),
        ("a cursor off the period grid", 60, "90061"),
    ];

    for (case, period, token) in rows {
        let reply = emulator
            .call(
                "ListInsightsMetricData",
                &json!({
                    "EventSource": "cloudtrail.amazonaws.com",
                    "EventName": "GetTrailStatus",
                    "InsightType": "ApiCallRateInsight",
                    "Period": period,
                    "DataType": "FillWithZeros",
                    "NextToken": token,
                }),
            )
            .await;
        reply.expect_error(case, 400, "InvalidParameterException");
        let expected = unreadable_next_token(token);
        assert_eq!(
            reply.message(),
            expected,
            "case {case}: expected {expected:?}, got {:?}",
            reply.body
        );
        assert!(
            !reply.message().contains(&period.to_string()),
            "case {case}: a token that cannot be read says nothing about the Period, \
             got {:?}",
            reply.body
        );
    }
}

/// A lookup marker replayed against other parameters is refused as a token/request
/// mismatch; a value that is no marker keeps the unreadable-marker sentence.
#[tokio::test]
async fn a_lookup_marker_replayed_against_other_parameters_states_the_mismatch() {
    let emulator = Emulator::new();

    // Three served calls, so a lookup filtered to them has a page boundary to issue a
    // real marker at.
    for name in ["marker-one", "marker-two", "marker-three"] {
        emulator
            .call(
                "CreateTrail",
                &json!({ "Name": name, "S3BucketName": BUCKET }),
            )
            .await
            .expect_ok("CreateTrail for the event history");
    }

    let first_page = json!({
        "MaxResults": 1,
        "LookupAttributes": [{ "AttributeKey": "EventName", "AttributeValue": "CreateTrail" }],
    });
    let issued = emulator
        .call("LookupEvents", &first_page)
        .await
        .expect_ok("the first page")
        .get("NextToken")
        .and_then(Value::as_str)
        .expect("a page boundary issues a marker")
        .to_string();

    // (case, the token the replay sends, the parameters it sends it with, the sentence
    // the refusal must carry)
    let rows: Vec<(&str, String, Value, &str)> = vec![
        (
            "another value for the same attribute",
            issued.clone(),
            json!({ "LookupAttributes": [{ "AttributeKey": "EventName", "AttributeValue": "GetTrailStatus" }] }),
            MISMATCHED_MARKER,
        ),
        (
            "another attribute key",
            issued.clone(),
            json!({ "LookupAttributes": [{ "AttributeKey": "ReadOnly", "AttributeValue": "false" }] }),
            MISMATCHED_MARKER,
        ),
        (
            "the attribute dropped",
            issued.clone(),
            json!({}),
            MISMATCHED_MARKER,
        ),
        (
            "a second attribute added",
            issued.clone(),
            json!({ "LookupAttributes": [
                { "AttributeKey": "EventName", "AttributeValue": "CreateTrail" },
                { "AttributeKey": "ReadOnly", "AttributeValue": "false" },
            ] }),
            MISMATCHED_MARKER,
        ),
        (
            "a bound added to the window",
            issued.clone(),
            json!({
                "LookupAttributes": [{ "AttributeKey": "EventName", "AttributeValue": "CreateTrail" }],
                "StartTime": 1_700_000_000i64,
            }),
            MISMATCHED_MARKER,
        ),
        (
            "a value that is no marker",
            "not-a-marker".to_string(),
            json!({ "LookupAttributes": [{ "AttributeKey": "EventName", "AttributeValue": "CreateTrail" }] }),
            UNREADABLE_MARKER,
        ),
        (
            "a marker with a byte appended",
            format!("{issued}00"),
            json!({ "LookupAttributes": [{ "AttributeKey": "EventName", "AttributeValue": "CreateTrail" }] }),
            UNREADABLE_MARKER,
        ),
        (
            "a marker cut in half",
            issued[..issued.len() / 2].to_string(),
            json!({ "LookupAttributes": [{ "AttributeKey": "EventName", "AttributeValue": "CreateTrail" }] }),
            UNREADABLE_MARKER,
        ),
    ];

    for (case, token, parameters, expected) in rows {
        let mut request = json!({ "MaxResults": 1, "NextToken": token });
        if let Some(members) = parameters.as_object() {
            for (member, value) in members {
                request[member] = value.clone();
            }
        }
        let reply = emulator.call("LookupEvents", &request).await;
        reply.expect_error(case, 400, "InvalidNextTokenException");
        assert_eq!(
            reply.message(),
            expected,
            "case {case}: expected {expected:?}, got {:?}",
            reply.body
        );
    }

    // The marker still resumes the lookup it was issued for.
    let mut resumed = first_page.clone();
    resumed["NextToken"] = json!(issued);
    emulator
        .call("LookupEvents", &resumed)
        .await
        .expect_ok("the marker's own lookup");
}
