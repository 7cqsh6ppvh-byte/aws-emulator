// SPDX-License-Identifier: CC0-1.0

//! Every read of a cluster materialises the transition the clock already owed it.
//!
//! The rule these suites assert: **an operation that only REPORTS a cluster completes,
//! on every record it looks at, the status transition that record has been owed since
//! the call that started it answered** — the settled status is owed whether or not
//! anybody looked — **so which reporting call a client happens to make never decides
//! what status the next call it makes meets.** The acting operations are the ones that
//! keep the transient status for a short span (one change at a time, so two overlapping
//! changes have a decided outcome); a report is not an action, so it leaves the record
//! settled.
//!
//! The rows span what the rule generalises over: which reporting operation looks
//! (`GetCluster`, `ListClusters`, `GetPendingMaintenanceAction`,
//! `ListPendingMaintenanceActions`), which transition is in flight when it looks (a
//! stop, a restart, a modification), and — for the listing of pending actions — whether
//! the record it looks at contributes an entry to the answer at all.
//!
//! Nothing in this service SCHEDULES a maintenance action, so the one row that needs a
//! cluster with something pending writes it onto that cluster's own record in the shared
//! engine, exactly the store the handlers read.
//!
//! Each suite in this crate carries its own request harness (see
//! `all/cluster_lifecycle.rs`): the helpers below are the local copy rather than a second
//! implementation of anything the service owns.

use serde_json::{json, Value};
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::ops::types::PendingMaintenanceActionDetails;
use service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::state;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;
use std::time::Duration;

/// The region every suite here signs with.
const REGION: &str = "us-west-2";

/// The sentence the service answers a delete it will not act on with. Its only variable
/// part is the status the cluster is stored in.
fn not_deletable(status: &str) -> String {
    format!("Can't delete the cluster because it is in {status} state.")
}

/// A SigV4 `Authorization` header for this service in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/docdb-elastic/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One emulator: the shared engine plus a router carrying only this service. The engine
/// is handed back too, because the suites read the stored record the handlers write.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// Percent-encode one `@httpLabel` value, the way an AWS SDK does: a label is a single
/// path segment and an ARN carries both `:` and `/`, so neither may survive raw.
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

/// Create one cluster and return its `clusterArn`, without waiting for it to settle.
async fn create_cluster(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let body = json!({
        "clusterName": name,
        "authType": "PLAIN_TEXT",
        "adminUserName": "admin",
        "adminUserPassword": "Secret123!",
        "shardCapacity": 2,
        "shardCount": 2,
    });
    let (status, response) = call(router, "POST", "/cluster", Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {response}"))
        .to_string()
}

/// `GET /cluster/{clusterArn}` — the stored cluster, asserted readable.
async fn get_cluster(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let path = format!("/cluster/{}", label(cluster_arn));
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCluster must answer 200, got {status} with {response}"
    );
    response["cluster"].clone()
}

/// Poll `GetCluster` until the cluster reports `wanted`.
///
/// The deadline is deliberately generous (a minute of 50 ms looks): the wait is for the
/// CONDITION, so a loaded host cannot exhaust it.
async fn wait_for_status(router: &MultiServiceRouter, case: &str, cluster_arn: &str, wanted: &str) {
    for _ in 0..1200 {
        let cluster = get_cluster(router, case, cluster_arn).await;
        if cluster["status"].as_str() == Some(wanted) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("case {case:?}: the cluster never reported {wanted}");
}

/// Create one cluster and return its ARN once it has settled to the available status.
async fn create_active_cluster(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let cluster_arn = create_cluster(router, case, name).await;
    wait_for_status(router, case, &cluster_arn, "ACTIVE").await;
    cluster_arn
}

/// The status, and whether a change is still in flight, of one cluster AS STORED — the
/// record every handler reads, rather than the projection one of them answered with.
fn stored(engine: &engine::InMemoryEngine, case: &str, cluster_arn: &str) -> (String, bool) {
    let store = state::service_state(engine).expect("this service's store in the shared engine");
    let guard = store.lock();
    let record = guard
        .clusters
        .get(cluster_arn)
        .unwrap_or_else(|| panic!("case {case:?}: the cluster {cluster_arn} must be in the store"));
    (
        record.status.clone(),
        record.change_in_flight_until.is_some(),
    )
}

/// Write one scheduled maintenance action onto a cluster's own record: the real service
/// is what schedules one, so the store is where a pending action comes from.
fn schedule(engine: &engine::InMemoryEngine, case: &str, cluster_arn: &str, action: &str) {
    let store = state::service_state(engine).expect("this service's store in the shared engine");
    let mut guard = store.lock();
    let record = guard
        .clusters
        .get_mut(cluster_arn)
        .unwrap_or_else(|| panic!("case {case:?}: the cluster {cluster_arn} must be in the store"));
    record.pending_maintenance_actions = vec![PendingMaintenanceActionDetails {
        action: action.to_string(),
        ..PendingMaintenanceActionDetails::default()
    }];
}

/// One reporting operation of this service that looks at a cluster record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    GetCluster,
    ListClusters,
    GetPendingMaintenanceAction,
    ListPendingMaintenanceActions,
}

/// Every reporting operation whose answer is computed from a cluster record. Source: the
/// cluster-addressed reads this service binds (`smithy_query(query="digest")` lists
/// `GetCluster`, `ListClusters`, `GetPendingMaintenanceAction` and
/// `ListPendingMaintenanceActions` among them).
const REPORTS: &[Report] = &[
    Report::GetCluster,
    Report::ListClusters,
    Report::GetPendingMaintenanceAction,
    Report::ListPendingMaintenanceActions,
];

/// Make one reporting call about `cluster_arn`, asserting it answered 200.
async fn report(router: &MultiServiceRouter, case: &str, which: Report, cluster_arn: &str) {
    let path = match which {
        Report::GetCluster => format!("/cluster/{}", label(cluster_arn)),
        Report::ListClusters => "/clusters".to_string(),
        Report::GetPendingMaintenanceAction => {
            format!("/pending-action/{}", label(cluster_arn))
        }
        Report::ListPendingMaintenanceActions => "/pending-actions".to_string(),
    };
    let (status, response) = call(router, "GET", &path, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {which:?} must answer 200, got {status} with {response}"
    );
}

/// One transition a cluster can be carrying when a report looks at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transition {
    /// `StopCluster`: `STOPPING`, owed `STOPPED`.
    Stop,
    /// `StartCluster`: `STARTING`, owed `ACTIVE`.
    Start,
    /// `UpdateCluster`: `UPDATING`, owed `ACTIVE`.
    Update,
}

impl Transition {
    /// The settled status the clock owes a cluster carrying this transition.
    fn settled(self) -> &'static str {
        match self {
            Transition::Stop => "STOPPED",
            Transition::Start | Transition::Update => "ACTIVE",
        }
    }

    /// The transient status the call that starts this transition reports.
    fn transient(self) -> &'static str {
        match self {
            Transition::Stop => "STOPPING",
            Transition::Start => "STARTING",
            Transition::Update => "UPDATING",
        }
    }
}

/// Bring one cluster to the point where `transition` can be started, start it, and
/// assert the starting call reported the transient status.
async fn begin(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    transition: Transition,
) -> String {
    let cluster_arn = create_active_cluster(router, case, name).await;
    if transition == Transition::Start {
        // A start acts only from the stopped status, so the cluster has to be stopped —
        // and settled stopped — before the restart under test can begin.
        let path = format!("/cluster/{}/stop", label(&cluster_arn));
        let (status, response) = call(router, "POST", &path, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the setup stop must be accepted, got {status} with {response}"
        );
        wait_for_status(router, case, &cluster_arn, "STOPPED").await;
    }
    let (method, path, body) = match transition {
        Transition::Stop => (
            "POST",
            format!("/cluster/{}/stop", label(&cluster_arn)),
            None,
        ),
        Transition::Start => (
            "POST",
            format!("/cluster/{}/start", label(&cluster_arn)),
            None,
        ),
        Transition::Update => (
            "PUT",
            format!("/cluster/{}", label(&cluster_arn)),
            Some(json!({"shardCount": 3})),
        ),
    };
    let (status, response) = call(router, method, &path, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the {transition:?} that starts the transition must answer 200, got \
         {status} with {response}"
    );
    assert_eq!(
        response["cluster"]["status"].as_str(),
        Some(transition.transient()),
        "case {case:?}: the acting call reports the transition in flight, got {response}"
    );
    cluster_arn
}

#[tokio::test]
async fn every_reporting_read_leaves_the_cluster_in_the_status_the_clock_owed_it() {
    // reports x transitions: after ONE report of the cluster, the record every later
    // caller reads carries the settled status and no change in flight — whichever
    // reporting operation looked, and whichever transition it looked at.
    let (router, engine) = emulator();
    for (index, which) in REPORTS.iter().enumerate() {
        for (offset, transition) in [Transition::Stop, Transition::Start, Transition::Update]
            .into_iter()
            .enumerate()
        {
            let case = format!("{which:?} looking at a cluster carrying a {transition:?}");
            let name = format!("settle{index}{offset}");
            let cluster_arn = begin(&router, &case, &name, transition).await;

            report(&router, &case, *which, &cluster_arn).await;

            let (status, in_flight) = stored(&engine, &case, &cluster_arn);
            assert_eq!(
                status,
                transition.settled(),
                "case {case:?}: expected the report to leave the stored cluster in {}, got \
                 {status:?}",
                transition.settled()
            );
            assert!(
                !in_flight,
                "case {case:?}: expected the report to leave no change in flight, but the \
                 stored cluster still carries one in {status:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_next_lifecycle_call_is_accepted_whichever_read_looked() {
    // The same table over the wire: the lifecycle call that follows the report is one
    // only the SETTLED status admits, so it is accepted whichever report intervened. The
    // follow-up per transition: a stopped cluster is started, a cluster back in its
    // available status is stopped (a restart) or modified again (a modification).
    let (router, _engine) = emulator();
    for (index, which) in REPORTS.iter().enumerate() {
        for (offset, transition) in [Transition::Stop, Transition::Start, Transition::Update]
            .into_iter()
            .enumerate()
        {
            let case = format!("{which:?} before the call that follows a {transition:?}");
            let name = format!("follow{index}{offset}");
            let cluster_arn = begin(&router, &case, &name, transition).await;

            report(&router, &case, *which, &cluster_arn).await;

            let (method, path, body, expected) = match transition {
                Transition::Stop => (
                    "POST",
                    format!("/cluster/{}/start", label(&cluster_arn)),
                    None,
                    "STARTING",
                ),
                Transition::Start => (
                    "POST",
                    format!("/cluster/{}/stop", label(&cluster_arn)),
                    None,
                    "STOPPING",
                ),
                Transition::Update => (
                    "PUT",
                    format!("/cluster/{}", label(&cluster_arn)),
                    Some(json!({"shardCapacity": 4})),
                    "UPDATING",
                ),
            };
            let (status, response) = call(&router, method, &path, body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the call after the report must be accepted, got {status} with \
                 {response}"
            );
            assert_eq!(
                response["cluster"]["status"].as_str(),
                Some(expected),
                "case {case:?}: the accepted call reports its own transition in flight, got \
                 {response}"
            );
        }
    }
}

#[tokio::test]
async fn a_refusal_after_a_read_names_the_settled_status() {
    // A delete is refused for a stopped cluster, and the refusal states the status the
    // cluster is stored in: after a report, that is the settled status the clock owed it
    // and never the transient one the stop reported. The rows differ in which report
    // looked.
    let (router, _engine) = emulator();
    for (index, which) in REPORTS.iter().enumerate() {
        let case = format!("{which:?} between the stop and the delete");
        let name = format!("refusal{index}");
        let cluster_arn = begin(&router, &case, &name, Transition::Stop).await;

        report(&router, &case, *which, &cluster_arn).await;

        let path = format!("/cluster/{}", label(&cluster_arn));
        let (status, refused) = call(&router, "DELETE", &path, None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: deleting a stopped cluster must answer HTTP 400, got {status} with \
             {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {refused}"
        );
        assert_eq!(
            refused["message"].as_str(),
            Some(not_deletable("STOPPED").as_str()),
            "case {case:?}: the refusal must name the status the clock owed the cluster, got \
             {refused}"
        );
    }
}

#[tokio::test]
async fn the_pending_action_listing_settles_every_cluster_it_looks_at() {
    // The listing reports only the resources with something pending, so the rows differ
    // along whether the record it looks at contributes an entry: one cluster carries a
    // scheduled action, the other carries none and is skipped. Both are looked at, so
    // both are left settled by the one listing call.
    let (router, engine) = emulator();
    let case = "a cluster with a scheduled action, listed";
    let with_action = create_active_cluster(&router, case, "listsettlewith").await;
    // Source for the action name: `ApplyPendingMaintenanceActionInput$applyAction` doc —
    // "Valid actions are: ENGINE_UPDATE ENGINE_UPGRADE SECURITY_UPDATE OS_UPDATE
    // MASTER_USER_PASSWORD_UPDATE".
    schedule(&engine, case, &with_action, "OS_UPDATE");
    let without_action = create_active_cluster(&router, case, "listsettlewithout").await;

    for cluster_arn in [&with_action, &without_action] {
        let path = format!("/cluster/{}/stop", label(cluster_arn));
        let (status, response) = call(&router, "POST", &path, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the setup stop of {cluster_arn} must be accepted, got {status} with \
             {response}"
        );
    }

    let (status, listed) = call(&router, "GET", "/pending-actions", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListPendingMaintenanceActions must answer 200, got {status} with {listed}"
    );
    let reported: Vec<&str> = listed["resourcePendingMaintenanceActions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the required list member is missing: {listed}"))
        .iter()
        .filter_map(|view| view["resourceArn"].as_str())
        .collect();
    assert_eq!(
        reported,
        vec![with_action.as_str()],
        "case {case:?}: only the cluster with something scheduled is reported, got {reported:?}"
    );

    for (row, cluster_arn) in [
        ("the cluster the listing reported", &with_action),
        ("the cluster the listing skipped", &without_action),
    ] {
        let (status, in_flight) = stored(&engine, row, cluster_arn);
        assert_eq!(
            status, "STOPPED",
            "case {row:?}: the listing must leave the stored cluster in STOPPED, got {status:?}"
        );
        assert!(
            !in_flight,
            "case {row:?}: the listing must leave no change in flight, but the stored cluster \
             still carries one in {status:?}"
        );
    }
}
