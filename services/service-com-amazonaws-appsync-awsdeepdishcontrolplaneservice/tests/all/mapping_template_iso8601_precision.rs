// SPDX-License-Identifier: CC0-1.0

//! The ISO 8601 text the `util.time` family writes for a reading BEFORE the epoch, driven
//! through `EvaluateCode` so the APPSYNC_JS runtime and the `$util` library behind it are
//! exercised as a resolver reaches them.
//!
//! The rule is the one `clock_iso8601_layout` states and `js_instant_iso8601_form` takes the
//! padding half of — an instant this family writes as ISO 8601 text is UTC written to the
//! MILLISECOND, three fractional digits whatever millisecond it stands at, and reading that
//! text back answers the reading it was written from. Those suites' rows all stand at or
//! after the epoch, and the helpers take "an epoch milliseconds timestamp" with no lower
//! bound, so this one holds the same rule on the NEGATIVE side of it: a reading before the
//! epoch borrows from the second it falls in, which is where a rendering that writes the
//! remainder as a plain signed number states a fraction that is not the instant's.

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

/// Run `code` as the request mapping and answer the `evaluationResult` of a run that must
/// have been served.
async fn computed(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    code: &str,
) -> Value {
    let body = json!({
        "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        "code": mapping(code),
        "context": "{}",
        "function": "request",
    });
    let answer: Answer = call(router, "POST", PATH, Some(body)).await;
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

/// One reading and the text it is written as.
struct Row {
    case: &'static str,
    millis: i64,
    written: &'static str,
}

/// A reading at or before the epoch is written to the millisecond in that same form, and
/// reads back as the reading it was written from.
///
/// The rows differ along what the rule generalises over on this side of the epoch: the epoch
/// itself, the last millisecond before it, a fraction needing a leading digit there, a whole
/// second before it, and an instant a day earlier whose fraction is half a second.
#[tokio::test]
async fn a_reading_before_the_epoch_is_written_to_the_millisecond_too() {
    let router = router();
    let rows = [
        Row {
            case: "the epoch itself",
            millis: 0,
            written: "1970-01-01T00:00:00.000Z",
        },
        Row {
            case: "the last millisecond before the epoch",
            millis: -1,
            written: "1969-12-31T23:59:59.999Z",
        },
        Row {
            case: "seven milliseconds before the epoch, a fraction needing a leading nine",
            millis: -7,
            written: "1969-12-31T23:59:59.993Z",
        },
        Row {
            case: "a whole second before the epoch",
            millis: -1_000,
            written: "1969-12-31T23:59:59.000Z",
        },
        Row {
            case: "half a second before the day before the epoch",
            millis: -86_400_500,
            written: "1969-12-30T23:59:59.500Z",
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
        let produced = computed(case, &router, &code).await;
        let at = produced["at"].as_str().unwrap_or_default();
        assert_eq!(
            at, row.written,
            "case {case:?}: expected {:?}, got {produced}",
            row.written
        );
        assert_eq!(
            at.len(),
            INSTANT_LENGTH,
            "case {case:?}: expected an instant stated to the millisecond, got {at:?}"
        );
        assert_eq!(
            produced["read"].as_i64(),
            Some(row.millis),
            "case {case:?}: expected the text to read back as {}, got {produced}",
            row.millis
        );
    }
}
