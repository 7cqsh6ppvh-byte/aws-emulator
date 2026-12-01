// SPDX-License-Identifier: CC0-1.0

//! The WIDTH of the ISO 8601 text the `util.time` family writes an instant as, end to end
//! through `EvaluateCode`.
//!
//! The rule under test: AppSync writes an ISO 8601 instant in UTC to the MILLISECOND — the
//! precision the family's own epoch reading carries — so the text always carries exactly three
//! fractional digits (`util.time.nowISO8601()` is documented as "a String representation of UTC
//! in ISO8601 format" and AppSync's own example of it is `2018-02-06T19:01:35.000Z`). The text
//! an instant is written as therefore does not depend on the value the instant happens to hold:
//! a whole second is `…:35.000Z`, an instant whose fractional second ends in a zero is
//! `…:20.380Z`, and neither is written shorter. A reader that takes the text apart by position,
//! or compares two of them, can only do so because every instant is written the same way.
//!
//! The sibling suite `clock_iso8601_layout` holds the same rule over the readings either side
//! of the epoch; what this one adds is the AGREEMENT of the family's two writers — the text the
//! clock reader answers is the text the conversion writes for the reading that text parses back
//! to, asserted without reading this process's clock at all — and rows the fraction's own digits
//! generalise over: one trailing zero, two, a leading zero inside it, every digit significant.
//!
//! Both halves go through the router the production emulator mounts, so what is asserted is
//! what a signed `EvaluateCode` request observes.

use serde_json::Value;

// The router, the request helper and the module completion are the crate's shared test
// harness, reused rather than copied.
use super::error_contract::{call, router, Answer};
use super::evaluate_code::mapping;

/// The operation's own path: `POST /v1/dataplane-evaluatecode`
/// (`smithy_query(query="operation", operation="EvaluateCode")`).
const PATH: &str = "/v1/dataplane-evaluatecode";

/// The only runtime AppSync supports (`AppSyncRuntime`: `name` "the only allowed value is
/// APPSYNC_JS", `runtimeVersion` "the only allowed version is 1.0.0").
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The module an APPSYNC_JS resolver imports `util` from.
const UTILS: &str = "@aws-appsync/utils";

/// How many characters `yyyy-MM-ddTHH:mm:ss.SSSZ` is: the one width every instant is written
/// at.
const WIDTH: usize = 24;

/// Evaluate `code` as a `request` mapping and answer what the emulator answered.
async fn evaluate(router: &smithy_server_runtime::MultiServiceRouter, code: &str) -> Answer {
    call(
        router,
        "POST",
        PATH,
        Some(serde_json::json!({
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
            "code": mapping(code),
            "context": "{}",
            "function": "request",
        })),
    )
    .await
}

/// The `evaluationResult` of a served call, parsed.
fn result(case: &str, answer: &Answer) -> Value {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected status 200, got {answer:?}"
    );
    let rendered = answer.body["evaluationResult"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an evaluationResult, got {answer:?}"));
    serde_json::from_str(rendered)
        .unwrap_or_else(|_| panic!("case {case:?}: the result is a JSON document, got {rendered}"))
}

/// One row: the epoch millisecond reading a conversion is asked for, and the text it must be
/// written as.
struct Row {
    case: &'static str,
    millis: i64,
    expected: &'static str,
}

/// The rows, spanning the digits of the fractional second and the instant itself.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one millisecond after the epoch",
            millis: 1,
            expected: "1970-01-01T00:00:00.001Z",
        },
        Row {
            case: "a fractional second whose last digit is a zero",
            millis: 1_700_000_000_380,
            expected: "2023-11-14T22:13:20.380Z",
        },
        Row {
            case: "a fractional second whose last two digits are zeros",
            millis: 1_700_000_000_200,
            expected: "2023-11-14T22:13:20.200Z",
        },
        Row {
            case: "a fractional second carrying leading zeros",
            millis: 1_700_000_000_007,
            expected: "2023-11-14T22:13:20.007Z",
        },
        Row {
            case: "a fractional second with every digit significant",
            millis: 1_700_000_000_123,
            expected: "2023-11-14T22:13:20.123Z",
        },
        Row {
            case: "the last millisecond of a year",
            millis: 946_684_799_999,
            expected: "1999-12-31T23:59:59.999Z",
        },
    ]
}

/// RULE: a conversion writes the instant it is given as UTC to the millisecond, so the text
/// carries three fractional digits whatever the reading is — and reading that text back answers
/// the reading it was written from.
#[tokio::test]
async fn an_instant_is_written_to_the_millisecond_whatever_its_fractional_second_is() {
    let router = router();
    for Row {
        case,
        millis,
        expected,
    } in rows()
    {
        let code = format!(
            "import {{ util }} from '{UTILS}';\n\
             export function request(ctx) {{ const text = \
             util.time.epochMilliSecondsToISO8601({millis}); \
             return {{text: text, \
             parsed: util.time.parseISO8601ToEpochMilliSeconds(text)}} }}\n"
        );
        let answered = result(case, &evaluate(&router, &code).await);
        let text = answered["text"].as_str().unwrap_or_default();
        assert_eq!(
            text, expected,
            "case {case:?}: expected {expected:?}, got {text:?}"
        );
        assert_eq!(
            text.len(),
            WIDTH,
            "case {case:?}: every instant is written at the same width, got {text:?}"
        );
        assert_eq!(
            answered["parsed"].as_i64(),
            Some(millis),
            "case {case:?}: reading {text:?} back must answer {millis}, got {answered:?}"
        );
    }
}

/// RULE, for the helper that READS the clock: the same text, so what it answers can be taken
/// apart or compared like any other instant this family writes. Nothing here asserts on the
/// clock's value — only on how the instant it read is written, and that writing the reading it
/// parses back to answers that same text, which is what "one instant is written one way" means
/// across the two writers of this family.
#[tokio::test]
async fn the_clock_reader_writes_its_instant_to_the_millisecond_too() {
    let router = router();
    let code = format!(
        "import {{ util }} from '{UTILS}';\n\
         export function request(ctx) {{ const text = util.time.nowISO8601(); \
         const parsed = util.time.parseISO8601ToEpochMilliSeconds(text); \
         return {{text: text, parsed: parsed, \
         again: util.time.epochMilliSecondsToISO8601(parsed)}} }}\n"
    );
    // Several turns, because the defect this pins shows only for the readings whose
    // fractional second ends in a zero.
    for turn in 0..8 {
        let case = format!("turn {turn}");
        let answered = result(&case, &evaluate(&router, &code).await);
        let text = answered["text"].as_str().unwrap_or_default();
        assert_eq!(
            text.len(),
            WIDTH,
            "case {case:?}: expected an instant written at {WIDTH} characters, got {text:?}"
        );
        assert!(
            text.ends_with('Z') && text.as_bytes().get(19) == Some(&b'.'),
            "case {case:?}: expected UTC written to the millisecond, got {text:?}"
        );
        let fraction = &text[20..WIDTH - 1];
        assert!(
            fraction.len() == 3 && fraction.bytes().all(|digit| digit.is_ascii_digit()),
            "case {case:?}: expected three fractional digits, got {fraction:?} in {text:?}"
        );
        assert_eq!(
            answered["again"].as_str(),
            Some(text),
            "case {case:?}: the conversion must write the reading the text parses back to as \
             that same text, got {answered:?}"
        );
    }
}
