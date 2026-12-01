// SPDX-License-Identifier: CC0-1.0

//! How `StopPipeline` words the refusal of a pipeline that is not in a status a stop is
//! eligible from — driven end to end over HTTP.
//!
//! The rule, one level above the recorded case (a second stop of a pipeline already stopped):
//!
//! > A lifecycle call this service refuses because the pipeline's status is not one the call is
//! > eligible from answers `409 ConflictException` stating the ELIGIBLE SET — the statuses the
//! > caller has to get the pipeline into, compared as a set because the order carries no
//! > meaning — and the pipeline's CURRENT status, read out of stored state. The wording names
//! > no pipeline, and the refusal leaves the status exactly as it was.
//!
//! The rows differ along what the rule generalises over: the pipeline's name (both published
//! `PipelineName` `@length(3, 28)` bounds and a hyphen-and-digit shape), its unit counts, and
//! how it reached the ineligible status (stopped after the create, and stopped again after a
//! restart). Each row also pins the other side of the rule: a stop of a pipeline in an
//! eligible status is served, and the pipeline reaches `STOPPED`.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A region that is not the emulator default, so nothing under test can depend on a
/// default-region code path.
const REGION: &str = "eu-west-2";

/// The statuses a stop is eligible from, written out here rather than read from the service so
/// the message is compared against the rule and not against the code that renders it.
///
/// Source: the `PipelineStatus` values in which a pipeline has something running to stop
/// (`smithy_query(query="shape", shape="PipelineStatus")` lists CREATING, ACTIVE, UPDATING,
/// DELETING, CREATE_FAILED, UPDATE_FAILED, STARTING, START_FAILED, STOPPING, STOPPED) — it is
/// running, or an update left it failed with what was running still running.
const STOP_ELIGIBLE: [&str; 2] = ["ACTIVE", "UPDATE_FAILED"];

/// The fixed head of the refusal's wording.
const HEAD: &str = "Only pipelines with one of the following statuses are eligible for stopping: ";

/// The fixed text between the eligible set and the current status.
const MIDDLE: &str = ". The current status is ";

/// What one call answered.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: String,
    body: Value,
}

impl Answer {
    /// The error message the response carries, under either casing a protocol may render the
    /// `message` member with.
    fn message(&self) -> String {
        for key in ["message", "Message"] {
            if let Some(text) = self.body.get(key).and_then(Value::as_str) {
                return text.to_string();
            }
        }
        panic!("expected an error message in {:?}", self.body)
    }

    /// One member of the returned `Pipeline`.
    fn member(&self, name: &str) -> &Value {
        &self.body["Pipeline"][name]
    }

    fn status_value(&self) -> String {
        self.member("Status")
            .as_str()
            .unwrap_or_else(|| panic!("expected a Status in {:?}", self.body))
            .to_string()
    }
}

fn new_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern and is exercised elsewhere; these
    // cases are about this service's behaviour.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_osis_amazonopensearchingestionservice::EmulatedService::new(engine),
    );
    router
}

async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Answer {
    let payload = match body {
        Some(value) => bytes::Bytes::from(serde_json::to_vec(&value).expect("serialize body")),
        None => bytes::Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://osis.{REGION}.amazonaws.com{path}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/osis/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(['/', ':'])
                .next()
                .unwrap_or(value)
                .trim()
                .to_string()
        })
        .unwrap_or_default();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Answer {
        status,
        error_type,
        body,
    }
}

async fn create_pipeline(router: &MultiServiceRouter, name: &str, min: i64, max: i64) -> Answer {
    call(
        router,
        "POST",
        "/2022-01-01/osis/createPipeline",
        Some(json!({
            "PipelineName": name,
            "MinUnits": min,
            "MaxUnits": max,
            "PipelineConfigurationBody": "version: \"2\"\n",
        })),
    )
    .await
}

async fn get_pipeline(router: &MultiServiceRouter, name: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/2022-01-01/osis/getPipeline/{name}"),
        None,
    )
    .await
}

async fn stop_pipeline(router: &MultiServiceRouter, name: &str) -> Answer {
    call(
        router,
        "PUT",
        &format!("/2022-01-01/osis/stopPipeline/{name}"),
        None,
    )
    .await
}

async fn start_pipeline(router: &MultiServiceRouter, name: &str) -> Answer {
    call(
        router,
        "PUT",
        &format!("/2022-01-01/osis/startPipeline/{name}"),
        None,
    )
    .await
}

/// Split `Only pipelines with one of the following statuses are eligible for stopping:
/// <statuses>. The current status is <status>.` into the eligible set and the current status,
/// or `None` when the message is not that wording.
fn parse_eligibility_refusal(message: &str) -> Option<(BTreeSet<String>, String)> {
    let rest = message.strip_prefix(HEAD)?;
    let tail = rest.strip_suffix('.')?;
    let (statuses, current) = tail.split_once(MIDDLE)?;
    Some((
        statuses
            .split(", ")
            .map(|status| status.trim().to_string())
            .collect(),
        current.to_string(),
    ))
}

/// One row: the pipeline a stop is refused for, and how it got into the status it is in.
struct Row {
    case: &'static str,
    name: &'static str,
    min_units: i64,
    max_units: i64,
    /// Whether the pipeline is started again and stopped a second time before the refused
    /// stop, so the ineligible status is reached by two different routes.
    restart_first: bool,
}

/// RULE: a stop of a pipeline whose status is not one a stop is eligible from is refused 409
/// ConflictException stating the eligible set and the pipeline's current status, with no
/// pipeline name, and the status is left alone.
#[tokio::test]
async fn stopping_an_ineligible_pipeline_states_the_eligible_statuses_and_the_current_one() {
    let rows = [
        Row {
            case: "shortest legal name, stopped after the create",
            name: "abc",
            min_units: 1,
            max_units: 1,
            restart_first: false,
        },
        Row {
            case: "longest legal name, stopped after the create",
            name: "a-very-long-pipeline-name-28",
            min_units: 2,
            max_units: 5,
            restart_first: false,
        },
        Row {
            case: "hyphen-and-digit name, stopped again after a restart",
            name: "p-1-2-3",
            min_units: 3,
            max_units: 3,
            restart_first: true,
        },
    ];
    let expected_eligible: BTreeSet<String> =
        STOP_ELIGIBLE.iter().map(|status| status.to_string()).collect();

    for Row {
        case,
        name,
        min_units,
        max_units,
        restart_first,
    } in rows
    {
        let router = new_router();
        let created = create_pipeline(&router, name, min_units, max_units).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the pipeline to be created, got {} / {:?}",
            created.status, created.body
        );
        let read = get_pipeline(&router, name).await;
        assert_eq!(
            read.status_value(),
            "ACTIVE",
            "case {case:?}: expected the created pipeline to reach ACTIVE, got {:?}",
            read.body
        );

        // The other side of the rule: a running pipeline IS eligible, so the stop is served.
        let stopped = stop_pipeline(&router, name).await;
        assert_eq!(
            stopped.status, 200,
            "case {case:?}: stopping a running pipeline must be served, got {} / {:?}",
            stopped.status, stopped.body
        );
        let read = get_pipeline(&router, name).await;
        assert_eq!(
            read.status_value(),
            "STOPPED",
            "case {case:?}: expected the stopped pipeline to reach STOPPED, got {:?}",
            read.body
        );

        if restart_first {
            let started = start_pipeline(&router, name).await;
            assert_eq!(
                started.status, 200,
                "case {case:?}: expected the restart to be served, got {} / {:?}",
                started.status, started.body
            );
            let again = stop_pipeline(&router, name).await;
            assert_eq!(
                again.status, 200,
                "case {case:?}: stopping the restarted pipeline must be served, got {} / {:?}",
                again.status, again.body
            );
            let read = get_pipeline(&router, name).await;
            assert_eq!(
                read.status_value(),
                "STOPPED",
                "case {case:?}: expected the restarted pipeline to reach STOPPED, got {:?}",
                read.body
            );
        }

        // The refused stop: the pipeline is in a status no stop is eligible from.
        let refused = stop_pipeline(&router, name).await;
        assert_eq!(
            refused.status, 409,
            "case {case:?}: expected 409, got {} / {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type, "ConflictException",
            "case {case:?}: expected ConflictException, got {:?}",
            refused.error_type
        );
        let message = refused.message();
        let (eligible, reported) = parse_eligibility_refusal(&message).unwrap_or_else(|| {
            panic!("case {case:?}: expected the eligibility wording, got {message:?}")
        });
        // The order of the list carries no meaning, so it is compared as a set.
        assert_eq!(
            eligible, expected_eligible,
            "case {case:?}: expected the eligible statuses {expected_eligible:?}, got {eligible:?}"
        );
        assert_eq!(
            reported, "STOPPED",
            "case {case:?}: expected the pipeline's current status \"STOPPED\", got {reported:?}"
        );
        assert!(
            !message.contains(name),
            "case {case:?}: this wording names no pipeline, got {message:?}"
        );

        // The refusal changed nothing: the pipeline is in the status it was in.
        let read = get_pipeline(&router, name).await;
        assert_eq!(
            read.status_value(),
            "STOPPED",
            "case {case:?}: a refused stop must leave the status alone, got {:?}",
            read.body
        );
    }
}
