// SPDX-License-Identifier: CC0-1.0

//! Dropping the Fargate capacity provider a RUNNING service still places its tasks on, and
//! the release of that provider once the service is gone — driven end to end over the shared
//! wire harness in [`crate::ecs_wire`].
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > `PutClusterCapacityProviders` replaces a cluster's association — "any existing capacity
//! > providers that are associated with a cluster that are omitted from a
//! > PutClusterCapacityProviders API call will be disassociated with the cluster" — and a
//! > provider a workload of the cluster still depends on may not be dropped: "you can only
//! > disassociate an existing capacity provider from a cluster if it's not being used by any
//! > existing tasks." Such a call is refused with HTTP 400 and `ResourceInUseException` ("The
//! > specified resource is in-use and can't be removed"), carrying the one fixed sentence that
//! > error class states, and the refusal takes effect before anything is written, so the
//! > cluster still reports the association it had. A provider the same request drops that
//! > NOTHING depends on is dropped, and once the dependent service is deleted and `INACTIVE`
//! > the identical call is served and the cluster's `capacityProviders` converge on the set
//! > the request asked for.
//!
//! The rows differ along what the rule generalises over: WHICH of the cluster's two providers
//! the request omits — both of them, only the one the service depends on, and only the one it
//! does not — so the refusal is pinned to the dependency and not to the request's shape.
//!
//! Nothing here reaches into the state struct: the association is read back through
//! `DescribeClusters`, the service and its tasks through `DescribeServices`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, describe_cluster_attachments, list, ok,
    poll_until, refusal, service, string,
};

/// The cluster the service of this suite runs in.
const CLUSTER: &str = "fargaterelease";

/// The task-definition family it runs.
const FAMILY: &str = "fargatereleasefamily";

/// The service whose tasks depend on [`USED_PROVIDER`].
const SERVICE: &str = "releaseservice";

/// The provider the service places its tasks through, and the one nothing uses: both are
/// providers Amazon ECS publishes for every account, which "only need to be associated with a
/// cluster to be used in a capacity provider strategy" (`CapacityProviderStrategyItem`).
const USED_PROVIDER: &str = "FARGATE";
const UNUSED_PROVIDER: &str = "FARGATE_SPOT";

/// The sentence `ResourceInUseException` carries for this refusal — entirely fixed text, as
/// Amazon ECS words it for this error class, naming neither the provider nor the cluster.
const IN_USE_MESSAGE: &str = "The specified capacity provider is in use and cannot be removed.";

/// The strategy the service is placed by, which is also the cluster's default.
fn used_strategy() -> Value {
    json!([{ "capacityProvider": USED_PROVIDER, "weight": 1 }])
}

/// Associate exactly `providers` with the cluster under `default_strategy`, and wait for the
/// attachments update the association owes to land: "Cluster attachments must be in
/// UPDATE_COMPLETE or UPDATE_FAILED state before they can be updated", so a suite that
/// associates and then associates again waits for the CONDITION.
async fn associate(
    router: &MultiServiceRouter,
    providers: &[&str],
    default_strategy: Value,
    case: &str,
) -> Value {
    let served = ok(
        router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": CLUSTER,
            "capacityProviders": providers,
            "defaultCapacityProviderStrategy": default_strategy,
        }),
        case,
    )
    .await;
    poll_until(
        case,
        "the capacity-provider attachments update to land",
        || describe_cluster_attachments(router, CLUSTER, case),
        |reported| reported["attachmentsStatus"] == json!("UPDATE_COMPLETE"),
    )
    .await;
    served
}

/// The providers the cluster is associated with, as `DescribeClusters` reports them.
async fn held_providers(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let body = ok(
        router,
        "DescribeClusters",
        json!({ "clusters": [CLUSTER] }),
        case,
    )
    .await;
    list(&body, "clusters", case)
        .first()
        .map(|cluster| list(cluster, "capacityProviders", case))
        .unwrap_or_default()
        .iter()
        .map(|provider| provider.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The providers a reported `capacityProviderStrategy` names, in order — the strategy as
/// reported also carries each item's `base`, whose modelled default the create left unstated.
fn strategy_providers(view: &Value, case: &str) -> Vec<String> {
    list(view, "capacityProviderStrategy", case)
        .iter()
        .map(|item| string(item, "capacityProvider", case))
        .collect()
}

/// The service, as `DescribeServices` reports it.
async fn describe_service(router: &MultiServiceRouter, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [SERVICE] }),
        case,
    )
    .await;
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {body}"))
}

/// One row: the association a request asks for, and whether the drop it makes is refused.
struct Row {
    case: &'static str,
    /// What the request names as the cluster's providers.
    requested: &'static [&'static str],
    /// The default strategy it states beside them — a strategy may only name a provider the
    /// request keeps associated.
    default_strategy: fn() -> Value,
    refused: bool,
}

/// What each row asks for: the drop of both providers, of only the one in use, and of only
/// the one nothing uses.
fn rows() -> [Row; 3] {
    [
        Row {
            case: "dropping both providers while the service runs",
            requested: &[],
            default_strategy: || json!([]),
            refused: true,
        },
        Row {
            case: "dropping only the provider the service uses",
            requested: &[UNUSED_PROVIDER],
            default_strategy: || json!([]),
            refused: true,
        },
        Row {
            case: "dropping only the provider nothing uses",
            requested: &[USED_PROVIDER],
            default_strategy: used_strategy,
            refused: false,
        },
    ]
}

#[tokio::test]
async fn the_provider_a_running_service_uses_is_released_only_once_the_service_is_gone() {
    let router = service();
    let case = "setup";
    create_cluster(&router, CLUSTER, case).await;
    associate(
        &router,
        &[USED_PROVIDER, UNUSED_PROVIDER],
        used_strategy(),
        case,
    )
    .await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "app",
                "image": "public.ecr.aws/nginx/nginx:latest",
                "cpu": 0,
                "memory": 128,
                "essential": true,
            }],
        }),
        case,
    )
    .await;
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "taskDefinition": FAMILY,
            "desiredCount": 1,
            "capacityProviderStrategy": used_strategy(),
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    // The start of the task is the CLOCK's, so the dependency is waited for by its CONDITION:
    // the service holding the task it was created to run.
    let running = poll_until(
        case,
        "the service to hold its running task",
        || describe_service(&router, case),
        |view| view["runningCount"] == json!(1),
    )
    .await;
    assert_eq!(
        strategy_providers(&running, case),
        vec![USED_PROVIDER.to_string()],
        "case {case:?}: the service places its tasks through the provider, got {running}"
    );

    let mut held = vec![USED_PROVIDER.to_string(), UNUSED_PROVIDER.to_string()];
    for row in &rows() {
        let case = row.case;
        let request = json!({
            "cluster": CLUSTER,
            "capacityProviders": row.requested,
            "defaultCapacityProviderStrategy": (row.default_strategy)(),
        });
        if row.refused {
            let (code, message) =
                refusal(&router, "PutClusterCapacityProviders", request, case).await;
            assert_eq!(
                code, "ResourceInUseException",
                "case {case:?}: expected the in-use refusal, got {code} with {message:?}"
            );
            assert_eq!(
                message, IN_USE_MESSAGE,
                "case {case:?}: expected the fixed in-use sentence, got {message:?}"
            );
            // The refusal is raised before anything is written, so the cluster still holds
            // exactly what it held.
            assert_eq!(
                held_providers(&router, case).await,
                held,
                "case {case:?}: a refused put changes no association"
            );
        } else {
            let served = associate(
                &router,
                row.requested,
                (row.default_strategy)(),
                case,
            )
            .await;
            held = row.requested.iter().map(|name| name.to_string()).collect();
            assert_eq!(
                list(&served["cluster"], "capacityProviders", case)
                    .iter()
                    .map(|provider| provider.as_str().unwrap_or_default().to_string())
                    .collect::<Vec<String>>(),
                held,
                "case {case:?}: the answer carries the association the request asked for, got \
                 {served}"
            );
            assert_eq!(
                held_providers(&router, case).await,
                held,
                "case {case:?}: and the cluster holds it afterwards"
            );
        }
        // The service is untouched either way: it still wants its task and still names the
        // provider it places through.
        let view = describe_service(&router, case).await;
        assert_eq!(
            strategy_providers(&view, case),
            vec![USED_PROVIDER.to_string()],
            "case {case:?}: the service keeps the strategy it was created with, got {view}"
        );
    }

    // The positive control: once the dependant is deleted and has finished draining, the drop
    // that was refused is served and the association converges on the empty set the request
    // asks for.
    let case = "the service that used the provider is deleted";
    ok(
        &router,
        "DeleteService",
        json!({ "cluster": CLUSTER, "service": SERVICE, "force": true }),
        case,
    )
    .await;
    // "After all tasks have transitioned to either STOPPING or STOPPED status, the service
    // status moves from DRAINING to INACTIVE" — a span the clock settles, so the suite waits
    // for the status rather than for a time.
    poll_until(
        case,
        "the deleted service to finish draining",
        || describe_service(&router, case),
        |view| view["status"] == json!("INACTIVE"),
    )
    .await;
    let served = associate(&router, &[], json!([]), case).await;
    assert!(
        list(&served["cluster"], "capacityProviders", case).is_empty(),
        "case {case:?}: with nothing left using it the provider is dropped, got {served}"
    );
    assert!(
        held_providers(&router, case).await.is_empty(),
        "case {case:?}: and the cluster holds no provider afterwards"
    );
}
