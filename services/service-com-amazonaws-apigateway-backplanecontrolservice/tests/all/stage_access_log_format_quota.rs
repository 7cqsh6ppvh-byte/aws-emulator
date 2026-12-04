// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SIZE and the SHAPE an `accessLogSettings.format` may have: how
//! long a format a stage stores may be, and that it is one line.
//!
//! THE RULE UNDER TEST, one level above the recorded case (one format, one length):
//!
//! > An access log format is accepted up to API Gateway's published stage quota of 3000
//! > CHARACTERS — counted as the code units the text is made of, so a format of non-ASCII
//! > characters is measured by what it spells rather than by the bytes it is encoded in, and a
//! > supplementary character counts as the two units it is made of — and its TEXT is "A single
//! > line format of the access logs of data" (`AccessLogSettings$format`), so a format whose
//! > text carries a line break is no format at all, whatever it says. A format the rule admits
//! > is stored and read back by `GetStage` character for character; one it does not is
//! > `BadRequestException` stating the rule it broke, and the stage keeps the format it
//! > already had.
//!
//! The rows span what the rule generalises over: the format's LENGTH (far under the quota, one
//! short of it, exactly at it, one past it, well past it), the KIND of characters it is
//! written in (ASCII, a non-ASCII character of the Basic Multilingual Plane, a supplementary
//! character of two code units), and WHERE a line break stands — inside the format's text
//! (including between two lines that both identify the request), at its leading edge, or at
//! its end, which is the one place a break leaves the format one line.
//!
//! What this suite is NOT about is WHICH identifiers satisfy the request-identifier
//! requirement, which the sibling `stage_access_log_format` suite owns: every row here names
//! `$context.requestId`, so a row is judged on the rule it is about.

use serde_json::{json, Value};

use service_common::api_gateway_access_logs::{
    format_length, format_must_be_a_single_line, format_too_long, MAX_FORMAT_CHARACTERS,
};

use crate::rest_api_lifecycle::{assert_failure, create_api, Answer, Gateway};
use crate::stage_lifecycle::{create_deployment, get_stage};

/// The stage every row patches.
const STAGE: &str = "prod";

/// The destination the settings name, which is a well-formed log group ARN; nothing about the
/// size rule depends on it.
const DESTINATION: &str =
    "arn:aws:logs:us-east-1:000000000000:log-group:/aws/apigateway/orders-access";

/// The error shape a refused `UpdateStage` carries.
const BAD_REQUEST: &str = "BadRequestException";

/// The identifier of the request every row's format names, so no row is refused for naming
/// none.
const IDENTIFIER: &str = "$context.requestId";

/// The format the stage is configured with BEFORE each row, which a refused row has to leave
/// untouched.
const PREVIOUS_FORMAT: &str = "$context.requestId $context.status";

/// A format of exactly `characters` code units, written in `filler`: the identifier, then as
/// many `filler` characters as fit.
///
/// `filler` is one character of the row's kind, so a row at the quota is at the quota in the
/// units the rule counts — a supplementary character costs two of them, so one ASCII
/// character fills the odd unit a row of them would leave. The identifier is followed by a
/// space, because a reference ends where its member name does: filler run straight onto it
/// would spell a longer name and name no identifier at all.
fn format_of(characters: usize, filler: char) -> String {
    let mut format = format!("{IDENTIFIER} ");
    while format_length(&format) + filler.len_utf16() <= characters {
        format.push(filler);
    }
    while format_length(&format) < characters {
        format.push('x');
    }
    assert_eq!(
        format_length(&format),
        characters,
        "a format of {characters} code units in {filler:?} must measure {characters}"
    );
    format
}

/// `UpdateStage` replacing the access log destination and then the format.
async fn set_format(gateway: &Gateway, api: &str, format: &str) -> Answer {
    gateway
        .call(
            "PATCH",
            &format!("/restapis/{api}/stages/{STAGE}"),
            Some(json!({
                "patchOperations": [
                    {
                        "op": "replace",
                        "path": "/accessLogSettings/destinationArn",
                        "value": DESTINATION,
                    },
                    { "op": "replace", "path": "/accessLogSettings/format", "value": format },
                ],
            })),
        )
        .await
}

/// An api with one deployment released to [`STAGE`], already carrying [`PREVIOUS_FORMAT`].
async fn configured_api(gateway: &Gateway, name: &str) -> String {
    let (api, _root) = create_api(gateway, name).await;
    create_deployment(gateway, &api, name, json!({ "stageName": STAGE })).await;
    let configured = set_format(gateway, &api, PREVIOUS_FORMAT).await;
    assert_eq!(
        configured.status, 200,
        "case {name:?}: expected the stage to take the format it starts with, got {} with {:?}",
        configured.status, configured.body
    );
    api
}

/// One row: what it is called, the format it patches, and the message it earns (`None` when
/// the format is stored).
struct Row {
    case: String,
    format: String,
    refusal: Option<String>,
}

/// The rows: the lengths and the character kinds the rule generalises over, plus where a
/// line feed may and may not stand.
fn rows() -> Vec<Row> {
    let stored = |case: &str, format: String| Row {
        case: case.to_string(),
        format,
        refusal: None,
    };
    let refused = |case: &str, format: String, refusal: String| Row {
        case: case.to_string(),
        format,
        refusal: Some(refusal),
    };
    let mut rows = vec![
        stored("a short ascii format", IDENTIFIER.to_string()),
        stored(
            "an ascii format one short of the quota",
            format_of(MAX_FORMAT_CHARACTERS - 1, 'x'),
        ),
        stored(
            "an ascii format exactly at the quota",
            format_of(MAX_FORMAT_CHARACTERS, 'x'),
        ),
        refused(
            "an ascii format one past the quota",
            format_of(MAX_FORMAT_CHARACTERS + 1, 'x'),
            format_too_long(),
        ),
        refused(
            "an ascii format well past the quota",
            format_of(MAX_FORMAT_CHARACTERS * 3, 'x'),
            format_too_long(),
        ),
        // A character of the Basic Multilingual Plane outside ASCII takes two UTF-8 bytes
        // and ONE code unit, so a format at the quota in characters is past it in bytes:
        // the quota is not counted in the bytes the format is encoded in.
        stored(
            "a format of two-byte characters at the quota",
            format_of(MAX_FORMAT_CHARACTERS, 'é'),
        ),
        // A supplementary character is TWO code units, so the quota admits half as many of
        // them as of a character in the Basic Multilingual Plane.
        stored(
            "a format of supplementary characters at the quota",
            format_of(MAX_FORMAT_CHARACTERS, '𝄞'),
        ),
        refused(
            "a format of supplementary characters past the quota",
            format!("{}𝄞", format_of(MAX_FORMAT_CHARACTERS, '𝄞')),
            format_too_long(),
        ),
        // AWS's own sample formats are written with tabs between the variables, so a tab is
        // part of one line rather than a break between two.
        stored(
            "a format carrying a tab, which breaks no line",
            format!("{IDENTIFIER}\t$context.status"),
        ),
        // The one break that leaves a format a single line is the one that ENDS it: a
        // recorded call carrying a format written with a trailing line feed is SERVED, and
        // the format is stored as it was written.
        stored(
            "a format written with a trailing line feed",
            format!("{IDENTIFIER} $context.status\n"),
        ),
    ];
    // A line break anywhere but at the END of the format's text is a format that would write
    // a record split across lines, whatever the text says: a line feed alone, the pair a text
    // file ends a line with, a blank line between the two, two lines that BOTH identify the
    // request, and a break at the format's leading edge.
    for (named, broken) in [
        ("a line feed", format!("{IDENTIFIER}\n$context.status")),
        (
            "the pair that ends a line together",
            format!("{IDENTIFIER}\r\n$context.status"),
        ),
        ("two line feeds", format!("{IDENTIFIER}\n\n$context.status")),
        (
            "a line feed between two lines that both identify the request",
            format!("{IDENTIFIER}\n{IDENTIFIER}"),
        ),
        (
            "a leading line feed",
            format!("\n{IDENTIFIER} $context.status"),
        ),
    ] {
        rows.push(refused(
            &format!("a format broken by {named}"),
            broken.clone(),
            format_must_be_a_single_line(&broken),
        ));
    }
    rows
}

#[tokio::test]
async fn a_format_is_stored_up_to_the_published_quota_as_one_line() {
    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            format,
            refusal,
        } = row;
        // One emulator per row, so what a row stored cannot decide the next row's answer.
        let gateway = Gateway::new();
        let api = configured_api(&gateway, &format!("access-log-size-{index}")).await;
        let answer = set_format(&gateway, &api, &format).await;
        let Some(refusal) = refusal else {
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the format of {} characters to be stored, got {} \
                 with {:?}",
                format_length(&format),
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.body["accessLogSettings"]["format"],
                json!(format),
                "case {case:?}: expected the stored format to be reported character for \
                 character, got {:?}",
                answer.body["accessLogSettings"]["format"]
            );
            // The round trip: what the patch stored is what the stage reads back.
            let read = get_stage(&gateway, &api, STAGE).await;
            assert_eq!(
                read.body["accessLogSettings"]["format"],
                json!(format),
                "case {case:?}: expected GetStage to read the format back character for \
                 character, got {:?}",
                read.body["accessLogSettings"]["format"]
            );
            continue;
        };
        assert_failure(&answer, 400, BAD_REQUEST, &case);
        let message = answer.body["message"].as_str().unwrap_or_default();
        assert_eq!(
            message, refusal,
            "case {case:?}: expected the refusal {refusal:?} for a format of {} characters, \
             got {message:?}",
            format_length(&format)
        );
        // A refused patch leaves the stage's stored format exactly as it was.
        let read = get_stage(&gateway, &api, STAGE).await;
        assert_eq!(
            read.body["accessLogSettings"]["format"],
            json!(PREVIOUS_FORMAT),
            "case {case:?}: a refused patch must leave the previous format in place, got {:?}",
            read.body["accessLogSettings"]["format"]
        );
        assert_ne!(
            read.body["accessLogSettings"],
            Value::Null,
            "case {case:?}: a refused patch must leave the settings the stage had, got none"
        );
    }
}
