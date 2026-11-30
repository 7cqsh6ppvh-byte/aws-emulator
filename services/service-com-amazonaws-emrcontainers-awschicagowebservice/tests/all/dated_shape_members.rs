// SPDX-License-Identifier: CC0-1.0

//! The shapes whose wire schema this crate declares by hand, against the model that
//! declares them.
//!
//! Every call here goes through the production path: the service is mounted in the real
//! `MultiServiceRouter` by the harness this crate's core suite owns
//! ([`crate::virtual_cluster_job_run_loop`]) and driven with restJson1 HTTP requests, so
//! routing, deserialization, the handler and serialization all run exactly as they do for
//! an AWS SDK client.
//!
//! `JobRun`, `JobTemplate`, `Endpoint`, `SecurityConfiguration` and `VirtualCluster` carry
//! a `@timestampFormat("date-time")` member, so their schema and codec are written out by
//! hand in `src/ops/types/dated_shared_types.rs` rather than derived (see that module for
//! why). A hand-written declaration can fall behind the model, so the rules under test
//! are:
//!
//! 1. Every member name a read reports for one of those five shapes is a member the MODEL
//!    declares for it — the declared set read off this crate's model file at test time
//!    rather than copied here, so a declaration that keeps a member the model dropped, or
//!    spells one differently, fails here. The one exception is the member a RECORDED AWS
//!    response carries that the on-disk model does not declare
//!    ([`RECORDED_EXTRA_MEMBERS`]), which a read reports beside the modelled ones.
//! 2. A virtual cluster reports `stateDetails` — "the details about the current state of
//!    the virtual cluster" — describing the state it is in: one wording per state, the
//!    same for every cluster in that state and stable across the read paths and repeated
//!    reads, inside the `String256` the member targets. None of the states this service
//!    moves a cluster through is reached for a failure, so no read reports a
//!    `failureReason` beside it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use service_com_amazonaws_emrcontainers_awschicagowebservice::state;

use crate::managed_endpoint_listing::{create_endpoint, describe_endpoint, endpoint_body};
use crate::virtual_cluster_job_run_loop::{
    field, runnable_body, spark_submit_driver, text, Answer, Emr,
};

/// The model this crate's wire shapes are declared from.
const MODEL: &str = "smithy-model/com-amazonaws-emrcontainers-awschicagowebservice.json";

/// The namespace every shape of this service sits in.
const NAMESPACE: &str = "com.amazonaws.emrcontainers";

/// The `shapes` object of this crate's model, keyed by shape id.
fn model_shapes() -> Map<String, Value> {
    let path = format!("{}/{MODEL}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("the model file {path} reads back: {error}"));
    let parsed: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("the model file {path} parses: {error}"));
    parsed["shapes"]
        .as_object()
        .unwrap_or_else(|| panic!("the model file {path} declares shapes"))
        .clone()
}

/// The member names the model declares for one shape of this service.
///
/// These are the names that reach the wire: a member renamed on the wire carries
/// `smithy.api#jsonName`, and none of these shapes' members does — which this asserts
/// rather than assumes, because a renamed member would make the comparison in RULE 1 read
/// the wrong name.
fn declared_members(shapes: &Map<String, Value>, local: &str) -> BTreeSet<String> {
    let shape_id = format!("{NAMESPACE}#{local}");
    let members = shapes[&shape_id]["members"]
        .as_object()
        .unwrap_or_else(|| panic!("{shape_id}: the model declares this shape's members"))
        .clone();
    for (name, member) in &members {
        assert!(
            member["traits"].get("smithy.api#jsonName").is_none(),
            "{shape_id}${name} carries a jsonName, so its wire name is not its member name"
        );
    }
    members.keys().cloned().collect()
}

/// The members a recorded AWS response carries for one of these shapes that the on-disk
/// model does not declare, so a read reports them beside the modelled ones.
///
/// One entry: `CreateSecurityConfiguration`'s input accepts a `containerProvider` and the
/// recorded `DescribeSecurityConfiguration` response echoes back the one the create
/// carried, while `SecurityConfiguration` declares no such member — the model's silence is
/// a stale model (see the resolved report
/// `20261023T081615Z-emr-containers-describe-list-responses-omit-createdby-and.md`).
const RECORDED_EXTRA_MEMBERS: &[(&str, &str)] = &[("SecurityConfiguration", "containerProvider")];

/// The member names one reported shape carries.
fn reported_members(reported: &Value, case: &str) -> BTreeSet<String> {
    reported
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: the reported shape is not an object: {reported}"))
        .keys()
        .cloned()
        .collect()
}

/// `POST /jobtemplates` — `CreateJobTemplate`.
async fn create_template(emr: &Emr, body: Value) -> Answer {
    emr.send("POST", "/jobtemplates", Some(body)).await
}

/// `POST /securityconfigurations` — `CreateSecurityConfiguration`.
async fn create_configuration(emr: &Emr, body: Value) -> Answer {
    emr.send("POST", "/securityconfigurations", Some(body)).await
}

/// The element of a listing that reports `id`, which is the same stored record the
/// matching describe answers from.
fn element_with_id(body: &Value, collection: &str, id: &str, case: &str) -> Value {
    field(body, collection, case)
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: {collection} is not a list: {body}"))
        .iter()
        .find(|candidate| text(candidate, "/id", case) == id)
        .unwrap_or_else(|| panic!("case {case:?}: {collection} does not report {id}: {body}"))
        .clone()
}

/// RULE 1: every member a read reports for a hand-declared shape is one the model declares
/// for that shape.
///
/// The fixtures carry as many optional members as a create accepts, so the reported sets
/// are the widest this service produces, and every shape is read on BOTH paths that report
/// it — the single-resource describe and the listing element — because the two render the
/// same shape through the same hand-written codec.
#[tokio::test]
async fn every_reported_member_of_a_hand_declared_shape_is_one_the_model_declares() {
    let emr = Emr::new();
    let shapes = model_shapes();

    // A virtual cluster carrying every member `CreateVirtualCluster` accepts.
    let created_cluster = emr
        .send(
            "POST",
            "/virtualclusters",
            Some(json!({
                "name": "dated-shapes",
                "clientToken": "dated-shapes-tok",
                "containerProvider": {
                    "id": "eks-dated",
                    "type": "EKS",
                    "info": {"eksInfo": {"namespace": "emr-dated", "nodeLabel": "ondemand"}},
                },
                "sessionEnabled": true,
                "schedulerConfiguration": {"maxConcurrentJobRuns": 4, "maxInQueueJobRuns": 8},
                "tags": {"env": "test"},
            })),
        )
        .await;
    let cluster = text(created_cluster.ok("the created cluster"), "/id", "cluster");

    // A job run of that cluster, a job template, a security configuration and a managed
    // endpoint: one resource per hand-declared shape.
    let created_run = emr
        .start_job(
            &cluster,
            runnable_body("dated-run-tok", spark_submit_driver()),
        )
        .await;
    let run = text(created_run.ok("the started run"), "/id", "run");

    let created_template = create_template(
        &emr,
        json!({
            "name": "dated-tpl",
            "clientToken": "dated-tpl-tok",
            "jobTemplateData": {
                "executionRoleArn": "arn:aws:iam::000000000000:role/EMRJobRole",
                "releaseLabel": "emr-6.10.0-latest",
                "jobDriver": {"sparkSubmitJobDriver": {"entryPoint": "s3://bucket/main.py"}},
            },
            "tags": {"team": "data"},
        }),
    )
    .await;
    let template = text(created_template.ok("the created template"), "/id", "template");

    let created_configuration = create_configuration(
        &emr,
        json!({
            "name": "dated-sc",
            "clientToken": "dated-sc-tok",
            "containerProvider": {"id": "eks-dated", "type": "EKS"},
            "securityConfigurationData": {},
            "tags": {"env": "test"},
        }),
    )
    .await;
    let configuration = text(
        created_configuration.ok("the created configuration"),
        "/id",
        "configuration",
    );

    let created_endpoint = create_endpoint(
        &emr,
        &cluster,
        endpoint_body("dated-ep", "dated-ep-tok", "JUPYTER_ENTERPRISE_GATEWAY"),
    )
    .await;
    let endpoint = text(created_endpoint.ok("the created endpoint"), "/id", "endpoint");

    // Every path that reports one of the five shapes: the describe and the listing element.
    let described_cluster = emr.describe_cluster(&cluster).await;
    let listed_clusters = emr.send("GET", "/virtualclusters", None).await;
    let described_run = emr.describe_job(&cluster, &run).await;
    let listed_runs = emr
        .send("GET", &format!("/virtualclusters/{cluster}/jobruns"), None)
        .await;
    let described_template = emr
        .send("GET", &format!("/jobtemplates/{template}"), None)
        .await;
    let listed_templates = emr.send("GET", "/jobtemplates", None).await;
    let described_configuration = emr
        .send(
            "GET",
            &format!("/securityconfigurations/{configuration}"),
            None,
        )
        .await;
    let listed_configurations = emr.send("GET", "/securityconfigurations", None).await;
    let described_endpoint = describe_endpoint(&emr, &cluster, &endpoint).await;
    let listed_endpoints = emr
        .send("GET", &format!("/virtualclusters/{cluster}/endpoints"), None)
        .await;

    let rows: [(&str, &str, Value); 10] = [
        (
            "VirtualCluster on the describe path",
            "VirtualCluster",
            field(
                described_cluster.ok("the described cluster"),
                "/virtualCluster",
                "cluster",
            )
            .clone(),
        ),
        (
            "VirtualCluster on the list path",
            "VirtualCluster",
            element_with_id(
                listed_clusters.ok("the listed clusters"),
                "/virtualClusters",
                &cluster,
                "cluster",
            ),
        ),
        (
            "JobRun on the describe path",
            "JobRun",
            field(described_run.ok("the described run"), "/jobRun", "run").clone(),
        ),
        (
            "JobRun on the list path",
            "JobRun",
            element_with_id(listed_runs.ok("the listed runs"), "/jobRuns", &run, "run"),
        ),
        (
            "JobTemplate on the describe path",
            "JobTemplate",
            field(
                described_template.ok("the described template"),
                "/jobTemplate",
                "template",
            )
            .clone(),
        ),
        (
            "JobTemplate on the list path",
            "JobTemplate",
            element_with_id(
                listed_templates.ok("the listed templates"),
                "/templates",
                &template,
                "template",
            ),
        ),
        (
            "SecurityConfiguration on the describe path",
            "SecurityConfiguration",
            field(
                described_configuration.ok("the described configuration"),
                "/securityConfiguration",
                "configuration",
            )
            .clone(),
        ),
        (
            "SecurityConfiguration on the list path",
            "SecurityConfiguration",
            element_with_id(
                listed_configurations.ok("the listed configurations"),
                "/securityConfigurations",
                &configuration,
                "configuration",
            ),
        ),
        (
            "Endpoint on the describe path",
            "Endpoint",
            field(
                described_endpoint.ok("the described endpoint"),
                "/endpoint",
                "endpoint",
            )
            .clone(),
        ),
        (
            "Endpoint on the list path",
            "Endpoint",
            element_with_id(
                listed_endpoints.ok("the listed endpoints"),
                "/endpoints",
                &endpoint,
                "endpoint",
            ),
        ),
    ];

    for (case, local, reported) in &rows {
        let mut allowed = declared_members(&shapes, local);
        allowed.extend(
            RECORDED_EXTRA_MEMBERS
                .iter()
                .filter(|(shape, _)| shape == local)
                .map(|(_, member)| (*member).to_string()),
        );
        let names = reported_members(reported, case);
        let undeclared: Vec<&String> = names.difference(&allowed).collect();
        assert!(
            undeclared.is_empty(),
            "case {case:?}: the read reported {undeclared:?}, which neither the model nor the \
             recordings give {local}: {reported}"
        );
        // Not a vacuous subset: every one of these shapes declares `id`, `arn` and
        // `createdAt`, and this service fills all three on every path.
        for member in ["id", "arn", "createdAt"] {
            assert!(
                names.contains(member),
                "case {case:?}: the read reported no {member}: {reported}"
            );
        }
    }
}

/// Poll `DescribeVirtualCluster` until the cluster reports `state`, and answer the record
/// it reported.
///
/// A teardown is a transition the clock owes, so this waits for the CONDITION rather than
/// for a time: the deadline is the span the service owes the transition plus generous
/// margin for a loaded machine.
async fn poll_until_state(emr: &Emr, cluster: &str, state_wanted: &str, case: &str) -> Value {
    let deadline = Instant::now() + state::TRANSITION_SPAN + Duration::from_secs(20);
    loop {
        let answer = emr.describe_cluster(cluster).await;
        let record = field(answer.ok(case), "/virtualCluster", case).clone();
        let reported = text(&record, "/state", case);
        if reported == state_wanted {
            return record;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster never reached {state_wanted:?}: it still reports \
             {reported:?}"
        );
        // Awaited rather than blocking the runtime this test drives the service on.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The `stateDetails` a record reports, and the `failureReason` it must not.
fn state_detail_of(record: &Value, case: &str) -> String {
    assert_eq!(
        record.get("failureReason"),
        None,
        "case {case:?}: a state this service does not reach for a failure reported a \
         failureReason: {record}"
    );
    let detail = text(record, "/stateDetails", case);
    // `VirtualCluster$stateDetails` targets `String256`: length 1..256, pattern `\S`
    // (smithy_query: shape `VirtualCluster`).
    assert!(
        (1..=256).contains(&detail.chars().count()) && detail.chars().any(|c| !c.is_whitespace()),
        "case {case:?}: stateDetails {detail:?} is not a String256 (len 1..256, pattern \\S)"
    );
    detail
}

/// RULE 2: a cluster's `stateDetails` describes the state it is in, and no state this
/// service moves a cluster through reports a `failureReason`.
///
/// Two clusters are driven through every state this service moves a cluster into —
/// `RUNNING` on the create, `TERMINATING` on the delete, `TERMINATED` once the clock has
/// made the teardown due — so the detail is asserted to depend on the STATE and on nothing
/// else: one wording per state, the same for both clusters, the same on the describe and
/// the list path, and unchanged by reading it again.
#[tokio::test]
async fn a_cluster_reports_the_state_detail_of_the_state_it_is_in() {
    let emr = Emr::new();
    // The rows differ in what the cluster carries, which the detail must not depend on.
    let bodies = [
        (
            "a cluster with only the required members",
            json!({
                "name": "detail-plain",
                "clientToken": "detail-plain-tok",
                "containerProvider": {"id": "eks-detail", "type": "EKS"},
            }),
        ),
        (
            "a cluster with every optional member",
            json!({
                "name": "detail-full",
                "clientToken": "detail-full-tok",
                "containerProvider": {
                    "id": "eks-detail",
                    "type": "EKS",
                    "info": {"eksInfo": {"namespace": "emr-detail"}},
                },
                "sessionEnabled": true,
                "schedulerConfiguration": {"maxConcurrentJobRuns": 2},
                "tags": {"env": "test"},
            }),
        ),
    ];

    let mut running = Vec::new();
    let mut terminating = Vec::new();
    let mut terminated = Vec::new();
    for (label, body) in &bodies {
        let created = emr.send("POST", "/virtualclusters", Some(body.clone())).await;
        let id = text(created.ok(label), "/id", label);

        // The state a create leaves the cluster in, read on both paths.
        let case = format!("{label}, RUNNING");
        let described = field(
            emr.describe_cluster(&id).await.ok(&case),
            "/virtualCluster",
            &case,
        )
        .clone();
        assert_eq!(
            text(&described, "/state", &case),
            state::CLUSTER_RUNNING,
            "case {case:?}: a created cluster is not RUNNING: {described}"
        );
        let listed = element_with_id(
            emr.send("GET", "/virtualclusters", None).await.ok(&case),
            "/virtualClusters",
            &id,
            &case,
        );
        assert_eq!(
            state_detail_of(&listed, &case),
            state_detail_of(&described, &case),
            "case {case:?}: the listing and the describe report different details for one \
             stored cluster"
        );
        // Reading it again answers the same detail: it comes out of the record's state, not
        // out of the read.
        let again = field(
            emr.describe_cluster(&id).await.ok(&case),
            "/virtualCluster",
            &case,
        )
        .clone();
        assert_eq!(
            state_detail_of(&again, &case),
            state_detail_of(&described, &case),
            "case {case:?}: two reads reported two different details"
        );
        running.push(state_detail_of(&described, &case));

        // The state the delete leaves it in, while the teardown is in flight.
        let case = format!("{label}, TERMINATING");
        let deleted = emr.delete_cluster(&id).await;
        deleted.ok(&case);
        let described = field(
            emr.describe_cluster(&id).await.ok(&case),
            "/virtualCluster",
            &case,
        )
        .clone();
        assert_eq!(
            text(&described, "/state", &case),
            state::CLUSTER_TERMINATING,
            "case {case:?}: a deleted cluster is not TERMINATING: {described}"
        );
        terminating.push(state_detail_of(&described, &case));

        // The state the clock leaves it in.
        let case = format!("{label}, TERMINATED");
        let settled = poll_until_state(&emr, &id, state::CLUSTER_TERMINATED, &case).await;
        terminated.push(state_detail_of(&settled, &case));
    }

    // One wording per state: the same for both clusters, and different between states, so
    // the detail describes the state the cluster is reported in rather than a constant or
    // the cluster itself.
    for (state_name, details) in [
        (state::CLUSTER_RUNNING, &running),
        (state::CLUSTER_TERMINATING, &terminating),
        (state::CLUSTER_TERMINATED, &terminated),
    ] {
        let distinct: BTreeSet<&String> = details.iter().collect();
        assert_eq!(
            distinct.len(),
            1,
            "state {state_name}: two clusters in one state reported different details: \
             {details:?}"
        );
    }
    let per_state: BTreeSet<&String> = [&running[0], &terminating[0], &terminated[0]]
        .into_iter()
        .collect();
    assert_eq!(
        per_state.len(),
        3,
        "each state must have its own detail, got {per_state:?}"
    );
}
