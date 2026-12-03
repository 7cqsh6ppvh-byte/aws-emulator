// SPDX-License-Identifier: CC0-1.0

//! The CLUSTER a `StopTask` request may act in, driven end to end over the shared wire
//! harness in [`crate::ecs_wire`].
//!
//! The rule under test: **a `task` reference whose ARN carries a cluster other than the one
//! the request names names two scopes at once — so it names no task at all, and the call is
//! refused `InvalidParameterException` for the two identifiers disagreeing rather than
//! answered as a task that could not be found.** A task ARN of this service puts the cluster
//! that holds the task first in its resource path (`task/<cluster>/<id>`), so a request that
//! also names a `cluster` carries two scopes; a reference that carries no cluster of its own
//! (a bare task id, or the older cluster-less ARN form) carries one scope and resolves inside
//! the cluster the request names, which is where a task that is not there is reported as not
//! there.
//!
//! The docs the rule is read off:
//!
//! * `StopTask$task`: "The full Amazon Resource Name (ARN) of the task";
//!   `StopTask$cluster`: "The short name or full Amazon Resource Name (ARN) of the cluster
//!   that hosts the task to stop. If you do not specify a cluster, the default cluster is
//!   assumed."
//! * `StopTask` errors: `InvalidParameterException` (HTTP 400) — "The specified parameter
//!   isn't valid. Review the available parameters for the API request"
//!   (`smithy_query(query="operation",operation="StopTask")`).
//!
//! The sentences themselves are recorded behaviour, held as the constants below and shared
//! with the sibling suites that assert them of the other operations that resolve a `task`
//! reference inside a `cluster` ([`crate::resource_scoping_and_agent_plane`] for the
//! protection calls, [`crate::agent_plane`] for `ExecuteCommand`).
//!
//! The rows differ along what the rule generalises over: how the request names the cluster
//! (short name, cluster ARN, left out altogether), which cluster the task ARN carries, and
//! whether the reference carries a cluster at all. Every value asserted is read back through
//! the API, and the control rows prove the refusal is about the two scopes disagreeing and
//! not about the ARN form.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    answered, cluster_with_capacity, list, ok, refusal, register_definition, service, string,
    ACCOUNT, SIGNED_REGION,
};

/// The cluster each request below is made against.
const HERE: &str = "stopscopehere";

/// The cluster the foreign task really lives in.
const ELSEWHERE: &str = "stopscopethere";

/// `InvalidParameterException$message` for a `task` reference whose ARN names another cluster
/// than the request's `cluster`: the two identifiers one request carries disagree. Fixed
/// text, naming neither of the two.
const CLUSTER_IDENTIFIERS_MISMATCH: &str = "Invalid identifier: cluster identifiers mismatch";

/// `InvalidParameterException$message` for a reference that names ONE scope and resolves to
/// no task inside it.
const TASK_NOT_FOUND: &str = "The referenced task was not found";

/// Place one task in `cluster` and answer its ARN.
async fn run_task(router: &MultiServiceRouter, cluster: &str, family: &str, case: &str) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({ "cluster": cluster, "taskDefinition": family, "count": 1 }),
        case,
    )
    .await;
    string(&list(&body, "tasks", case)[0], "taskArn", case)
}

/// The bare id of a task ARN: everything after the last separator.
fn task_id(arn: &str) -> &str {
    arn.rsplit('/').next().expect("an ARN has a last segment")
}

#[tokio::test]
async fn stop_task_refuses_a_task_arn_of_another_cluster_for_the_scopes_it_names() {
    let router = service();
    let case = "setup";
    for cluster in [HERE, ELSEWHERE] {
        cluster_with_capacity(&router, cluster, case).await;
    }
    register_definition(&router, "stopscopefamily", case).await;
    let here = run_task(&router, HERE, "stopscopefamily", case).await;
    let elsewhere = run_task(&router, ELSEWHERE, "stopscopefamily", case).await;
    let here_cluster_arn = format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:cluster/{HERE}");

    // Each row: the `cluster` the request names (`None` leaves the member out, so "the
    // default cluster is assumed"), the `task` it names, and the sentence it earns.
    let rows: [(&str, Option<String>, String, &str); 6] = [
        (
            "the cluster by short name, a task ARN of another cluster",
            Some(HERE.to_string()),
            elsewhere.clone(),
            CLUSTER_IDENTIFIERS_MISMATCH,
        ),
        (
            "the cluster by ARN, a task ARN of another cluster",
            Some(here_cluster_arn.clone()),
            elsewhere.clone(),
            CLUSTER_IDENTIFIERS_MISMATCH,
        ),
        (
            "the other cluster, a task ARN of this one",
            Some(ELSEWHERE.to_string()),
            here.clone(),
            CLUSTER_IDENTIFIERS_MISMATCH,
        ),
        (
            "no cluster at all, a task ARN of a named cluster",
            None,
            here.clone(),
            CLUSTER_IDENTIFIERS_MISMATCH,
        ),
        (
            "the cluster by short name, the bare id of another cluster's task",
            Some(HERE.to_string()),
            task_id(&elsewhere).to_string(),
            TASK_NOT_FOUND,
        ),
        (
            "the cluster by short name, a cluster-less task ARN",
            Some(HERE.to_string()),
            format!(
                "arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{}",
                task_id(&elsewhere)
            ),
            TASK_NOT_FOUND,
        ),
    ];

    for (case, cluster, task, expected) in rows {
        let mut request = json!({ "task": task, "reason": "scoped" });
        if let Some(cluster) = &cluster {
            request["cluster"] = json!(cluster);
        }
        let (code, message) = refusal(&router, "StopTask", request, case).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            ("InvalidParameterException", expected),
            "case {case:?}: expected {expected:?}, got {code} with {message:?}"
        );
    }

    // A refused stop stops nothing: both tasks are still wanted running.
    for (cluster, task) in [(HERE, &here), (ELSEWHERE, &elsewhere)] {
        let case = format!("the task of {cluster} after every refusal");
        let described = ok(
            &router,
            "DescribeTasks",
            json!({ "cluster": cluster, "tasks": [task] }),
            case.as_str(),
        )
        .await;
        let tasks = list(&described, "tasks", case.as_str());
        assert_eq!(
            string(&tasks[0], "desiredStatus", case.as_str()),
            "RUNNING",
            "case {case:?}: a refused stop leaves the task alone, got {described}"
        );
    }

    // The CONTROL: the same ARN form, naming the cluster that really holds the task, is
    // answered — so the refusal is about the two scopes disagreeing and not about the shape
    // of the identifier.
    for (case, cluster, task) in [
        ("a task ARN of the cluster the request names", HERE, &here),
        (
            "a task ARN of the other cluster, named with that cluster",
            ELSEWHERE,
            &elsewhere,
        ),
    ] {
        let (status, body) = answered(
            &router,
            "StopTask",
            json!({ "cluster": cluster, "task": task, "reason": "scoped" }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the stop to be answered, got {status} with {body}"
        );
        assert_eq!(
            string(&body["task"], "desiredStatus", case),
            "STOPPED",
            "case {case:?}: the stop the call made is reported on the task, got {body}"
        );
    }
}
