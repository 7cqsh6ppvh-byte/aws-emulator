// SPDX-License-Identifier: CC0-1.0

//! What a workspace reports about its ONE Grafana Enterprise free trial, end to end over
//! HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! THE RULE UNDER TEST: `freeTrialConsumed` ("whether this workspace has already fully used
//! its free trial for Grafana Enterprise") is the persisted fact that the one trial the
//! workspace gets can no longer run — its span ran out, or the workspace gave the trial up
//! by having it removed or written over — and a workspace that is CURRENTLY in its trial
//! reports `false` beside the `freeTrialExpiration` that says when that trial ends ("If this
//! workspace is currently in the free trial period for Grafana Enterprise, this value
//! specifies when that free trial ends"). So no answer reports a trial as fully used beside
//! an instant at which it is still to end, and the value a read publishes is the same fact
//! the service gates a further trial on: a further `AssociateLicense` of the free trial is
//! refused exactly when the read says the trial is used up.
//! Source: `smithy_query(query="doc",shape="WorkspaceDescription",member="freeTrialConsumed")`
//! and the same for `freeTrialExpiration`.
//!
//! The table spans what the rule generalises over: every state the one trial can be in —
//! never started, never started while the workspace holds the full licence, running from the
//! association that started it, running and named again, ended by the clock, removed while it
//! ran, and written over by the full licence while it ran — and each row is read back through
//! more than one projection of the workspace, so the pair is asserted wherever a
//! `WorkspaceDescription` is published rather than on one operation.
//!
//! The trial's own span is far longer than any test, so the one case about the clock moves
//! the stored end instant into the past and lets the next read materialise it; nothing waits
//! for a trial to run out and nothing asserts on elapsed time. A licence call leaves a
//! lifecycle the service has already accepted where it was, so a row reaches the trial state
//! it is about without waiting between the calls that get it there.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::state::{
    service_state, FREE_TRIAL_PERIOD, LIFECYCLE_TRANSITION,
};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The two values the model's `LicenseType` admits.
/// Source: `smithy_query(query="shape",shape="LicenseType")`.
const ENTERPRISE: &str = "ENTERPRISE";
const ENTERPRISE_FREE_TRIAL: &str = "ENTERPRISE_FREE_TRIAL";

/// Grafana Labs tokens well within `GrafanaToken`'s published length bounds
/// (`@length(min: 1, max: 36)`), so a licence call that must WRITE can name one the
/// workspace does not already hold. Source:
/// `smithy_query(query="operation",operation="AssociateLicense")`.
const FIRST_GRAFANA_TOKEN: &str = "glc-workspace-token-0011";
const SECOND_GRAFANA_TOKEN: &str = "glc-workspace-token-0012";

/// How long a case waits for a status the clock owes a workspace before giving up, and how
/// often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = LIFECYCLE_TRANSITION.saturating_mul(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The emulator under test: the router a client talks to, beside the one shared engine its
/// handlers write through, so a case can reach the stored record the way the clock does.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    /// The error message, or the empty string when the answer carries none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    /// The `workspace` member a workspace operation answers with.
    fn workspace(&self) -> &Value {
        &self.body["workspace"]
    }

    /// That workspace's reported `freeTrialConsumed`.
    fn free_trial_consumed(&self) -> Option<bool> {
        self.workspace()["freeTrialConsumed"].as_bool()
    }

    /// That workspace's reported `freeTrialExpiration`, in epoch seconds.
    fn free_trial_expiration(&self) -> Option<f64> {
        self.workspace()["freeTrialExpiration"].as_f64()
    }

    /// That workspace's reported `licenseType`, or `None` when it holds no licence.
    fn license_type(&self) -> Option<String> {
        self.workspace()["licenseType"].as_str().map(str::to_string)
    }

    /// That workspace's reported `status`.
    fn workspace_status(&self) -> &str {
        self.workspace()["status"].as_str().unwrap_or_default()
    }

    /// That workspace's reported `modified`, in epoch seconds.
    fn modified(&self) -> Option<f64> {
        self.workspace()["modified"].as_f64()
    }
}

async fn control(emulator: &Emulator, method: &str, uri: &str, body: Option<Value>) -> Answer {
    control_with_headers(emulator, method, uri, body, &[]).await
}

/// Like [`control`], carrying the extra `headers` an operation's `@httpHeader` members
/// travel in.
async fn control_with_headers(
    emulator: &Emulator,
    method: &str,
    uri: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "grafana.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A workspace created through the API, which each case puts into the trial state it is
/// about. It reports no trial of its own: a workspace is created having used none.
async fn new_workspace(emulator: &Emulator) -> String {
    let created = control(
        emulator,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "CUSTOMER_MANAGED",
            "authenticationProviders": ["AWS_SSO"],
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the workspace this case needs must be created, got {} with {:?}",
        created.status, created.body
    );
    assert_eq!(
        created.free_trial_consumed(),
        Some(false),
        "a workspace that has never been given a free trial cannot report one as used up, \
         got {:?}",
        created.body
    );
    created.workspace()["id"]
        .as_str()
        .expect("CreateWorkspace answers an id")
        .to_string()
}

async fn describe(emulator: &Emulator, id: &str) -> Answer {
    control(emulator, "GET", &format!("/workspaces/{id}"), None).await
}

/// `AssociateLicense` on `id` for the licence `license_type`, carrying `grafana_token` in the
/// modelled `Grafana-Token` header when the case names one.
async fn associate(
    emulator: &Emulator,
    id: &str,
    license_type: &str,
    grafana_token: Option<&str>,
) -> Answer {
    let headers: Vec<(&str, &str)> = grafana_token
        .map(|token| vec![("grafana-token", token)])
        .unwrap_or_default();
    control_with_headers(
        emulator,
        "POST",
        &format!("/workspaces/{id}/licenses/{license_type}"),
        None,
        &headers,
    )
    .await
}

/// `DisassociateLicense` on `id` for the licence `license_type`.
async fn disassociate(emulator: &Emulator, id: &str, license_type: &str) -> Answer {
    control(
        emulator,
        "DELETE",
        &format!("/workspaces/{id}/licenses/{license_type}"),
        None,
    )
    .await
}

/// `UpdateWorkspace` on `id`, which answers a `WorkspaceDescription` of its own: a SECOND
/// projection of the same workspace, so a case can read the trial pair off an operation that
/// is not the describe.
async fn update_description(emulator: &Emulator, id: &str, description: &str) -> Answer {
    control(
        emulator,
        "PUT",
        &format!("/workspaces/{id}"),
        Some(json!({"workspaceDescription": description})),
    )
    .await
}

/// Look again at the workspace `id` until it reports `status`, or the deadline passes.
async fn await_status(emulator: &Emulator, id: &str, status: &str) {
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = describe(emulator, id).await;
        if described.workspace_status() == status {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "workspace {id} never reached {status}, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Move the end of the free trial the stored workspace `id` is in to an instant already
/// past, so the next read materialises a trial the clock has ended.
///
/// Written straight into the store because the trial's own span is far longer than any test:
/// what is under test is that the record's end instant is what decides, not that a case can
/// wait for it.
fn end_free_trial_of(emulator: &Emulator, id: &str) {
    let state = service_state(&*emulator.engine).expect("the grafana store is reachable");
    let mut store = state.lock();
    let workspace = store
        .workspaces
        .get_mut(id)
        .unwrap_or_else(|| panic!("the store holds the workspace {id} this case created"));
    assert!(
        workspace.free_trial_expiration.is_some(),
        "the workspace {id} this case associated a free trial with must carry its end"
    );
    workspace.free_trial_expiration = Some(SystemTime::now() - Duration::from_secs(1));
}

/// How the one free trial of the workspace a row starts from got into the state the row is
/// about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrialState {
    /// Never associated at all.
    NeverStarted,
    /// Never associated, on a workspace holding the FULL enterprise licence instead.
    NeverStartedUnderFullLicense,
    /// Running, from the association that started it.
    Running,
    /// Running, and named by a further association while it ran.
    RunningNamedAgain,
    /// Ended by the clock reaching the instant the record carries.
    EndedByTheClock,
    /// Given up by a removal while it still had a span to run.
    RemovedWhileRunning,
    /// Given up by the full licence written over it while it still had a span to run.
    ReplacedWhileRunning,
}

/// One row of the table: a state the workspace's one trial can be in, and what the workspace
/// must report about that trial.
struct TrialRow {
    case: &'static str,
    state: TrialState,
    /// Whether the workspace is CURRENTLY in its trial, which is what makes
    /// `freeTrialExpiration` an instant a read reports.
    in_trial: bool,
    /// What `freeTrialConsumed` must report: the trial can no longer run.
    consumed: bool,
    /// The licence the workspace holds in this state.
    license: Option<&'static str>,
}

fn trial_rows() -> Vec<TrialRow> {
    vec![
        TrialRow {
            case: "a workspace that was never given a free trial",
            state: TrialState::NeverStarted,
            in_trial: false,
            consumed: false,
            license: None,
        },
        TrialRow {
            case: "a workspace holding the full licence, never given a free trial",
            state: TrialState::NeverStartedUnderFullLicense,
            in_trial: false,
            consumed: false,
            license: Some(ENTERPRISE),
        },
        TrialRow {
            case: "a free trial running from the association that started it",
            state: TrialState::Running,
            in_trial: true,
            consumed: false,
            license: Some(ENTERPRISE_FREE_TRIAL),
        },
        TrialRow {
            case: "a running free trial named again",
            state: TrialState::RunningNamedAgain,
            in_trial: true,
            consumed: false,
            license: Some(ENTERPRISE_FREE_TRIAL),
        },
        TrialRow {
            case: "a free trial the clock has ended",
            state: TrialState::EndedByTheClock,
            in_trial: false,
            consumed: true,
            license: None,
        },
        TrialRow {
            case: "a free trial removed while it was still running",
            state: TrialState::RemovedWhileRunning,
            in_trial: false,
            consumed: true,
            license: None,
        },
        TrialRow {
            case: "a free trial the full licence was written over while it ran",
            state: TrialState::ReplacedWhileRunning,
            in_trial: false,
            consumed: true,
            license: Some(ENTERPRISE),
        },
    ]
}

/// Put the workspace `id`'s one trial into the state `state` names, through the operations
/// that reach it (and, for the clock, through the stored end instant).
///
/// A licence call leaves the lifecycle the create started exactly where it was, so these
/// calls need no settled workspace between them and nothing here waits on the clock.
async fn reach_trial_state(emulator: &Emulator, id: &str, case: &str, state: TrialState) {
    let accepted = |answer: &Answer, what: &str| {
        assert_eq!(
            answer.status, 202,
            "case {case:?}: the {what} this case needs must be accepted, got {} with {:?}",
            answer.status, answer.body
        );
    };
    match state {
        TrialState::NeverStarted => {}
        TrialState::NeverStartedUnderFullLicense => {
            let answer = associate(emulator, id, ENTERPRISE, Some(FIRST_GRAFANA_TOKEN)).await;
            accepted(&answer, "full licence");
        }
        TrialState::Running => {
            let answer = associate(emulator, id, ENTERPRISE_FREE_TRIAL, None).await;
            accepted(&answer, "free trial");
        }
        TrialState::RunningNamedAgain => {
            let answer = associate(emulator, id, ENTERPRISE_FREE_TRIAL, None).await;
            accepted(&answer, "free trial");
            // A different token, so the repeat really writes the licence record again.
            let again =
                associate(emulator, id, ENTERPRISE_FREE_TRIAL, Some(FIRST_GRAFANA_TOKEN)).await;
            accepted(&again, "repeated free trial");
        }
        TrialState::EndedByTheClock => {
            let answer = associate(emulator, id, ENTERPRISE_FREE_TRIAL, None).await;
            accepted(&answer, "free trial");
            end_free_trial_of(emulator, id);
        }
        TrialState::RemovedWhileRunning => {
            let answer = associate(emulator, id, ENTERPRISE_FREE_TRIAL, None).await;
            accepted(&answer, "free trial");
            let removed = disassociate(emulator, id, ENTERPRISE_FREE_TRIAL).await;
            accepted(&removed, "removal of the free trial");
        }
        TrialState::ReplacedWhileRunning => {
            let answer = associate(emulator, id, ENTERPRISE_FREE_TRIAL, None).await;
            accepted(&answer, "free trial");
            let replaced = associate(emulator, id, ENTERPRISE, Some(FIRST_GRAFANA_TOKEN)).await;
            accepted(&replaced, "full licence written over the trial");
        }
    }
}

/// THE RULE: `freeTrialConsumed` reports a trial that can no longer run, so a workspace
/// currently IN its trial reports `false` beside the instant that trial ends, and every
/// projection of the workspace reports the same pair.
#[tokio::test]
async fn a_running_free_trial_is_never_reported_as_fully_used() {
    for row in trial_rows() {
        // A fresh store per row: no row can pass on another's write.
        let emulator = emulator();
        let id = new_workspace(&emulator).await;
        reach_trial_state(&emulator, &id, row.case, row.state).await;
        // The one wait of the row: `UpdateWorkspace` below refuses a workspace whose
        // lifecycle is still in flight, and the create started one.
        await_status(&emulator, &id, "ACTIVE").await;

        let described = describe(&emulator, &id).await;
        assert_eq!(
            described.license_type().as_deref(),
            row.license,
            "case {:?}: the workspace must hold licenseType {:?}, got {:?}",
            row.case,
            row.license,
            described.body
        );
        assert_eq!(
            described.free_trial_consumed(),
            Some(row.consumed),
            "case {:?}: expected freeTrialConsumed {}, got {:?}",
            row.case,
            row.consumed,
            described.body
        );
        assert_eq!(
            described.free_trial_expiration().is_some(),
            row.in_trial,
            "case {:?}: expected a reported freeTrialExpiration: {}, got {:?}",
            row.case,
            row.in_trial,
            described.body
        );
        // THE PAIR: no answer reports a trial as fully used beside an instant at which it is
        // still to end.
        assert!(
            described.free_trial_expiration().is_none()
                || described.free_trial_consumed() == Some(false),
            "case {:?}: a workspace reporting when its free trial ends is in that trial, so \
             it cannot report the trial as fully used, got {:?}",
            row.case,
            described.body
        );

        // A SECOND projection of the same workspace reports the same pair: the rule belongs
        // to the workspace record, not to one operation.
        let updated = update_description(&emulator, &id, "the trial pair under test").await;
        assert_eq!(
            (
                updated.status,
                updated.free_trial_consumed(),
                updated.free_trial_expiration(),
            ),
            (
                202,
                Some(row.consumed),
                described.free_trial_expiration(),
            ),
            "case {:?}: expected UpdateWorkspace to report the same trial pair as the \
             describe ({:?} / {:?}), got {} with {:?}",
            row.case,
            described.free_trial_consumed(),
            described.free_trial_expiration(),
            updated.status,
            updated.body
        );

        // Reading the workspace does not move the trial on: a later read reports the same
        // pair again.
        let read_again = describe(&emulator, &id).await;
        assert_eq!(
            (
                read_again.free_trial_consumed(),
                read_again.free_trial_expiration(),
            ),
            (Some(row.consumed), described.free_trial_expiration()),
            "case {:?}: expected a later read to report the same trial pair, got {:?}",
            row.case,
            read_again.body
        );
    }
}

/// THE RULE from the deciding side: the value a read publishes is the fact the service itself
/// gates a further trial on, so a further `AssociateLicense` of the free trial is refused
/// exactly when the read reports the trial as fully used — with the modelled 400
/// `ValidationException` — and accepted, starting a trial that runs a full trial period, in
/// every state the read reports it as not fully used.
#[tokio::test]
async fn a_further_free_trial_is_refused_exactly_when_the_read_says_it_is_used_up() {
    for row in trial_rows() {
        let emulator = emulator();
        let id = new_workspace(&emulator).await;
        reach_trial_state(&emulator, &id, row.case, row.state).await;

        let before = describe(&emulator, &id).await;
        let reported = before
            .free_trial_consumed()
            .expect("every workspace reports whether its free trial is used up");
        assert_eq!(
            reported, row.consumed,
            "case {:?}: expected the read to report freeTrialConsumed {}",
            row.case, row.consumed
        );

        let answered = associate(
            &emulator,
            &id,
            ENTERPRISE_FREE_TRIAL,
            Some(SECOND_GRAFANA_TOKEN),
        )
        .await;
        if reported {
            assert_eq!(
                (answered.status, answered.error_code()),
                (400, "ValidationException"),
                "case {:?}: a workspace reporting its trial fully used must refuse a \
                 further one, got {} with {:?}",
                row.case,
                answered.status,
                answered.body
            );
            assert_eq!(
                answered.message(),
                format!("workspace {id} has already fully used its Grafana Enterprise free trial"),
                "case {:?}: expected the refusal to name the workspace and the trial, got {:?}",
                row.case,
                answered.message()
            );
        } else {
            assert_eq!(
                answered.status, 202,
                "case {:?}: a workspace reporting its trial not fully used must accept a \
                 trial, got {} with {:?}",
                row.case,
                answered.status,
                answered.body
            );
            // The trial it is now in is running, so it is still not reported as fully used,
            // and the instant it ends is a trial period out from the call.
            let after = describe(&emulator, &id).await;
            assert_eq!(
                (
                    after.license_type().as_deref(),
                    after.free_trial_consumed(),
                ),
                (Some(ENTERPRISE_FREE_TRIAL), Some(false)),
                "case {:?}: expected the workspace to be in a running trial it has not \
                 fully used, got {:?}",
                row.case,
                after.body
            );
            let expiration = after.free_trial_expiration().unwrap_or_else(|| {
                panic!(
                    "case {:?}: a workspace in a trial reports when that trial ends, got {:?}",
                    row.case, after.body
                )
            });
            if row.in_trial {
                // The trial was already RUNNING, so this call named the trial the workspace
                // is in: the instant it ends belongs to the association that started it.
                assert_eq!(
                    Some(expiration),
                    before.free_trial_expiration(),
                    "case {:?}: expected the running trial to keep ending where it was due \
                     to, got {:?}",
                    row.case,
                    after.body
                );
            } else {
                // The trial STARTED here, so it ends one trial period after this call.
                let modified = answered
                    .modified()
                    .expect("every workspace reports when it was last modified");
                let span = expiration - modified;
                assert!(
                    (span - FREE_TRIAL_PERIOD.as_secs_f64()).abs() < 1.0,
                    "case {:?}: expected the trial to end {} seconds after the association \
                     that started it, got {span}",
                    row.case,
                    FREE_TRIAL_PERIOD.as_secs()
                );
            }
        }
    }
}
