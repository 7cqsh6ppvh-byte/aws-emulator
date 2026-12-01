// SPDX-License-Identifier: CC0-1.0

//! The ISO 8601 text the `util.time` helper family writes an instant as, driven through
//! `EvaluateCode` so the APPSYNC_JS runtime and the `$util` library behind it are exercised
//! exactly as a resolver reaches them.
//!
//! The rule under test: **an instant this family writes as ISO 8601 text is UTC written to the
//! MILLISECOND — `yyyy-MM-dd'T'HH:mm:ss.SSS'Z'` — so the fractional second is always three
//! digits, whatever millisecond the instant stands at**, and reading that text back
//! (`parseISO8601ToEpochMilliSeconds`) answers the reading it was written from. Source of the
//! layout: the AppSync resolver-utility reference for `util.time.nowISO8601` ("a String
//! representation of UTC in ISO8601 format") and `util.time.epochMilliSecondsToISO8601`.
//!
//! The rows differ along what the rule generalises over: the fractional part of the reading
//! (none, one digit's worth, a hundred, a single millisecond, the largest fraction), and the
//! side of the epoch the instant falls on.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::error_contract::{call, router, Answer};
use crate::evaluate_code::mapping;

/// The operation's own path: `POST /v1/dataplane-evaluatecode`
/// (`smithy_query(query="operation", operation="EvaluateCode")`).
const PATH: &str = "/v1/dataplane-evaluatecode";

/// The only runtime AppSync supports (`AppSyncRuntime`: name `APPSYNC_JS`, runtimeVersion
/// `1.0.0`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The module an APPSYNC_JS resolver imports `util` from.
const UTILS: &str = "@aws-appsync/utils";

/// How many characters the ISO 8601 text of an instant written to the millisecond carries:
/// `yyyy-MM-dd'T'HH:mm:ss.SSS'Z'`.
const ISO8601_LENGTH: usize = 24;

/// Run `code` as the response half of a mapping and answer what the emulator reported.
async fn evaluate(code: &str) -> Answer {
    let router = router();
    let request = json!({
        "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        "code": mapping(code),
        "context": "{}",
        // Which half of the mapping to run: the response handler is where each row computes.
        "function": "response",
    });
    call(&router, "POST", PATH, Some(request)).await
}

/// The `evaluationResult` document of an answer.
fn result(case: &str, answer: &Answer) -> Value {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected EvaluateCode to answer 200, got {answer:?}"
    );
    serde_json::from_str(
        answer.body["evaluationResult"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a result, got {answer:?}")),
    )
    .unwrap_or_else(|error| {
        panic!("case {case:?}: the result is a JSON document: {error}, got {answer:?}")
    })
}

#[tokio::test]
async fn an_instant_is_written_as_iso_8601_text_to_the_millisecond() {
    // (case, the epoch millisecond reading, the text that reading is written as)
    let rows: [(&str, i64, &str); 7] = [
        (
            "a reading standing on a whole second",
            1_700_000_000_000,
            "2023-11-14T22:13:20.000Z",
        ),
        (
            "a fraction whose last digit is a zero",
            1_700_000_000_180,
            "2023-11-14T22:13:20.180Z",
        ),
        (
            "a fraction of a hundred milliseconds",
            1_700_000_000_100,
            "2023-11-14T22:13:20.100Z",
        ),
        (
            "a fraction of a single millisecond",
            1_700_000_000_001,
            "2023-11-14T22:13:20.001Z",
        ),
        (
            "the largest fraction a millisecond reading carries",
            1_700_000_000_999,
            "2023-11-14T22:13:20.999Z",
        ),
        ("the epoch itself", 0, "1970-01-01T00:00:00.000Z"),
        (
            "a reading before the epoch",
            -1,
            "1969-12-31T23:59:59.999Z",
        ),
    ];

    for (case, millis, expected) in rows {
        // Written, then read back: one reading written and read again is the same reading.
        let answer = evaluate(&format!(
            "import {{ util }} from '{UTILS}';\n\
             export function response(ctx) {{\n\
               const at = util.time.epochMilliSecondsToISO8601({millis});\n\
               return {{at: at, read: util.time.parseISO8601ToEpochMilliSeconds(at)}};\n\
             }}\n"
        ))
        .await;
        let produced = result(case, &answer);
        let at = produced["at"].as_str().unwrap_or_default();
        assert_eq!(
            at, expected,
            "case {case:?}: expected the instant written to the millisecond, got {at:?}"
        );
        assert_eq!(
            at.len(),
            ISO8601_LENGTH,
            "case {case:?}: expected {ISO8601_LENGTH} characters of ISO 8601 text, got {at:?}"
        );
        assert_eq!(
            produced["read"].as_i64(),
            Some(millis),
            "case {case:?}: expected the text to read back as the reading it was written \
             from, got {produced:?}"
        );
    }
}

#[tokio::test]
async fn the_clock_reading_is_written_in_the_same_layout() {
    // The helper that reads this process's clock writes its instant the same way, and the
    // epoch reading beside it is the same instant.
    let answer = evaluate(&format!(
        "import {{ util }} from '{UTILS}';\n\
         export function response(ctx) {{\n\
           return {{at: util.time.nowISO8601(), \
                    read: util.time.parseISO8601ToEpochMilliSeconds(util.time.nowISO8601())}};\n\
         }}\n"
    ))
    .await;
    let case = "the clock reading";
    let produced = result(case, &answer);
    let at = produced["at"].as_str().unwrap_or_default();
    assert_eq!(
        at.len(),
        ISO8601_LENGTH,
        "case {case:?}: expected {ISO8601_LENGTH} characters of ISO 8601 text, got {at:?}"
    );
    assert!(
        at.ends_with('Z') && at.get(19..20) == Some("."),
        "case {case:?}: expected UTC text carrying a fractional second, got {at:?}"
    );
    let read = produced["read"].as_i64().unwrap_or_default();
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_millis(),
    )
    .expect("the reading fits");
    // A generous window: the assertion is that the text states THIS process's clock, not how
    // fast the host runs.
    assert!(
        (read - now).abs() < 600_000,
        "case {case:?}: expected the clock this process reads, got {read} against {now}"
    );
}
