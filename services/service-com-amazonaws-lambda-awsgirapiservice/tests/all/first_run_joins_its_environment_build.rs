// SPDX-License-Identifier: CC0-1.0

//! Which EXECUTION ENVIRONMENT the first run of a function that already reports itself ready
//! is served in: `CreateFunction`, `GetFunctionConfiguration` polled until the function
//! reports `Active`, and then the first `Invoke` of it.
//!
//! The RULE pinned here: **the half of an execution environment that reads no function's
//! configuration is stood up while the function is being PROVISIONED ("when you create a
//! function, Lambda provisions an instance of the function and its supporting resources",
//! `CreateFunction`), and standing it up takes longer than the window the function reports that
//! provisioning in — so the first run of a function that already reports `Active` regularly
//! arrives while that build is still in flight. Such a run is served in THAT environment: it
//! waits for what is left of the one build its own provisioning started and never stands a
//! second interpreter up beside it, whoever makes it and whether or not the build had finished
//! when it arrived.**
//!
//! Why it is worth a suite: the only readiness a client can wait for is the function's own
//! `State`, and nothing of the model exposes the pool. A first run that built an interpreter of
//! its own while this process was already building one for it pays that build twice over — the
//! visible cost being the latency of the first delivery through a freshly created function,
//! which is what a client watching an event source's first message sees — and the two builds
//! run on this host at once.
//!
//! The rows differ along what the rule generalises over: whether the build its provisioning
//! started is still IN FLIGHT when the first run arrives or has already finished standing up.
//! The other path an environment is ever asked for by — a queue mapping's own poller rather
//! than a caller — is driven by [`crate::zz_timing_probe`], which shares this suite's readings
//! of the pool.
//!
//! What is asserted is never a SPAN: the readings are which environment served the run
//! ([`warm_pool::adopted_blanks`], [`warm_pool::joined_blank_builds`]) and what the run
//! answered, both facts rather than timings. The sibling
//! [`crate::pre_provisioned_execution_environments`] pins what a run that waited for a STANDING
//! environment observes in it, and [`crate::chain_latency_probe`] the same over a mapping that
//! waited; only here is the first run made as soon as the function reports ready, which is when
//! a client makes it.
//!
//! The suite RUNS handlers, so it takes this target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::execution::warm_pool;
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{call, create_running_function, router_with_queues, LOOK_AGAIN};
use crate::invoke_request_id::{is_host_bound, one_invocation_stream_at_a_time};

/// Where `Invoke` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// How long a wait for a condition the emulator owes keeps looking. Generous: a row fails only
/// when the work did not happen at all.
const BUDGET: Duration = Duration::from_secs(60);

/// The function's own `Timeout`, in seconds, under the default `VisibilityTimeout` of a queue a
/// mapping polls: Lambda takes a queue mapping only while the queue hides a message for at
/// least as long as the function may run.
///
/// `pub(crate)` because the sibling that drives the mapping's own path
/// ([`crate::zz_timing_probe`]) runs the same function under it.
pub(crate) const FUNCTION_TIMEOUT: i64 = 10;

/// How many times a row re-drives its invocation while the answer reports one of this test
/// binary's own host bounds rather than a run ([`is_host_bound`]).
const HOST_BOUND_ATTEMPTS: usize = 4;

/// The handler the `Invoke` rows run: it answers a document of its own, so a row that reads one
/// read a run rather than a refusal.
const ANSWERING_HANDLER: &str = r#"
def lambda_handler(event, context):
    return {"ran": True}
"#;

/// How many runs of this process have been served in an environment it was ALREADY standing up
/// for them: one that had finished standing up and was adopted, and one still being stood up
/// that the run was handed to and waited for.
///
/// Readings of the pool, like [`crate::pre_provisioned_execution_environments`] takes: the two
/// are read as one number because the rule is about what a run did NOT do — stand an
/// interpreter of its own up — and either reading is a run that did not. `pub(crate)` so the
/// sibling that drives the mapping's own path ([`crate::zz_timing_probe`]) reads the pool the
/// same way.
pub(crate) fn served_by_the_pool() -> u64 {
    warm_pool::adopted_blanks().saturating_add(warm_pool::joined_blank_builds())
}

/// Wait until an execution environment this process stood up is STANDING, for a row whose first
/// run is made once the build has finished.
async fn awaited_standing(case: &str, served_before: u64) {
    let deadline = Instant::now() + BUDGET;
    loop {
        // Or one has already been served out of the pool, which is what becomes of a standing
        // one: either way nothing of this row is waiting on a build any more.
        if warm_pool::standing_blanks() > 0 || served_by_the_pool() > served_before {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the provisioning of the function to stand an execution \
             environment up, got none standing and none served past {served_before}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One `Invoke` on `name`, re-driven while the answer reports one of this process's own host
/// bounds instead of a run of the handler.
async fn invoked(router: &MultiServiceRouter, name: &str) -> (u16, String) {
    let uri = format!("{FUNCTIONS_URI}/{name}/invocations");
    let mut answered = call(router, "POST", &uri, &json!({})).await;
    for _ in 1..HOST_BOUND_ATTEMPTS {
        if !is_host_bound(answered.status, &answered.text()) {
            break;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
        answered = call(router, "POST", &uri, &json!({})).await;
    }
    (answered.status, answered.text())
}

/// One row of the table: whether the first run is made as soon as the function reports ready or
/// once the environment its provisioning stands up really is standing.
struct Row {
    case: &'static str,
    /// The function the row creates.
    name: &'static str,
    /// Whether the row waits for a standing environment before making its first run. `false`
    /// is what a client does: the only readiness it can wait for is the function's `State`.
    waits_for_standing: bool,
}

/// RULE: the first run of a function that reports `Active` is served in the execution
/// environment its own provisioning stood up — adopted where that build has finished, and
/// waited for where it is still in flight — so no run stands a second interpreter up beside
/// the one this process was already building for it.
#[tokio::test]
async fn a_functions_first_run_is_served_in_the_environment_its_provisioning_stood_up() {
    let _stream = one_invocation_stream_at_a_time().await;
    let rows = [
        Row {
            case: "a first invocation made as soon as the function reports ready",
            name: "joins-the-build-in-flight",
            waits_for_standing: false,
        },
        Row {
            case: "a first invocation made once the environment stands",
            name: "adopts-the-standing-one",
            waits_for_standing: true,
        },
    ];
    let mut read = 0_usize;
    for row in &rows {
        let case = row.case;
        let router = router_with_queues();
        let served_before = served_by_the_pool();
        create_running_function(
            &router,
            case,
            row.name,
            ANSWERING_HANDLER,
            FUNCTION_TIMEOUT,
            &json!({}),
        )
        .await;
        if row.waits_for_standing {
            awaited_standing(case, served_before).await;
        }

        let (status, body) = invoked(&router, row.name).await;
        if is_host_bound(status, &body) {
            continue;
        }
        read += 1;
        assert_eq!(
            status, 200,
            "case {case:?}: the first invocation of a function reporting Active must be \
             answered, got {status} {body}"
        );
        let answered: Value = serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("case {case:?}: {body} is not a document ({error})"));
        assert_eq!(
            answered["ran"],
            json!(true),
            "case {case:?}: expected the handler's own document, got {answered}"
        );
        let served = served_by_the_pool();
        assert!(
            served > served_before,
            "case {case:?}: expected the first run to be served in the execution environment \
             this process was already standing up for it, so more than {served_before} runs to \
             have been served out of the pool, got {served}"
        );
    }
    assert!(
        read > 0,
        "no row of the table was answered by a run at all: every one was ended by this \
         process's own host bounds, so the rule was never observed"
    );
}
