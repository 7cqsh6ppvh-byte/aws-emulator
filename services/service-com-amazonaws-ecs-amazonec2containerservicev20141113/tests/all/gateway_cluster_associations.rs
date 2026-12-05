// SPDX-License-Identifier: CC0-1.0

//! The association between an ECS GATEWAY and a CLUSTER, driven end to end over HTTP:
//! `AssociateGatewayWithCluster`, the `DisassociateGatewayFromCluster` that starts its removal
//! and the `ListGatewayClusterAssociations` that reads what they wrote back.
//!
//! The rules under test:
//!
//! 1. An association is a PERSISTED relation between one gateway and one cluster, addressed by
//!    either documented form of each reference (a name or an ARN): a new association is
//!    `ACTIVE` (`AssociateGatewayWithClusterResponse$status`: "A new association is ACTIVE"),
//!    reports the pair's two ARNs, and is reported back by the listing. Associating the same
//!    pair again is that same association rather than a second one.
//! 2. A cluster can be associated with at most the number the operation documents ("A single
//!    cluster can be associated with up to 5 gateways"); a further association is refused and
//!    nothing is written.
//! 3. A disassociation removes the association and answers the status a carried-out removal
//!    leaves it in — "the association remains in the DISASSOCIATING state until ... all of the
//!    gateway routes for the cluster are removed ... after which the association is deleted",
//!    and no service of this emulator holds a gateway route, so the removal is carried out by
//!    the call itself and the listing reports the association gone.
//! 4. A reference neither call can act on is refused with the modelled error of its class and
//!    that class's own sentence, and nothing is written: a cluster this endpoint holds none of,
//!    a cluster a delete left inactive, a gateway this account resolves none for, and a pair
//!    this account holds no association between.
//! 5. The listing reports the stored associations, filtered by gateway, by cluster and by
//!    status, and paginated.
//! 6. A gateway that still holds cluster associations cannot be deleted ("If associations
//!    exist, the operation fails; disassociate all clusters first").
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so nothing reaches into the state struct and a response that is not computed
//! from persisted state cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{create_cluster, list, ok, refusal, service, string, ACCOUNT, SIGNED_REGION};
use crate::express_gateway_services::infrastructure_role;

/// The association statuses this surface reports —
/// `GatewayClusterAssociationStatus$ACTIVE` ("The association is active"), `$DISASSOCIATING`
/// ("The association is being removed and remains in this state until all gateway routes for
/// the cluster are removed") and `$INACTIVE`, which a carried-out removal answers.
const ACTIVE: &str = "ACTIVE";
const DISASSOCIATING: &str = "DISASSOCIATING";
const INACTIVE: &str = "INACTIVE";

/// How many gateways one cluster may be associated with — `AssociateGatewayWithCluster`: "A
/// single cluster can be associated with up to 5 gateways."
const MAX_GATEWAYS_PER_CLUSTER: usize = 5;

/// The sentence an association a cluster has no room for is refused with: the limit as the
/// operation's own doc states it.
const CLUSTER_LIMIT: &str = "A single cluster can be associated with up to 5 gateways.";

/// The sentences a reference neither call can act on earns.
const CLUSTER_NOT_FOUND: &str = "Cluster not found.";
const CLUSTER_INACTIVE: &str = "The referenced cluster was inactive.";
const ASSOCIATION_DENIED: &str =
    "You are not authorized to perform this operation on the specified gateway, or it does not \
     exist.";
const ASSOCIATION_NOT_FOUND: &str = "Gateway cluster association not found.";

/// The sentence a delete of a gateway that still holds associations is refused with.
const GATEWAY_HAS_ASSOCIATIONS: &str =
    "Gateway has cluster associations. Disassociate all clusters first.";

/// The sentences the listing's own members earn.
const PAGE_SIZE_BELOW_ONE: &str = "Max results can not be lesser than 1";
const INVALID_NEXT_TOKEN: &str = "Invalid nextToken.";

/// The ARN a gateway of `name` carries, as a client builds one to address it by.
fn gateway_arn(name: &str) -> String {
    format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:gateway/{name}")
}

/// The ARN a cluster of `name` carries.
fn cluster_arn(name: &str) -> String {
    format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:cluster/{name}")
}

/// Create one gateway named `name`, protected or not, and answer its ARN.
async fn create_gateway(
    router: &MultiServiceRouter,
    name: &str,
    deletion_protection: bool,
    case: &str,
) -> String {
    let created = ok(
        router,
        "CreateGateway",
        json!({
            "name": name,
            "infrastructureRoleArn": infrastructure_role(),
            "deletionProtection": deletion_protection,
            "configuration": { "hostSharedAlb": {} },
        }),
        case,
    )
    .await;
    string(&created, "gatewayArn", case)
}

/// Associate `gateway` with `cluster` and answer the response.
async fn associate(
    router: &MultiServiceRouter,
    gateway: &str,
    cluster: &str,
    case: &str,
) -> Value {
    ok(
        router,
        "AssociateGatewayWithCluster",
        json!({ "gateway": gateway, "cluster": cluster }),
        case,
    )
    .await
}

/// The associations the listing reports for `request`, as `(gatewayArn, clusterArn, status)`
/// triples in the order the listing answered them.
async fn associations(
    router: &MultiServiceRouter,
    request: Value,
    case: &str,
) -> Vec<(String, String, String)> {
    let body = ok(router, "ListGatewayClusterAssociations", request, case).await;
    list(&body, "gatewayClusterAssociations", case)
        .iter()
        .map(|association| {
            (
                string(association, "gatewayArn", case),
                string(association, "clusterArn", case),
                string(association, "status", case),
            )
        })
        .collect()
}

/// One row of the association table: which FORM each of the two references is spelled in.
#[derive(Debug)]
struct ReferenceCase {
    case: &'static str,
    /// Whether the `gateway` member carries the gateway's ARN rather than its name.
    gateway_by_arn: bool,
    /// Whether the `cluster` member carries the cluster's ARN rather than its name.
    cluster_by_arn: bool,
}

#[tokio::test]
async fn an_association_is_persisted_and_reported_through_the_listing() {
    // The rows differ along the FORM of each reference: both documented forms of each member
    // ("The name or Amazon Resource Name (ARN) of the gateway", and the same of the cluster)
    // name the same pair, so each row must leave exactly one association.
    let cases = [
        ReferenceCase {
            case: "both by name",
            gateway_by_arn: false,
            cluster_by_arn: false,
        },
        ReferenceCase {
            case: "both by ARN",
            gateway_by_arn: true,
            cluster_by_arn: true,
        },
        ReferenceCase {
            case: "the gateway by ARN and the cluster by name",
            gateway_by_arn: true,
            cluster_by_arn: false,
        },
        ReferenceCase {
            case: "the gateway by name and the cluster by ARN",
            gateway_by_arn: false,
            cluster_by_arn: true,
        },
    ];

    for row in cases {
        let case = row.case;
        let router = service();
        let gateway = "edge";
        let cluster = "payments";
        create_gateway(&router, gateway, true, case).await;
        let stored_cluster = create_cluster(&router, cluster, case).await;
        assert_eq!(
            stored_cluster,
            cluster_arn(cluster),
            "case {case:?}: expected the cluster's own ARN, got {stored_cluster}"
        );

        let gateway_reference = match row.gateway_by_arn {
            true => gateway_arn(gateway),
            false => gateway.to_string(),
        };
        let cluster_reference = match row.cluster_by_arn {
            true => cluster_arn(cluster),
            false => cluster.to_string(),
        };
        let associated = associate(&router, &gateway_reference, &cluster_reference, case).await;
        assert_eq!(
            (
                string(&associated, "gatewayArn", case),
                string(&associated, "clusterArn", case),
                string(&associated, "status", case),
            ),
            (gateway_arn(gateway), cluster_arn(cluster), ACTIVE.to_string()),
            "case {case:?}: expected the pair's ARNs and a new association to be {ACTIVE}, got \
             {associated}"
        );

        // The stored association, read back through the listing.
        assert_eq!(
            associations(&router, json!({}), case).await,
            vec![(
                gateway_arn(gateway),
                cluster_arn(cluster),
                ACTIVE.to_string()
            )],
            "case {case:?}: expected the stored association back"
        );

        // Associating the same pair again is that same association: the answer is the stored
        // one and the account still holds exactly one.
        let repeated = associate(&router, gateway, cluster, case).await;
        assert_eq!(
            repeated, associated,
            "case {case:?}: expected the repeat to answer the stored association, got {repeated}"
        );
        assert_eq!(
            associations(&router, json!({}), case).await.len(),
            1,
            "case {case:?}: expected a repeat to leave one association, not two"
        );
    }
}

#[tokio::test]
async fn a_cluster_is_associated_with_at_most_the_documented_number_of_gateways() {
    let case = "the documented per-cluster limit";
    let router = service();
    let cluster = "payments";
    create_cluster(&router, cluster, case).await;

    // One gateway more than the cluster may hold: the first five are associated, and the sixth
    // is refused with nothing written.
    let gateways: Vec<String> = (0..=MAX_GATEWAYS_PER_CLUSTER)
        .map(|index| format!("edge-{index}"))
        .collect();
    for name in &gateways {
        create_gateway(&router, name, true, case).await;
    }
    for name in &gateways[..MAX_GATEWAYS_PER_CLUSTER] {
        let associated = associate(&router, name, cluster, case).await;
        assert_eq!(
            string(&associated, "status", case),
            ACTIVE,
            "case {case:?}: expected {name} to be associated, got {associated}"
        );
    }

    let over_the_limit = &gateways[MAX_GATEWAYS_PER_CLUSTER];
    let (code, message) = refusal(
        &router,
        "AssociateGatewayWithCluster",
        json!({ "gateway": over_the_limit, "cluster": cluster }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("ClientException", CLUSTER_LIMIT),
        "case {case:?}: expected the cluster's limit to refuse the association, got {code} with \
         {message:?}"
    );
    let held = associations(&router, json!({ "cluster": cluster }), case).await;
    assert_eq!(
        held.len(),
        MAX_GATEWAYS_PER_CLUSTER,
        "case {case:?}: expected the refused association to have stored nothing, got {held:?}"
    );

    // A gateway the cluster is ALREADY associated with is not a new association, so the limit
    // does not refuse the repeat.
    let repeated = associate(&router, &gateways[0], cluster, case).await;
    assert_eq!(
        string(&repeated, "status", case),
        ACTIVE,
        "case {case:?}: expected a repeat under the limit to be served, got {repeated}"
    );

    // Another cluster has its own room: the limit is the CLUSTER's, not the gateway's.
    let other = "orders";
    create_cluster(&router, other, case).await;
    let associated = associate(&router, over_the_limit, other, case).await;
    assert_eq!(
        string(&associated, "clusterArn", case),
        cluster_arn(other),
        "case {case:?}: expected the other cluster to take the association, got {associated}"
    );
}

#[tokio::test]
async fn a_disassociation_removes_the_association_and_reports_the_removal() {
    let case = "a disassociation";
    let router = service();
    let gateway = "edge";
    let cluster = "payments";
    create_gateway(&router, gateway, true, case).await;
    create_cluster(&router, cluster, case).await;
    associate(&router, gateway, cluster, case).await;

    let disassociated = ok(
        &router,
        "DisassociateGatewayFromCluster",
        json!({ "gateway": gateway_arn(gateway), "cluster": cluster_arn(cluster) }),
        case,
    )
    .await;
    assert_eq!(
        (
            string(&disassociated, "gatewayArn", case),
            string(&disassociated, "clusterArn", case),
            string(&disassociated, "status", case),
        ),
        (
            gateway_arn(gateway),
            cluster_arn(cluster),
            INACTIVE.to_string()
        ),
        "case {case:?}: expected the pair's ARNs and a removal with no routes in its way to be \
         carried out, got {disassociated}"
    );

    // The removal was carried out, so nothing is left for a read to report.
    assert_eq!(
        associations(&router, json!({}), case).await,
        vec![],
        "case {case:?}: expected the carried-out removal to leave no association"
    );

    // And the pair this account now holds no association between is reported as the missing
    // resource it is.
    let (code, message) = refusal(
        &router,
        "DisassociateGatewayFromCluster",
        json!({ "gateway": gateway, "cluster": cluster }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("ResourceNotFoundException", ASSOCIATION_NOT_FOUND),
        "case {case:?}: expected the removed association to be reported missing, got {code} with \
         {message:?}"
    );

    // The pair can be associated again after the removal: the gateway and the cluster are both
    // still there, and nothing of the association they held is.
    let again = associate(&router, gateway, cluster, case).await;
    assert_eq!(
        string(&again, "status", case),
        ACTIVE,
        "case {case:?}: expected the pair to be associable again, got {again}"
    );
    assert_eq!(
        associations(&router, json!({}), case).await,
        vec![(
            gateway_arn(gateway),
            cluster_arn(cluster),
            ACTIVE.to_string()
        )],
        "case {case:?}: expected the new association to be the one the store holds"
    );
}

/// One row of the refusal table: the call, and the modelled error and sentence it earns.
#[derive(Debug)]
struct RefusalCase {
    case: &'static str,
    operation: &'static str,
    request: Value,
    code: &'static str,
    message: &'static str,
}

#[tokio::test]
async fn a_reference_neither_call_can_act_on_is_refused_and_stores_nothing() {
    // The rows span the class: each of the two references unresolvable, in each of the two
    // operations, plus the cluster state a delete leaves and a pair with no association.
    let cases = [
        RefusalCase {
            case: "a cluster this endpoint holds none of",
            operation: "AssociateGatewayWithCluster",
            request: json!({ "gateway": "edge", "cluster": "nothing-holds-this" }),
            code: "ClusterNotFoundException",
            message: CLUSTER_NOT_FOUND,
        },
        RefusalCase {
            case: "a cluster this endpoint holds none of, on the disassociate",
            operation: "DisassociateGatewayFromCluster",
            request: json!({ "gateway": "edge", "cluster": "nothing-holds-this" }),
            code: "ClusterNotFoundException",
            message: CLUSTER_NOT_FOUND,
        },
        RefusalCase {
            case: "a cluster a delete left inactive",
            operation: "AssociateGatewayWithCluster",
            request: json!({ "gateway": "edge", "cluster": "deleted" }),
            code: "ClusterNotFoundException",
            message: CLUSTER_INACTIVE,
        },
        RefusalCase {
            case: "a gateway this account resolves none for",
            operation: "AssociateGatewayWithCluster",
            request: json!({ "gateway": "nothing-holds-this", "cluster": "payments" }),
            code: "AccessDeniedException",
            message: ASSOCIATION_DENIED,
        },
        RefusalCase {
            case: "a gateway this account resolves none for, on the disassociate",
            operation: "DisassociateGatewayFromCluster",
            request: json!({ "gateway": "nothing-holds-this", "cluster": "payments" }),
            code: "AccessDeniedException",
            message: ASSOCIATION_DENIED,
        },
        RefusalCase {
            case: "a pair this account holds no association between",
            operation: "DisassociateGatewayFromCluster",
            request: json!({ "gateway": "edge", "cluster": "payments" }),
            code: "ResourceNotFoundException",
            message: ASSOCIATION_NOT_FOUND,
        },
        RefusalCase {
            case: "an ARN naming another Region's cluster",
            operation: "AssociateGatewayWithCluster",
            request: json!({
                "gateway": "edge",
                "cluster": format!("arn:aws:ecs:eu-west-1:{ACCOUNT}:cluster/payments"),
            }),
            code: "InvalidParameterException",
            message: "Invalid Region in ARN",
        },
        RefusalCase {
            case: "an ARN naming another account's gateway",
            operation: "AssociateGatewayWithCluster",
            request: json!({
                "gateway": format!("arn:aws:ecs:{SIGNED_REGION}:210987654321:gateway/edge"),
                "cluster": "payments",
            }),
            code: "InvalidParameterException",
            message: "AccountIDs mismatch",
        },
    ];

    for row in cases {
        let case = row.case;
        let router = service();
        // The account every row is answered against: one gateway, one cluster, and one cluster
        // a delete has left inactive — so each row's refusal is about the ONE reference it
        // means to be unresolvable.
        create_gateway(&router, "edge", true, case).await;
        create_cluster(&router, "payments", case).await;
        create_cluster(&router, "deleted", case).await;
        ok(
            &router,
            "DeleteCluster",
            json!({ "cluster": "deleted" }),
            case,
        )
        .await;

        let (code, message) = refusal(&router, row.operation, row.request.clone(), case).await;
        assert_eq!(
            code, row.code,
            "case {case:?}: expected a {} from {}, got {code} with {message:?}",
            row.code, row.operation
        );
        assert_eq!(
            message, row.message,
            "case {case:?}: expected the refusal {:?}, got {message:?}",
            row.message
        );

        // A refused call writes nothing: the account holds no association at all.
        assert_eq!(
            associations(&router, json!({}), case).await,
            vec![],
            "case {case:?}: expected a refused call to have stored nothing"
        );
    }
}

#[tokio::test]
async fn the_listing_reports_the_stored_associations_filtered_and_paged() {
    let case = "two gateways over two clusters";
    let router = service();
    let gateways = ["edge", "inner"];
    let clusters = ["orders", "payments"];
    for name in gateways {
        create_gateway(&router, name, true, case).await;
    }
    for name in clusters {
        create_cluster(&router, name, case).await;
    }
    for gateway in gateways {
        for cluster in clusters {
            associate(&router, gateway, cluster, case).await;
        }
    }

    // Every association, in the one order this listing walks: by the gateway's ARN, then the
    // cluster's.
    let every: Vec<(String, String, String)> = gateways
        .iter()
        .flat_map(|gateway| {
            clusters.iter().map(move |cluster| {
                (
                    gateway_arn(gateway),
                    cluster_arn(cluster),
                    ACTIVE.to_string(),
                )
            })
        })
        .collect();
    assert_eq!(
        associations(&router, json!({}), case).await,
        every,
        "case {case:?}: expected every stored association"
    );

    // The three filters, each over the set it selects, and the two together.
    for (filter_case, request, expected) in [
        (
            "by gateway",
            json!({ "gateway": "edge" }),
            every
                .iter()
                .filter(|(gateway, _, _)| *gateway == gateway_arn("edge"))
                .cloned()
                .collect::<Vec<_>>(),
        ),
        (
            "by gateway ARN",
            json!({ "gateway": gateway_arn("inner") }),
            every
                .iter()
                .filter(|(gateway, _, _)| *gateway == gateway_arn("inner"))
                .cloned()
                .collect::<Vec<_>>(),
        ),
        (
            "by cluster",
            json!({ "cluster": "payments" }),
            every
                .iter()
                .filter(|(_, cluster, _)| *cluster == cluster_arn("payments"))
                .cloned()
                .collect::<Vec<_>>(),
        ),
        (
            "by cluster ARN",
            json!({ "cluster": cluster_arn("orders") }),
            every
                .iter()
                .filter(|(_, cluster, _)| *cluster == cluster_arn("orders"))
                .cloned()
                .collect::<Vec<_>>(),
        ),
        (
            "by both",
            json!({ "gateway": "inner", "cluster": "orders" }),
            vec![(
                gateway_arn("inner"),
                cluster_arn("orders"),
                ACTIVE.to_string(),
            )],
        ),
        ("by the status they are all in", json!({ "status": [ACTIVE] }), every.clone()),
        (
            "by a status none of them is in",
            json!({ "status": [DISASSOCIATING] }),
            vec![],
        ),
        (
            "by a cluster this endpoint holds none of",
            json!({ "cluster": "nothing-holds-this" }),
            vec![],
        ),
    ] {
        assert_eq!(
            associations(&router, request.clone(), filter_case).await,
            expected,
            "case {filter_case:?}: expected the associations the filter selects, for {request}"
        );
    }

    // One page at a time, walked to the end: the token is opaque and the pages together are the
    // whole set, each association exactly once.
    let mut walked: Vec<(String, String, String)> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({ "maxResults": 1 });
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let body = ok(
            &router,
            "ListGatewayClusterAssociations",
            request,
            "one page at a time",
        )
        .await;
        let page = list(&body, "gatewayClusterAssociations", case);
        assert!(
            page.len() <= 1,
            "case {case:?}: expected a page of at most one association, got {body}"
        );
        for association in &page {
            walked.push((
                string(association, "gatewayArn", case),
                string(association, "clusterArn", case),
                string(association, "status", case),
            ));
        }
        token = body["nextToken"].as_str().map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        walked, every,
        "case {case:?}: expected the pages together to be the whole set, once each"
    );

    // The listing's own members: a page size below a single result, and a token this listing
    // never minted, are refused.
    for (refusal_case, request, message) in [
        (
            "a page size below a single result",
            json!({ "maxResults": 0 }),
            PAGE_SIZE_BELOW_ONE,
        ),
        (
            "a token this listing never minted",
            json!({ "nextToken": "not-a-token" }),
            INVALID_NEXT_TOKEN,
        ),
    ] {
        let (code, answered) = refusal(
            &router,
            "ListGatewayClusterAssociations",
            request,
            refusal_case,
        )
        .await;
        assert_eq!(
            (code.as_str(), answered.as_str()),
            ("InvalidParameterException", message),
            "case {refusal_case:?}: expected the refusal {message:?}, got {code} with \
             {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_gateway_that_still_holds_cluster_associations_cannot_be_deleted() {
    let case = "a delete blocked by an association";
    let router = service();
    let gateway = "edge";
    let cluster = "payments";
    // Deletion protection off, so the association is the only thing in the delete's way.
    create_gateway(&router, gateway, false, case).await;
    create_cluster(&router, cluster, case).await;
    associate(&router, gateway, cluster, case).await;

    let (code, message) = refusal(
        &router,
        "DeleteGateway",
        json!({ "gateway": gateway }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("ClientException", GATEWAY_HAS_ASSOCIATIONS),
        "case {case:?}: expected the association to block the delete, got {code} with {message:?}"
    );

    // The gateway stands, and so does its association.
    let read = ok(&router, "DescribeGateway", json!({ "gateway": gateway }), case).await;
    assert_eq!(
        string(&read["gateway"], "gatewayArn", case),
        gateway_arn(gateway),
        "case {case:?}: expected the refused delete to have left the gateway, got {read}"
    );

    // Once the association is removed, the delete is served.
    ok(
        &router,
        "DisassociateGatewayFromCluster",
        json!({ "gateway": gateway, "cluster": cluster }),
        case,
    )
    .await;
    assert_eq!(
        associations(&router, json!({ "gateway": gateway }), case).await,
        vec![],
        "case {case:?}: expected the disassociation to have removed the association"
    );
    let deleted = ok(&router, "DeleteGateway", json!({ "gateway": gateway }), case).await;
    assert_eq!(
        string(&deleted, "status", case),
        "DELETED",
        "case {case:?}: expected the delete to be served once nothing blocks it, got {deleted}"
    );
}
