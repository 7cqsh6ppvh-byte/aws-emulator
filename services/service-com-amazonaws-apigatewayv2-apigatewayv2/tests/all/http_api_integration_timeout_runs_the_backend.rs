// SPDX-License-Identifier: CC0-1.0

//! What an integration's `TimeoutInMillis` bounds: how long THE GATEWAY WAITS for the function
//! it invoked, not whether that function runs.
//!
//! RULE: **an `AWS_PROXY` integration's invocation is synchronous ("Keep the connection open
//! until the function returns a response or times out", `Invoke$InvocationType`), and
//! `Integration$TimeoutInMillis` — "custom timeout … between 50 and 30,000 milliseconds for
//! HTTP APIs" — is the deadline the GATEWAY answers by: a run that overruns it leaves the
//! caller with the gateway's own `503` `{"message":"Service Unavailable"}` for an integration
//! that produced no response in time, while the invocation the gateway made is one Lambda
//! performs to the END — so whatever the run does (the lines it logs, the calls its handler
//! makes) is there afterwards, exactly as it is for a caller that invoked the function itself.
//! The function's own `Timeout` is what bounds the RUN, and Lambda applies it.**
//!
//! The rows span what the rule generalises over: the integration's timeout against the length
//! of the run (the smallest timeout the member admits, one well above it, and one longer than
//! the run itself) and therefore both outcomes — the gateway's refusal for a run that had not
//! answered yet, and the function's own answer for one that had. Every row asserts the SAME
//! thing about the run: the line the handler logs for that row's path reaches the function's
//! log group. For the refusal rows that is what "the gateway stopped waiting" must not mean:
//! an invocation taken away mid-run logs nothing, and a backend that cannot tell a gateway that
//! stopped waiting from one that never called is a backend a client cannot reason about.
//!
//! The `REQUEST` authorizer's own deadline (AWS publishes 10 s, and `Authorizer` declares no
//! member for it) is the same hop through the same invocation
//! (`crate::service::invoke::lambda::invoke_function`), so it is covered by the same reading;
//! this suite drives the deadline a caller can CHOOSE, which is the integration's.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::time::{Duration, Instant};

use crate::http_api_access_logging::{delivered_to, emulator};
use crate::http_api_backend_dispatch::{given_api, given_function};
use crate::websocket_handshake_data_plane::send;

/// The function every row's route fronts, and the log group AWS Lambda holds its runs' output
/// in (`/aws/lambda/{function-name}`).
const FUNCTION: &str = "integration-timeout-backend";
const LOG_GROUP: &str = "/aws/lambda/integration-timeout-backend";

/// How long the handler takes before it logs and answers. Comfortably longer than the two
/// timeouts the refusal rows give the gateway, and comfortably shorter than the timeout the
/// served row gives it, so which outcome a row asserts does not depend on how fast the host
/// runs.
const RUN_SECONDS: u64 = 1;

/// The handler: it sleeps, then logs the path it was invoked for and answers. The log line is
/// what says the run REACHED ITS END, and the path in it is what says which row's invocation
/// it was.
const SLEEPS_THEN_LOGS: &str = "import time\n\
     \n\
     \n\
     def lambda_handler(event, context):\n\
     \x20   time.sleep(1)\n\
     \x20   print('ran for ' + event.get('rawPath', ''))\n\
     \x20   return {'statusCode': 200, 'body': 'answered-by-the-function'}\n";

/// The status and body the function answers with, for the row whose timeout outlasts the run.
const SERVED: u16 = 200;
const FUNCTIONS_BODY: &str = "answered-by-the-function";

/// The gateway's own answer for an integration that had not answered within its timeout.
const UNAVAILABLE: u16 = 503;
const UNAVAILABLE_MESSAGE: &str = "Service Unavailable";

/// The route every row deploys, which serves whatever path a row addresses, and the stage it
/// is deployed to.
const ROUTE_KEY: &str = "ANY /{proxy+}";

/// How long a row waits for the run's log line, and how often it looks: a generous deadline
/// bounding no behaviour the rows assert on, and a poll rather than a sleep, so the wait ends
/// as soon as the line is there.
const LOGGED_WITHIN: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// One row: the timeout the integration gives the gateway, and what the caller is answered.
struct Row {
    case: &'static str,
    /// The path this row addresses, which the handler logs back.
    path: &'static str,
    /// `Integration$TimeoutInMillis`.
    timeout_millis: u64,
    expected: u16,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the smallest timeout the member admits, far shorter than the run",
            path: "/least",
            // "between 50 and 30,000 milliseconds for HTTP APIs"
            // (`Integration$TimeoutInMillis`): the lower bound of that window.
            timeout_millis: 50,
            expected: UNAVAILABLE,
        },
        Row {
            case: "a timeout well above the smallest, still shorter than the run",
            path: "/short",
            timeout_millis: 250,
            expected: UNAVAILABLE,
        },
        Row {
            case: "a timeout longer than the run, so the function's own answer is served",
            path: "/ample",
            timeout_millis: RUN_SECONDS * 1_000 + 29_000,
            expected: SERVED,
        },
    ]
}

/// The `AWS_PROXY` integration of a row: the function it fronts, and the deadline the gateway
/// answers by.
fn integration(function_arn: &str, timeout_millis: u64) -> Value {
    json!({
        "integrationType": "AWS_PROXY",
        "integrationUri": function_arn,
        "payloadFormatVersion": "2.0",
        "timeoutInMillis": timeout_millis
    })
}

/// The `$default` stage with auto-deploy on, so the route serves as soon as it is created.
fn stage() -> Value {
    json!({ "stageName": "$default", "autoDeploy": true })
}

/// Whether the function's log group holds the line one row's run logs.
async fn logged(router: &MultiServiceRouter, path: &str) -> bool {
    delivered_to(router, LOG_GROUP)
        .await
        .unwrap_or_default()
        .iter()
        .any(|line| line.contains(&format!("ran for {path}")))
}

/// Wait for the line one row's run logs, looking again until it is there or the deadline
/// passes.
async fn logged_eventually(router: &MultiServiceRouter, case: &str, path: &str) {
    let deadline = Instant::now() + LOGGED_WITHIN;
    while Instant::now() < deadline {
        if logged(router, path).await {
            return;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    let held = delivered_to(router, LOG_GROUP).await.unwrap_or_default();
    panic!(
        "case {case:?}: the invocation the gateway made must run to its end, so the log group \
         {LOG_GROUP:?} must come to hold the line the run logs for {path:?}; it holds {held:?}"
    );
}

/// RULE: the integration's timeout decides what the CALLER reads and nothing about the run, so
/// a run the gateway stopped waiting for still reaches its end.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_the_gateway_stopped_waiting_for_still_reaches_its_end() {
    let (router, engine) = emulator();
    let function = given_function(
        &router,
        &engine,
        "an api whose route fronts a function that outlasts its timeout",
        FUNCTION,
        SLEEPS_THEN_LOGS,
    )
    .await;

    for row in rows() {
        let case = row.case;
        // One api per row, because the deadline a row varies is the INTEGRATION's.
        let (_api_id, host) = given_api(
            &router,
            case,
            integration(&function, row.timeout_millis),
            ROUTE_KEY,
            stage(),
        )
        .await;

        let answered = send(&router, &host, "GET", row.path, &[]).await;
        assert_eq!(
            answered.status, row.expected,
            "case {case:?}: expected HTTP {} from the stage, got {}",
            row.expected,
            answered.summary()
        );
        if row.expected == UNAVAILABLE {
            assert_eq!(
                answered.body.get("message").and_then(Value::as_str),
                Some(UNAVAILABLE_MESSAGE),
                "case {case:?}: expected the gateway to word its refusal \
                 {UNAVAILABLE_MESSAGE:?}, got {}",
                answered.summary()
            );
        } else {
            assert_eq!(
                answered.text, FUNCTIONS_BODY,
                "case {case:?}: expected the function's own body {FUNCTIONS_BODY:?}, got {}",
                answered.summary()
            );
        }

        // The invocation the gateway made is performed to the end whichever answer the caller
        // read, so the run's own log line arrives either way.
        logged_eventually(&router, case, row.path).await;
    }
}
