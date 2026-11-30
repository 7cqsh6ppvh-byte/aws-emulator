// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH resource the `@idempotencyToken` of a PCS delete is
//! answerable for once the name the first delete freed belongs to a resource created after
//! it, driven over the awsJson1_0 wire through the same router the emulator serves from, on
//! the harness [`crate::cluster_lifecycle`] builds.
//!
//! RULE under test: a `clientToken` retry "return[s] the result from the original
//! successful request" and has "no additional effect"
//! (`smithy_query(query="doc",shape="DeleteClusterRequest",member="clientToken")`, the same
//! sentence on `DeleteQueueRequest$clientToken` and
//! `DeleteComputeNodeGroupRequest$clientToken`), so the replay is owed only to a request
//! addressing the resource that delete ACTUALLY took out. A resource is that one by the id
//! PCS generated for it; a NAME is reusable, so a request whose identifier resolves to a
//! resource the remembered delete never acted on is a delete of its own and takes that
//! resource out, while a request addressing the deleted resource — by an identifier no
//! stored resource holds any more — still replays the first call's empty success and
//! changes nothing.
//!
//! The suites are tables over all three deletes that take a named resource out
//! (`DeleteCluster`, `DeleteComputeNodeGroup`, `DeleteQueue`), so the rule is checked
//! wherever it holds and not only on the operation it was reported on. Their rows differ
//! along what the rule generalises over: WHICH delete the token was used by, which form the
//! later call addresses a resource by (the generated id or the name, the two forms the
//! `*Identifier` patterns allow), and the length of the token itself at both of
//! `SBClientToken`'s published bounds.
//!
//! Nothing here waits on the wall clock: every removal this service owes is materialised by
//! the requests that follow the delete, which is what the polls below look for.

use serde_json::{json, Value};
use service_com_amazonaws_pcs_awsparallelcomputingservice::service::wire::CLIENT_ERROR_STATUS;
use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_lifecycle::{
    call, create_cluster, create_compute_node_group, create_queue, emulator,
};

/// How many requests a case gives this service to materialise a removal it owes. A record on
/// its way out is taken through at most its `DELETING`/`DELETED` statuses and then dropped,
/// so two requests are enough; the bound is generous so a case cannot fail for being one
/// request short, and it counts REQUESTS rather than any amount of time.
const SETTLING_REQUESTS: usize = 32;

/// The compute node group the queue rows assign jobs to: a queue is stored only with an
/// association, so its cluster is given this group up front.
const ASSOCIATED_GROUP: &str = "identity-queue-nodes";

/// The cluster the two child rows live in.
const HOST_CLUSTER: &str = "identity-host";

/// The wire error code of a failure body (`__type`, without its namespace).
fn error_code(body: &Value) -> String {
    let rendered = body["__type"].as_str().unwrap_or("<no __type>");
    rendered
        .split('#')
        .next_back()
        .unwrap_or(rendered)
        .to_string()
}

/// A token at the SHORTEST length the model admits (`SBClientToken` is
/// `@length(min: 8, max: 100)`).
fn shortest_token() -> String {
    "tok-dead".to_string()
}

/// A token at the LONGEST length the model admits (`SBClientToken`'s `@length` max of 100),
/// so both published bounds of the member are exercised.
fn longest_token() -> String {
    let token = format!("{:B<100}", "tok-");
    assert_eq!(
        token.len(),
        100,
        "the longest token must be exactly the modelled maximum, got {token:?}"
    );
    token
}

/// One delete under test: the resource it takes out, how that resource is created and read
/// back, and the member every call addresses it by.
#[derive(Debug, Clone, Copy)]
struct Delete {
    /// The delete operation's name.
    operation: &'static str,
    /// The create that mints one such resource.
    creator: &'static str,
    /// The output member the created resource travels in.
    member: &'static str,
    /// The read that answers with one such resource.
    reader: &'static str,
    /// The member every call addresses the resource by.
    identifier_member: &'static str,
    /// Whether the resource lives inside a cluster, so every call naming it carries a
    /// `clusterIdentifier` as well.
    inside_a_cluster: bool,
    /// The name every case creates the resource under, and then creates it again under.
    name: &'static str,
}

/// `DeleteCluster`, whose resource has no parent.
const CLUSTER: Delete = Delete {
    operation: "DeleteCluster",
    creator: "CreateCluster",
    member: "cluster",
    reader: "GetCluster",
    identifier_member: "clusterIdentifier",
    inside_a_cluster: false,
    name: "identity-cluster",
};

/// `DeleteComputeNodeGroup`, scoped to its cluster.
const COMPUTE_NODE_GROUP: Delete = Delete {
    operation: "DeleteComputeNodeGroup",
    creator: "CreateComputeNodeGroup",
    member: "computeNodeGroup",
    reader: "GetComputeNodeGroup",
    identifier_member: "computeNodeGroupIdentifier",
    inside_a_cluster: true,
    name: "identity-nodes",
};

/// `DeleteQueue`, scoped to its cluster.
const QUEUE: Delete = Delete {
    operation: "DeleteQueue",
    creator: "CreateQueue",
    member: "queue",
    reader: "GetQueue",
    identifier_member: "queueIdentifier",
    inside_a_cluster: true,
    name: "identity-work",
};

/// Every delete under test.
const DELETES: [Delete; 3] = [CLUSTER, COMPUTE_NODE_GROUP, QUEUE];

/// A fresh emulator holding, for the two child rows, the cluster they are scoped to — with
/// the compute node group a queue assigns jobs to. `None` for [`CLUSTER`], whose resource
/// has no parent.
async fn harness(delete: Delete, case: &str) -> (MultiServiceRouter, Option<String>) {
    let router = emulator();
    if !delete.inside_a_cluster {
        return (router, None);
    }
    let (status, body) = call(
        &router,
        "CreateCluster",
        &create_cluster(HOST_CLUSTER, "SMALL"),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: setup CreateCluster got {status} with {body}"
    );
    if delete.operation == "DeleteQueue" {
        let (status, group) = call(
            &router,
            "CreateComputeNodeGroup",
            &create_compute_node_group(HOST_CLUSTER, ASSOCIATED_GROUP),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: setup CreateComputeNodeGroup got {status} with {group}"
        );
    }
    (router, Some(HOST_CLUSTER.to_string()))
}

/// The body a read or a delete of the resource `identifier` names takes, carrying `token`
/// when the case presents one.
fn addressed(
    delete: Delete,
    cluster: Option<&str>,
    identifier: &str,
    token: Option<&str>,
) -> Value {
    let mut body = json!({delete.identifier_member: identifier});
    if let Some(cluster) = cluster {
        body["clusterIdentifier"] = json!(cluster);
    }
    if let Some(token) = token {
        body["clientToken"] = json!(token);
    }
    body
}

/// Create the resource `delete` takes out, under its row's name, and hand back the id PCS
/// generated for it. The request that follows a create observes the resource settled, so no
/// case waits on a clock.
async fn create_resource(
    router: &MultiServiceRouter,
    delete: Delete,
    cluster: Option<&str>,
    case: &str,
) -> String {
    let parent = cluster.unwrap_or_default();
    let body = match delete.creator {
        "CreateCluster" => create_cluster(delete.name, "SMALL"),
        "CreateComputeNodeGroup" => create_compute_node_group(parent, delete.name),
        _ => create_queue(parent, delete.name, &[ASSOCIATED_GROUP]),
    };
    let (status, created) = call(router, delete.creator, &body).await;
    assert_eq!(
        status, 200,
        "case {case}: {} must succeed, got {status} with {created}",
        delete.creator
    );
    created[delete.member]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// An accepted delete answers 200 with the operation's EMPTY output, which is what a replay
/// has to answer as well.
fn assert_empty_success(case: &str, operation: &str, status: u16, body: &Value) {
    assert_eq!(
        (status, body),
        (200, &json!({})),
        "case {case}: expected the empty success {operation} answers, got {status} with \
         {body}"
    );
}

/// Read the resource `identifier` names back until this service no longer holds it, so the
/// name it was created under is free for a resource created again.
///
/// Each request is what materialises the removal already owed, so this looks again for the
/// CONDITION rather than waiting for any amount of time, and its deadline is a generous
/// number of reads.
async fn await_forgotten(
    router: &MultiServiceRouter,
    delete: Delete,
    cluster: Option<&str>,
    identifier: &str,
    case: &str,
) {
    let body = addressed(delete, cluster, identifier, None);
    let mut last = Value::Null;
    for _ in 0..SETTLING_REQUESTS {
        let (status, read) = call(router, delete.reader, &body).await;
        if (status, error_code(&read).as_str()) == (CLIENT_ERROR_STATUS, "ResourceNotFoundException")
        {
            return;
        }
        last = read;
    }
    panic!(
        "case {case}: expected {} to stop resolving {identifier} within \
         {SETTLING_REQUESTS} requests, last {last}",
        delete.reader
    );
}

/// How the later call presenting the first delete's token addresses a resource.
#[derive(Debug, Clone, Copy)]
enum Addressed {
    /// By the name the deleted resource was created under, which a resource created after
    /// it now holds.
    ReusedName,
    /// By the id the resource created again carries of its own.
    NewId,
    /// By the id the DELETED resource carried, which no stored resource holds any more.
    DeletedId,
}

#[tokio::test]
async fn a_delete_token_reaches_only_the_resource_its_call_took_out() {
    // The rows: every delete that takes a named resource out, each addressing the later
    // call's resource by one form, at one of `SBClientToken`'s two published lengths. A
    // reused name and the new resource's own id both name a resource the remembered delete
    // never acted on, so each is a delete of its own; the deleted resource's id names
    // exactly what that call took out, so it replays.
    let rows = [
        (Addressed::ReusedName, longest_token()),
        (Addressed::NewId, shortest_token()),
        (Addressed::DeletedId, longest_token()),
    ];
    for delete in DELETES {
        for (addressed_by, token) in rows.clone() {
            let case = format!("{} addressed by {addressed_by:?}", delete.operation);
            let (router, cluster) = harness(delete, &case).await;

            let first_id = create_resource(&router, delete, cluster.as_deref(), &case).await;
            let (status, deleted) = call(
                &router,
                delete.operation,
                &addressed(delete, cluster.as_deref(), delete.name, Some(&token)),
            )
            .await;
            assert_empty_success(&case, delete.operation, status, &deleted);

            // The name is free again only once the record whose removal the delete owed is
            // gone, so the resource created next is a resource of its own.
            await_forgotten(&router, delete, cluster.as_deref(), &first_id, &case).await;
            let second_id = create_resource(&router, delete, cluster.as_deref(), &case).await;
            assert_ne!(
                second_id, first_id,
                "case {case}: the resource created again must carry an id of its own, got \
                 {second_id}"
            );

            let identifier = match addressed_by {
                Addressed::ReusedName => delete.name.to_string(),
                Addressed::NewId => second_id.clone(),
                Addressed::DeletedId => first_id.clone(),
            };
            let (status, answered) = call(
                &router,
                delete.operation,
                &addressed(delete, cluster.as_deref(), &identifier, Some(&token)),
            )
            .await;
            assert_empty_success(&case, delete.operation, status, &answered);

            match addressed_by {
                // The resource the call named is taken out: the token the first delete used
                // is answerable for nothing the service still holds, so this is a delete of
                // its own and not a replay that leaves the resource behind.
                Addressed::ReusedName | Addressed::NewId => {
                    await_forgotten(&router, delete, cluster.as_deref(), &second_id, &case).await;
                }
                // A retry addressing the resource that delete took out replays its empty
                // success and has no further effect: the resource created again stays as it
                // was.
                Addressed::DeletedId => {
                    let (status, read) = call(
                        &router,
                        delete.reader,
                        &addressed(delete, cluster.as_deref(), &second_id, None),
                    )
                    .await;
                    assert_eq!(
                        (
                            status,
                            read[delete.member]["id"].as_str(),
                            read[delete.member]["status"].as_str()
                        ),
                        (200, Some(second_id.as_str()), Some("ACTIVE")),
                        "case {case}: expected the replay to leave the resource created \
                         again alone, got {status} with {read}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_token_whose_delete_was_carried_out_again_replays_that_call() {
    // Once the token's entry names the SECOND delete, a retry of that call is what replays:
    // the token is answerable for the resource it last took out, whichever form the retry
    // addresses it by. The rows: each delete, retried by the id its call named and by the
    // name, at one of the two published token lengths.
    for delete in DELETES {
        for (retry_by_name, token) in [(false, shortest_token()), (true, longest_token())] {
            let case = format!(
                "{} retried by {} after the token's delete was carried out again",
                delete.operation,
                if retry_by_name { "name" } else { "id" }
            );
            let (router, cluster) = harness(delete, &case).await;

            let first_id = create_resource(&router, delete, cluster.as_deref(), &case).await;
            let (status, deleted) = call(
                &router,
                delete.operation,
                &addressed(delete, cluster.as_deref(), &first_id, Some(&token)),
            )
            .await;
            assert_empty_success(&case, delete.operation, status, &deleted);
            await_forgotten(&router, delete, cluster.as_deref(), &first_id, &case).await;

            let second_id = create_resource(&router, delete, cluster.as_deref(), &case).await;
            let (status, carried_out) = call(
                &router,
                delete.operation,
                &addressed(delete, cluster.as_deref(), delete.name, Some(&token)),
            )
            .await;
            assert_empty_success(&case, delete.operation, status, &carried_out);
            await_forgotten(&router, delete, cluster.as_deref(), &second_id, &case).await;

            // The retry of THAT delete: answered with its empty success rather than a
            // refusal, by either form it may address the resource by.
            let identifier = if retry_by_name {
                delete.name.to_string()
            } else {
                second_id.clone()
            };
            let (status, replayed) = call(
                &router,
                delete.operation,
                &addressed(delete, cluster.as_deref(), &identifier, Some(&token)),
            )
            .await;
            assert_empty_success(&case, delete.operation, status, &replayed);
        }
    }
}
