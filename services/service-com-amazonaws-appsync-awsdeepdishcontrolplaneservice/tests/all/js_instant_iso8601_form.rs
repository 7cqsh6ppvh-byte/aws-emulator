// SPDX-License-Identifier: CC0-1.0

//! The PADDING of the fractional second in the ISO 8601 text the `util.time` family writes,
//! and the form the clock's own reading is written in over several readings — driven through
//! `EvaluateCode` (`POST /v1/dataplane-evaluatecode`) so the APPSYNC_JS runtime and the `$util`
//! library behind it are exercised as a resolver reaches them.
//!
//! The rule is the one `clock_iso8601_layout` states — an instant this family writes as ISO
//! 8601 text is UTC written to the MILLISECOND, three fractional digits whatever millisecond
//! it stands at, and reading that text back answers the reading it was written from — and this
//! suite takes the two halves of it that suite's rows do not reach:
//!
//! * the fraction's LEADING digits. A remainder under a tenth of a second has to be padded on
//!   the LEFT (`.001`, `.010`, `.090`), which is the half a formatter writing the remainder as
//!   a plain number gets wrong while still writing three digits for `.180`; each row also
//!   reads its text back, so a padded fraction states the reading it was written from rather
//!   than a hundred times it.
//! * the clock reading, over SEVERAL turns rather than one. A fraction written only as far as
//!   its last non-zero digit shows on the readings whose remainder ENDS in a zero, which is
//!   roughly one reading in ten, so one turn can pass against a formatter that trims; every
//!   turn here is held to the same form.

use serde_json::{json, Value};

use crate::error_contract::{call, router, Answer};
use crate::evaluate_code::mapping;

/// The operation's own path
/// (`smithy_query(query="operation", operation="EvaluateCode")`).
const PATH: &str = "/v1/dataplane-evaluatecode";

/// The only runtime AppSync supports (`AppSyncRuntime`: `name` APPSYNC_JS, `runtimeVersion`
/// 1.0.0).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// The module an APPSYNC_JS resolver imports `util` from.
const UTILS: &str = "@aws-appsync/utils";

/// How many characters an instant written to the millisecond takes
/// (`1970-01-01T00:00:00.000Z`).
const INSTANT_LENGTH: usize = 24;

/// How many fractional digits one carries.
const FRACTIONAL_DIGITS: usize = 3;

/// How many readings of the clock the form is held over: enough that a fraction trimmed at its
/// last non-zero digit — which shows on about one reading in ten — is caught rather than
/// waited for.
const TURNS: usize = 5;

/// How far apart two readings of this process's one clock may stand and still be that clock: a
/// bound generous enough that a loaded host does not fail it, and far short of anything that
/// would hide a different clock.
const CLOCK_WINDOW_MILLIS: i64 = 600_000;

/// Run `code` as the request mapping and answer what the emulator answered.
async fn evaluated(router: &smithy_server_runtime::MultiServiceRouter, code: &str) -> Answer {
    let body = json!({
        "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        "code": mapping(code),
        "context": "{}",
        "function": "request",
    });
    call(router, "POST", PATH, Some(body)).await
}

/// The `evaluationResult` of a run that must have been served.
fn result(case: &str, answer: &Answer) -> Value {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected status 200, got {answer:?}"
    );
    let stated = answer.body["evaluationResult"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a result, got {answer:?}"));
    serde_json::from_str(stated)
        .unwrap_or_else(|error| panic!("case {case:?}: the result is JSON ({error}): {stated}"))
}

/// A remainder that needs padding on the left, and the text its reading is written as.
struct PaddedRow {
    case: &'static str,
    millis: i64,
    written: &'static str,
}

/// A remainder under a tenth of a second is written with its leading zeros, and reads back as
/// the reading it was written from.
#[tokio::test]
async fn a_fraction_under_a_tenth_of_a_second_is_padded_on_the_left() {
    let router = router();
    let rows = [
        PaddedRow {
            case: "a single millisecond, needing two leading zeros",
            millis: 1,
            written: "1970-01-01T00:00:00.001Z",
        },
        PaddedRow {
            case: "ten milliseconds, needing one leading zero and ending in one",
            millis: 10,
            written: "1970-01-01T00:00:00.010Z",
        },
        PaddedRow {
            case: "ninety milliseconds at a recent instant",
            millis: 1_700_000_000_090,
            written: "2023-11-14T22:13:20.090Z",
        },
        PaddedRow {
            case: "nine milliseconds at a recent instant",
            millis: 1_700_000_000_009,
            written: "2023-11-14T22:13:20.009Z",
        },
    ];

    for row in &rows {
        let case = row.case;
        let code = format!(
            "import {{ util }} from '{UTILS}';\n\
             export function request(ctx) {{ const at = \
             util.time.epochMilliSecondsToISO8601({millis}); return {{at: at, \
             read: util.time.parseISO8601ToEpochMilliSeconds(at)}} }}\n",
            millis = row.millis
        );
        let produced = result(case, &evaluated(&router, &code).await);
        assert_eq!(
            produced["at"].as_str(),
            Some(row.written),
            "case {case:?}: expected {:?}, got {produced}",
            row.written
        );
        assert_eq!(
            produced["read"].as_i64(),
            Some(row.millis),
            "case {case:?}: expected the text to read back as {}, got {produced}",
            row.millis
        );
    }
}

/// Every reading of the clock is written in that same form, whatever remainder the reading
/// landed on.
#[tokio::test]
async fn every_clock_reading_is_written_in_that_same_form() {
    let router = router();
    let code = format!(
        "import {{ util }} from '{UTILS}';\n\
         export function request(ctx) {{ return {{at: util.time.nowISO8601(), \
         millis: util.time.nowEpochMilliSeconds()}} }}\n"
    );
    for turn in 0..TURNS {
        let case = format!("turn {turn}");
        let produced = result(&case, &evaluated(&router, &code).await);
        let at = produced["at"].as_str().unwrap_or_default();
        assert_eq!(
            at.len(),
            INSTANT_LENGTH,
            "case {case:?}: expected an instant stated to the millisecond, got {at:?}"
        );
        assert!(
            at.ends_with('Z'),
            "case {case:?}: expected UTC closed by Z, got {at:?}"
        );
        let fraction = at
            .rsplit_once('.')
            .map(|(_whole, fraction)| fraction.trim_end_matches('Z'))
            .unwrap_or_default();
        assert_eq!(
            fraction.len(),
            FRACTIONAL_DIGITS,
            "case {case:?}: expected {FRACTIONAL_DIGITS} fractional digits, got {at:?}"
        );
        assert!(
            fraction.chars().all(|digit| digit.is_ascii_digit()),
            "case {case:?}: expected the fraction to be digits, got {at:?}"
        );
        // The text states an instant of the same clock the millisecond reading beside it was
        // taken from, read back through the family's own parse. The two are separate readings
        // of one clock, so they are held to each other with room to spare.
        let code = format!(
            "import {{ util }} from '{UTILS}';\n\
             export function request(ctx) {{ return \
             {{read: util.time.parseISO8601ToEpochMilliSeconds('{at}')}} }}\n"
        );
        let read = result(&case, &evaluated(&router, &code).await);
        let stated = read["read"].as_i64().unwrap_or_default();
        let beside = produced["millis"].as_i64().unwrap_or_default();
        assert!(
            (stated - beside).abs() < CLOCK_WINDOW_MILLIS,
            "case {case:?}: expected {at:?} to read back as an instant of the same clock as \
             the reading beside it ({beside}), got {stated}"
        );
    }
}
