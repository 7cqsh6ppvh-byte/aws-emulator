// SPDX-License-Identifier: CC0-1.0

//! The span rule DocDB Elastic holds a `preferredMaintenanceWindow` to, end to end over
//! HTTP.
//!
//! One rule, asserted over a TABLE of windows rather than one case: a weekly
//! maintenance window must cover at least the documented 30 minutes, measured forward
//! from its start to its end on the weekly cycle, so a window whose end lies earlier in
//! the week than its start runs into the following week. A window at or above that
//! minimum is accepted, stored and echoed; a shorter one — including one of no length at
//! all — is refused with the service's own `Invalid Input - '<value>'. <rule>` sentence,
//! on BOTH operations that take the member, and leaves nothing behind.
//!
//! The rows differ along what the rule generalises over: the span (zero, one minute, one
//! minute short of the bound, the bound itself, one past it, a day, nearly a whole week),
//! where the window starts, and whether it crosses midnight, a day boundary or the week
//! boundary; both the published bound and the value one past it are covered, and no row
//! is the case the issue that prompted this suite cited for acceptance.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// The region the suite signs with.
const REGION: &str = "us-east-2";

/// The days a `preferredMaintenanceWindow` may name, in the spelling the service
/// reports them in.
///
/// Source: `CreateClusterInput$preferredMaintenanceWindow` doc — "Valid days: Mon, Tue,
/// Wed, Thu, Fri, Sat, Sun".
const MAINTENANCE_DAYS: &[&str] = &["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// The fewest minutes a `preferredMaintenanceWindow` may cover.
///
/// Source: `CreateClusterInput$preferredMaintenanceWindow` doc, identical on
/// `UpdateClusterInput$preferredMaintenanceWindow` — "Constraints: Minimum 30-minute
/// window."
const MIN_SPAN_MINUTES: u32 = 30;

/// The minutes one weekly cycle covers: the window names a day of the week and no date.
const MINUTES_PER_WEEK: u32 = MAINTENANCE_DAYS.len() as u32 * 24 * 60;

/// `Mon:04:00` as minutes from the start of the week — a start inside one day.
const MON_0400: u32 = 4 * 60;
/// `Fri:23:45` — a start whose 30-minute window crosses midnight into the next day.
const FRI_2345: u32 = 4 * 24 * 60 + 23 * 60 + 45;
/// `Sun:23:50` — a start whose 30-minute window crosses the week boundary.
const SUN_2350: u32 = 6 * 24 * 60 + 23 * 60 + 50;

/// A SigV4 `Authorization` header for this service in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/docdb-elastic/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One emulator: the shared engine plus a router carrying only this service.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// Percent-encode one `@httpLabel` value, the way an AWS SDK does.
fn label(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Send one request and return its status and parsed JSON body (`Value::Null` when the
/// body is empty).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://docdb-elastic.{REGION}.amazonaws.com{path}"))
        .header("host", format!("docdb-elastic.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "{method} {path}: body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code of an error response (`__type`, bare or namespaced).
fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// A `CreateCluster` body with every required member and nothing else.
fn minimal_create(name: &str) -> Value {
    json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 1,
    })
}

/// `ddd:hh24:mi` for an instant given as minutes from the start of the week.
fn instant(minute_of_week: u32) -> String {
    let minute_of_week = minute_of_week % MINUTES_PER_WEEK;
    let day = MAINTENANCE_DAYS[(minute_of_week / (24 * 60)) as usize];
    let hour = (minute_of_week / 60) % 24;
    let minute = minute_of_week % 60;
    format!("{day}:{hour:02}:{minute:02}")
}

/// The `ddd:hh24:mi-ddd:hh24:mi` window that starts `start` minutes into the week and
/// covers `span` minutes, wrapping inside the week.
fn window(start: u32, span: u32) -> String {
    format!(
        "{}-{}",
        instant(start),
        instant((start + span) % MINUTES_PER_WEEK)
    )
}

/// The sentence this service states for a window shorter than the documented minimum.
fn short_window_sentence(rejected: &str) -> String {
    format!(
        "Invalid Input - '{rejected}'. PreferredMaintenanceWindow must be a minimum \
         {MIN_SPAN_MINUTES}-minute window."
    )
}

/// Assert a refusal is HTTP 400 `ValidationException` and return its `message`.
fn refusal_message(case: &str, status: u16, body: &Value) -> String {
    assert_eq!(
        status, 400,
        "case {case:?}: a refused value is HTTP 400, got {status} with {body}"
    );
    assert_eq!(
        error_code(body),
        "ValidationException",
        "case {case:?}: expected a ValidationException, got {body}"
    );
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the refusal must carry `message`, got {body}"))
        .to_string()
}

/// Create one cluster, asserting it succeeded, and return its `cluster` object.
async fn create_ok(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let (status, response) = call(router, "POST", "/cluster", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"].clone()
}

/// Read one cluster back, asserting it succeeded, and return its `cluster` object.
async fn get_cluster(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let path = format!("/cluster/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCluster must answer 200, got {status} with {response}"
    );
    response["cluster"].clone()
}

/// Wait out the clock-owed transition of `cluster_arn` and return it once `ACTIVE`,
/// polling for that status rather than for a span of time.
async fn wait_until_active(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    for _ in 0..600 {
        let cluster = get_cluster(router, case, cluster_arn).await;
        if cluster["status"].as_str() == Some("ACTIVE") {
            return cluster;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("case {case:?}: the cluster never reached ACTIVE");
}

/// Every `clusterName` this emulator currently holds.
async fn cluster_names(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, response) = call(router, "GET", "/clusters", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListClusters must answer 200, got {status} with {response}"
    );
    response["clusters"]
        .as_array()
        .map(|clusters| {
            clusters
                .iter()
                .filter_map(|cluster| cluster["clusterName"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_maintenance_window_at_or_above_the_minimum_span_is_accepted_and_round_trips() {
    // (start of the window in minutes from the start of the week, its span): the bound
    // itself, one minute past it, a span crossing midnight into the next day, one
    // crossing the week boundary, and the long spans up to the widest window a week
    // holds.
    let accepted: &[(u32, u32)] = &[
        (MON_0400, MIN_SPAN_MINUTES),
        (MON_0400, MIN_SPAN_MINUTES + 1),
        (FRI_2345, MIN_SPAN_MINUTES),
        (SUN_2350, MIN_SPAN_MINUTES),
        (0, 90),
        (5 * 60, 24 * 60),
        (MON_0400, MINUTES_PER_WEEK - MIN_SPAN_MINUTES),
    ];

    let router = emulator();
    for (index, (start, span)) in accepted.iter().enumerate() {
        let requested = window(*start, *span);
        let case = format!("CreateCluster preferredMaintenanceWindow {requested:?} ({span} min)");
        let mut body = minimal_create(&format!("span{index}"));
        body["preferredMaintenanceWindow"] = json!(requested);
        let created = create_ok(&router, &case, body).await;
        assert_eq!(
            created["preferredMaintenanceWindow"].as_str(),
            Some(requested.as_str()),
            "case {case:?}: expected the requested window echoed, got {created}"
        );

        let cluster_arn = created["clusterArn"]
            .as_str()
            .expect("clusterArn")
            .to_string();
        let read = get_cluster(&router, &case, &cluster_arn).await;
        assert_eq!(
            read["preferredMaintenanceWindow"].as_str(),
            Some(requested.as_str()),
            "case {case:?}: the stored window must be the requested one, got {read}"
        );
    }
}

#[tokio::test]
async fn an_update_may_set_any_window_covering_the_minimum_span() {
    // The same acceptance on the other operation that takes the member, including a
    // window whose end lies earlier in the week than its start.
    let router = emulator();
    let cluster = create_ok(&router, "update span", minimal_create("updatespan")).await;
    let cluster_arn = cluster["clusterArn"]
        .as_str()
        .expect("clusterArn")
        .to_string();
    wait_until_active(&router, "update span", &cluster_arn).await;
    let path = format!("/cluster/{}", label(&cluster_arn));

    let requested = window(SUN_2350, MIN_SPAN_MINUTES);
    let case = format!("UpdateCluster preferredMaintenanceWindow {requested:?}");
    let (status, response) = call(
        &router,
        "PUT",
        &path,
        Some(json!({"preferredMaintenanceWindow": requested})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateCluster must answer 200, got {status} with {response}"
    );
    assert_eq!(
        response["cluster"]["preferredMaintenanceWindow"].as_str(),
        Some(requested.as_str()),
        "case {case:?}: expected the requested window echoed, got {response}"
    );
    let read = get_cluster(&router, &case, &cluster_arn).await;
    assert_eq!(
        read["preferredMaintenanceWindow"].as_str(),
        Some(requested.as_str()),
        "case {case:?}: the stored window must be the requested one, got {read}"
    );
}

#[tokio::test]
async fn a_maintenance_window_shorter_than_the_minimum_span_is_refused_by_both_writers() {
    // (start, span): no span at all, a one-minute span, a ten-minute span, one minute
    // short of the bound, and short spans whose ends cross a day and the week boundary —
    // so the refusal is about the SPAN and not about where the window sits.
    let refused: &[(u32, u32)] = &[
        (MON_0400, 0),
        (MON_0400, 1),
        (MON_0400, 10),
        (MON_0400, MIN_SPAN_MINUTES - 1),
        (FRI_2345, MIN_SPAN_MINUTES - 1),
        (SUN_2350, MIN_SPAN_MINUTES - 1),
        (0, 0),
    ];

    let router = emulator();
    // One cluster the updates are aimed at, so a refused update can be shown to leave
    // the stored window untouched.
    let mut body = minimal_create("shortwindow");
    let settled = window(MON_0400, MIN_SPAN_MINUTES);
    body["preferredMaintenanceWindow"] = json!(settled);
    let cluster = create_ok(&router, "short window", body).await;
    let cluster_arn = cluster["clusterArn"]
        .as_str()
        .expect("clusterArn")
        .to_string();
    let path = format!("/cluster/{}", label(&cluster_arn));

    for (index, (start, span)) in refused.iter().enumerate() {
        let requested = window(*start, *span);
        let create_case =
            format!("CreateCluster preferredMaintenanceWindow {requested:?} ({span} min)");
        let mut body = minimal_create(&format!("short{index}"));
        body["preferredMaintenanceWindow"] = json!(requested);
        let (status, response) = call(&router, "POST", "/cluster", Some(body)).await;
        let message = refusal_message(&create_case, status, &response);
        assert_eq!(
            message,
            short_window_sentence(&requested),
            "case {create_case:?}: expected the member's span rule, got {message:?}"
        );

        let update_case =
            format!("UpdateCluster preferredMaintenanceWindow {requested:?} ({span} min)");
        let (status, response) = call(
            &router,
            "PUT",
            &path,
            Some(json!({"preferredMaintenanceWindow": requested})),
        )
        .await;
        let message = refusal_message(&update_case, status, &response);
        assert_eq!(
            message,
            short_window_sentence(&requested),
            "case {update_case:?}: expected the member's span rule, got {message:?}"
        );
    }

    // Nothing a refused write asked for was stored: the update target still reports the
    // window it was created with, and no refused create left a cluster behind.
    let read = get_cluster(&router, "short window", &cluster_arn).await;
    assert_eq!(
        read["preferredMaintenanceWindow"].as_str(),
        Some(settled.as_str()),
        "case {:?}: a refused update must leave the stored window alone, got {read}",
        "short window"
    );
    let names = cluster_names(&router, "short window").await;
    assert_eq!(
        names,
        vec!["shortwindow".to_string()],
        "case {:?}: a refused create must mint no cluster, got {names:?}",
        "short window"
    );
}
