// SPDX-License-Identifier: CC0-1.0

//! Resilience Hub's resource grouping recommendation TASK through the assembled
//! ROUTER: `StartResourceGroupingRecommendationTask` and
//! `DescribeResourceGroupingRecommendationTask` end to end over the wire a client
//! actually talks to.
//!
//! The rule pinned here: a grouping recommendation task is started only for an
//! application this service HOLDS, it is addressed by the `groupingId` the start
//! minted, it reports the non-terminal status until the clock reaches its end and the
//! terminal one from then on — and one task runs per application at a time, so a
//! start while the newest task is still running answers THAT task while a start once
//! it has ended mints a new one.
//!
//! The exhaustive tables — every form of `appArn` that resolves to no application,
//! and every form of `groupingId` that addresses no task of the application it is
//! asked under — are the owning crate's own, in
//! `services/service-com-amazonaws-resiliencehub-awsresiliencehub/tests/all/application_lifecycle.rs`,
//! beside that service's other task suites. What this suite adds is the view from the
//! router: the same rule where the service is mounted the way the emulator mounts it.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_resiliencehub_awsresiliencehub::state::ComAmazonawsResiliencehubAwsresiliencehubState;

/// The endpoint host; its first label is the route key the service claims.
const HOST: &str = "resiliencehub.us-east-1.amazonaws.com";

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The two `ResourcesGroupingRecGenStatusType` values a task of this emulator
/// reports, written out here rather than read from the crate so this suite pins what
/// a client sees (the modelled enum is `Pending | InProgress | Failed | Success`,
/// `smithy_query query="shape" shape="ResourcesGroupingRecGenStatusType"`).
const PENDING: &str = "Pending";
const SUCCESS: &str = "Success";

/// Resilience Hub over one shared engine, and that engine, so a case can move the
/// CLOCK a task is waiting on instead of sleeping through its span.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These requests carry an unverifiable placeholder signature: this suite tests
    // the operations, not SigV4.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_resiliencehub_awsresiliencehub::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// What a dispatched request answered.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype`; empty on success.
    error_code: String,
    body: Value,
}

impl Reply {
    /// The response body, asserting the call succeeded.
    fn ok(&self, case: &str) -> &Value {
        assert_eq!(
            self.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?} {:?}",
            self.status, self.error_code, self.body
        );
        &self.body
    }

    /// A string member of the body, or the empty string when it carries none.
    fn text(&self, member: &str) -> String {
        self.body
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// POST one request to the service through the router, exactly as the server front
/// door does.
async fn post(router: &MultiServiceRouter, target: &str, body: &Value) -> Reply {
    let payload = serde_json::to_vec(body).expect("serializable body");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{HOST}{target}"))
        .header("host", HOST)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/resiliencehub/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(Bytes::from(payload))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&raw)}))
    };
    Reply {
        status,
        error_code,
        body,
    }
}

/// An application named `name`, and the `appArn` `CreateApp` minted for it.
async fn create_an_app(router: &MultiServiceRouter, name: &str) -> String {
    let reply = post(router, "/create-app", &json!({"name": name})).await;
    reply.ok(name)["app"]["appArn"]
        .as_str()
        .expect("a minted appArn")
        .to_string()
}

/// `StartResourceGroupingRecommendationTask` for one application.
async fn start_a_task(router: &MultiServiceRouter, app_arn: &str) -> Reply {
    post(
        router,
        "/start-resource-grouping-recommendation-task",
        &json!({"appArn": app_arn}),
    )
    .await
}

/// `DescribeResourceGroupingRecommendationTask` for one application, naming
/// `grouping_id` when the case gives one.
async fn describe_a_task(
    router: &MultiServiceRouter,
    app_arn: &str,
    grouping_id: Option<&str>,
) -> Reply {
    let body = match grouping_id {
        Some(grouping_id) => json!({"appArn": app_arn, "groupingId": grouping_id}),
        None => json!({"appArn": app_arn}),
    };
    post(
        router,
        "/describe-resource-grouping-recommendation-task",
        &body,
    )
    .await
}

/// Move the clock one task is waiting on into the PAST, so a case can read what the
/// finished task reports without sleeping through its span.
fn finish_the_task(engine: &Arc<engine::InMemoryEngine>, app_arn: &str, grouping_id: &str) {
    engine
        .state::<ComAmazonawsResiliencehubAwsresiliencehubState>()
        .lock()
        .grouping_task_mut(app_arn, grouping_id)
        .expect("the task the call recorded")
        .completes_at = SystemTime::now() - Duration::from_secs(1);
}

/// Through the router: the start answers the handle it minted and the non-terminal
/// status, the read reports that same task whether or not it names the handle, a
/// start while it runs answers it rather than a second task, and a start once it has
/// ended mints a new handle while the ended task stays readable under its own.
#[tokio::test]
async fn a_grouping_task_round_trips_and_a_restart_mints_a_new_one_after_it_ends() {
    let (router, engine) = emulator();
    let app_arn = create_an_app(&router, "router-grouping").await;

    let started = start_a_task(&router, &app_arn).await;
    let body = started.ok("the start").clone();
    let first = started.text("groupingId");
    assert_eq!(
        started.text("appArn"),
        app_arn,
        "case \"the start\": the answer is about the application asked for, got {body}"
    );
    assert!(
        !first.is_empty() && first != app_arn,
        "case \"the start\": a server-minted groupingId, got {body}"
    );
    assert_eq!(
        started.text("status"),
        PENDING,
        "case \"the start\": a task that has just started has not finished, got {body}"
    );

    for (case, named) in [
        ("read by its own handle", Some(first.as_str())),
        ("read with no handle", None),
    ] {
        let read = describe_a_task(&router, &app_arn, named).await;
        let body = read.ok(case).clone();
        assert_eq!(
            (read.text("groupingId"), read.text("status")),
            (first.clone(), PENDING.to_string()),
            "case {case:?}: the running task the start minted, got {body}"
        );
    }

    let again = start_a_task(&router, &app_arn).await;
    let body = again.ok("a start while the task runs").clone();
    assert_eq!(
        again.text("groupingId"),
        first,
        "case \"a start while the task runs\": the running task, got {body}"
    );

    finish_the_task(&engine, &app_arn, &first);
    let ended = describe_a_task(&router, &app_arn, Some(&first)).await;
    let body = ended.ok("the ended task").clone();
    assert_eq!(
        ended.text("status"),
        SUCCESS,
        "case \"the ended task\": it reports its terminal status, got {body}"
    );

    let restarted = start_a_task(&router, &app_arn).await;
    let body = restarted.ok("a restart after the end").clone();
    let second = restarted.text("groupingId");
    assert_ne!(
        second, first,
        "case \"a restart after the end\": a new task is minted, got {body}"
    );
    assert_eq!(
        describe_a_task(&router, &app_arn, None)
            .await
            .text("groupingId"),
        second,
        "case \"the read with no handle after the restart\": the newest task"
    );
    let still_there = describe_a_task(&router, &app_arn, Some(&first)).await;
    let body = still_there.ok("the ended task after the restart").clone();
    assert_eq!(
        (still_there.text("groupingId"), still_there.text("status")),
        (first.clone(), SUCCESS.to_string()),
        "case \"the ended task after the restart\": it stays readable as it ended, got {body}"
    );
}

/// Through the router, an application this service holds none of has no task to start
/// and none to read: the two rows here are the ARN of an application deleted since
/// and one nothing was ever created under. The full table of forms is the owning
/// crate's.
#[tokio::test]
async fn an_application_the_router_holds_none_of_has_no_grouping_task() {
    let (router, _engine) = emulator();

    let deleted = create_an_app(&router, "router-grouping-deleted").await;
    start_a_task(&router, &deleted)
        .await
        .ok("seeding the application to delete");
    post(&router, "/delete-app", &json!({"appArn": deleted}))
        .await
        .ok("deleting the application");

    let rows = [
        ("an application deleted since", deleted.clone()),
        (
            "an application id nothing was created under",
            format!(
                "arn:aws:resiliencehub:{REGION}:000000000000:app/00000000-0000-4000-8000-000000000000"
            ),
        ),
    ];

    for (case, app_arn) in rows {
        let sentence = format!("App not found for appArn {app_arn}");
        for (call, reply) in [
            ("start", start_a_task(&router, &app_arn).await),
            ("read", describe_a_task(&router, &app_arn, None).await),
        ] {
            assert_eq!(
                (reply.status, reply.error_code.as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?} ({call}): expected HTTP 404 ResourceNotFoundException, got {} {:?} \
                 {:?}",
                reply.status,
                reply.error_code,
                reply.body
            );
            assert_eq!(
                reply.text("message"),
                sentence,
                "case {case:?} ({call}): expected the message {sentence:?}, got {:?}",
                reply.body
            );
        }
    }
}
