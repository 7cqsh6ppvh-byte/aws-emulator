// SPDX-License-Identifier: CC0-1.0

//! WHERE a user pool domain's failover `Routing` may send traffic, over the wire:
//! `CreateUserPoolDomain` and `UpdateUserPoolDomain` judge the Region a submitted
//! `Routing.Failover.SecondaryRegion` names against the Regions the pool is
//! ACTIVE in. Driven through the router exactly as an SDK drives it (`POST /`
//! with `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: a `Routing` is a failover configuration "for multi-region
//! deployments" whose `SecondaryRegion` is "the secondary Amazon Web Services
//! Region to use for failover when the primary region becomes unavailable"
//! (`smithy_query(query="shape",shape="RoutingType,FailoverType")`), so a request
//! that submits one for a Region the named pool reports no `ACTIVE` replica in —
//! a Region it was never replicated to, one whose replica has not been activated,
//! or one whose replica a caller deactivated — is refused with a 400
//! `InvalidParameterException` whose message names THAT Region, and applies
//! nothing of the request; a Region the pool reports `ACTIVE`
//! (`ListUserPoolReplicas`: the pool's own Region, which holds the primary
//! replica, and every secondary replica a caller has activated) takes the
//! configuration, which is then stored and rendered by every later read. The
//! Region is judged before the KIND of domain the name resolves to, so a prefix
//! domain — which supports no routing at all — is still refused for the Region
//! when the Region is the thing that is wrong.
//!
//! Each row names the case it asserts. The wire harness, the pool-with-a-
//! customer-managed-key helper (a pool must hold one to be replicated at all) and
//! the error readers are the ones `user_pool_replicas.rs` already builds for this
//! service, reached through the test crate root rather than copied.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use cognito_idp::state::{REPLICA_STATUS_ACTIVE, REPLICA_STATUS_INACTIVE};
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::user_pool_replicas::{call, error_code, error_message, ok, pool_in_tier, router};

/// The Region the shared harness signs its requests for, so the Region every
/// pool it creates lives in — the one holding the pool's PRIMARY replica.
const PRIMARY_REGION: &str = "us-east-1";

/// An ACM certificate ARN, which is what makes a request a CUSTOM domain
/// (`CreateUserPoolDomain.CustomDomainConfig`).
const CERTIFICATE: &str =
    "arn:aws:acm:us-east-1:000000000000:certificate/11111111-2222-3333-4444-555555555555";

/// The branding version a domain is created on, and the one an update moves it to
/// ("A value of `1` indicates hosted UI (classic) and a version of `2` indicates
/// managed login", `ManagedLoginVersion`). An update carries the second so a
/// refused request is visible as a version that did NOT move.
const CREATED_VERSION: i64 = 1;
const UPDATED_VERSION: i64 = 2;

/// The sentence AWS refuses a failover to an inactive Region with: fixed text
/// around the Region the request named. Spelled out here rather than imported, so
/// the suite pins the wording a client reads rather than whatever the emulator
/// generates.
fn region_not_active(region: &str) -> String {
    format!("Region {region} is not active for the user pool")
}

/// A failover routing configuration, whose two members are the ones
/// `FailoverType` requires
/// (`smithy_query(query="shape",shape="FailoverType")`).
fn failover(secondary_region: &str, health_check_id: &str) -> Value {
    json!({
        "Failover": {
            "SecondaryRegion": secondary_region,
            "PrimaryRoute53HealthCheckId": health_check_id,
        },
    })
}

/// How the pool stands in the Region a row's failover names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// The pool was never replicated there, so that Region holds no pool of this
    /// id at all.
    NoReplica,
    /// The pool holds a replica there that no caller has activated: it comes up
    /// `CREATING` and settles `INACTIVE`, neither of which is active.
    ReplicaNeverActivated,
    /// The pool holds a replica there that a caller ACTIVATED.
    ReplicaActivated,
    /// The pool holds a replica there that a caller activated and then
    /// deactivated.
    ReplicaDeactivated,
    /// The Region is the pool's own, which holds its primary replica and which
    /// `ListUserPoolReplicas` reports `ACTIVE`.
    PrimaryRegion,
}

impl Standing {
    /// Whether a pool standing this way in a Region is ACTIVE there, which is
    /// what decides whether a failover naming that Region is served.
    fn is_active(self) -> bool {
        matches!(self, Standing::ReplicaActivated | Standing::PrimaryRegion)
    }

    /// Bring `user_pool_id`'s pool into this standing in `region`.
    async fn arrange(self, router: &MultiServiceRouter, user_pool_id: &str, region: &str) {
        let statuses: &[&str] = match self {
            Standing::NoReplica | Standing::PrimaryRegion => return,
            Standing::ReplicaNeverActivated => &[],
            Standing::ReplicaActivated => &[REPLICA_STATUS_ACTIVE],
            Standing::ReplicaDeactivated => &[REPLICA_STATUS_ACTIVE, REPLICA_STATUS_INACTIVE],
        };
        ok(
            router,
            "CreateUserPoolReplica",
            &json!({ "UserPoolId": user_pool_id, "RegionName": region }),
        )
        .await;
        for status in statuses {
            ok(
                router,
                "UpdateUserPoolReplica",
                &json!({
                    "UserPoolId": user_pool_id,
                    "RegionName": region,
                    "Status": status,
                }),
            )
            .await;
        }
    }
}

/// One row: the Region a failover names, how the pool stands in it, the kind of
/// domain the request is about, and the health-check id the configuration
/// carries.
struct RoutingCase {
    case: &'static str,
    domain: &'static str,
    secondary_region: &'static str,
    standing: Standing,
    /// Whether the domain the request is about is a CUSTOM one; a prefix domain
    /// supports no routing at all, which is what makes it the case that shows
    /// WHICH refusal an inactive Region earns.
    custom: bool,
    health_check_id: &'static str,
}

/// The table. The rows differ along what the rule generalises over: the Region
/// named (several Regions of the catalog `cognito_idp::state::AWS_REGIONS`, plus
/// the pool's own), the pool's standing in it (never replicated, a replica that
/// was never activated, one activated, one deactivated again, and the primary
/// replica), the kind of domain the request is about, and the length of the
/// health-check id (`HealthCheckIdType`'s modelled length starts at 0, so the
/// empty id is inside the constraint).
fn routing_cases() -> Vec<RoutingCase> {
    vec![
        RoutingCase {
            case: "a prefix domain failing over to a Region with no replica",
            domain: "fo-prefix-no-replica",
            secondary_region: "us-west-2",
            standing: Standing::NoReplica,
            custom: false,
            health_check_id: "abcdef01-2345-6789-abcd-ef0123456789",
        },
        RoutingCase {
            case: "a custom domain failing over to a Region with no replica",
            domain: "fo-custom-no-replica",
            secondary_region: "eu-west-1",
            standing: Standing::NoReplica,
            custom: true,
            health_check_id: "11111111-2222-3333-4444-555555555555",
        },
        RoutingCase {
            case: "a custom domain failing over to a replica nothing activated",
            domain: "fo-custom-never-active",
            secondary_region: "ap-southeast-2",
            standing: Standing::ReplicaNeverActivated,
            custom: true,
            health_check_id: "",
        },
        RoutingCase {
            case: "a prefix domain failing over to a replica nothing activated",
            domain: "fo-prefix-never-active",
            secondary_region: "eu-central-1",
            standing: Standing::ReplicaNeverActivated,
            custom: false,
            health_check_id: "abcdef01-2345-6789-abcd-ef0123456789",
        },
        RoutingCase {
            case: "a custom domain failing over to a replica a caller deactivated",
            domain: "fo-custom-deactivated",
            secondary_region: "us-west-1",
            standing: Standing::ReplicaDeactivated,
            custom: true,
            health_check_id: "22222222-3333-4444-5555-666666666666",
        },
        RoutingCase {
            case: "a custom domain failing over to an activated replica",
            domain: "fo-custom-activated",
            secondary_region: "us-west-2",
            standing: Standing::ReplicaActivated,
            custom: true,
            health_check_id: "abcdef01-2345-6789-abcd-ef0123456789",
        },
        RoutingCase {
            case: "a custom domain failing over to an activated replica in another partition",
            domain: "fo-custom-activated-gov",
            secondary_region: "us-gov-west-1",
            standing: Standing::ReplicaActivated,
            custom: true,
            health_check_id: "",
        },
        RoutingCase {
            case: "a custom domain failing over to the pool's own Region, where the primary is",
            domain: "fo-custom-primary",
            secondary_region: PRIMARY_REGION,
            standing: Standing::PrimaryRegion,
            custom: true,
            health_check_id: "33333333-4444-5555-6666-777777777777",
        },
    ]
}

impl RoutingCase {
    /// This row's `CreateUserPoolDomain` request: the domain the update then
    /// reconfigures, on the branding version an accepted update moves off.
    fn create_body(&self, user_pool_id: &str) -> Value {
        let mut body = Map::new();
        body.insert("UserPoolId".to_string(), json!(user_pool_id));
        body.insert("Domain".to_string(), json!(self.domain));
        body.insert("ManagedLoginVersion".to_string(), json!(CREATED_VERSION));
        if self.custom {
            body.insert(
                "CustomDomainConfig".to_string(),
                json!({ "CertificateArn": CERTIFICATE }),
            );
        }
        Value::Object(body)
    }

    /// The failover configuration this row submits.
    fn routing(&self) -> Value {
        failover(self.secondary_region, self.health_check_id)
    }
}

/// The stored domain `DescribeUserPoolDomain` renders for `domain`.
async fn describe(router: &MultiServiceRouter, domain: &str) -> Value {
    let read = ok(
        router,
        "DescribeUserPoolDomain",
        &json!({ "Domain": domain }),
    )
    .await;
    read["DomainDescription"].clone()
}

#[tokio::test]
async fn an_update_routes_a_domain_only_to_a_region_the_pool_is_active_in() {
    for case in routing_cases() {
        let label = case.case;
        // Each row gets its own emulator and pool: a pool holds at most one
        // prefix domain and at most one custom domain, and each row arranges its
        // own replica set.
        let router = router();
        let (user_pool_id, _) = pool_in_tier(&router, "failover-routing", None).await;
        case.standing
            .arrange(&router, &user_pool_id, case.secondary_region)
            .await;
        ok(
            &router,
            "CreateUserPoolDomain",
            &case.create_body(&user_pool_id),
        )
        .await;

        let routing = case.routing();
        let mut body = Map::new();
        body.insert("UserPoolId".to_string(), json!(user_pool_id));
        body.insert("Domain".to_string(), json!(case.domain));
        body.insert("ManagedLoginVersion".to_string(), json!(UPDATED_VERSION));
        body.insert("Routing".to_string(), routing.clone());
        let body = Value::Object(body);
        let (status, payload) = call(&router, "UpdateUserPoolDomain", &body).await;

        if case.standing.is_active() {
            assert_eq!(
                status, 200,
                "case {label:?}: a failover to a Region the pool is active in is served, \
                 got {status} with {payload}"
            );
            assert_eq!(
                payload["Routing"], routing,
                "case {label:?}: the update must report the routing in force, got {payload}"
            );
            // The round trip: a later read renders the STORED configuration.
            let stored = describe(&router, case.domain).await;
            assert_eq!(
                stored["Routing"], routing,
                "case {label:?}: the stored routing must be the submitted one, got {stored}"
            );
            assert_eq!(
                stored["ManagedLoginVersion"],
                json!(UPDATED_VERSION),
                "case {label:?}: an accepted update also applies its branding version, \
                 got {stored}"
            );
            continue;
        }

        assert_eq!(
            (status, error_code(&payload)),
            (400, "InvalidParameterException"),
            "case {label:?}: a failover to an inactive Region is a 400 \
             InvalidParameterException, got {status} with {payload}"
        );
        let expected = region_not_active(case.secondary_region);
        assert_eq!(
            error_message(&payload),
            expected,
            "case {label:?}: expected {expected:?}, got {payload}"
        );

        // The refusal applied nothing: the domain keeps the branding version it
        // was created on and carries no routing at all.
        let stored = describe(&router, case.domain).await;
        assert_eq!(
            stored["ManagedLoginVersion"],
            json!(CREATED_VERSION),
            "case {label:?}: a refused update leaves the branding version alone, got {stored}"
        );
        assert!(
            stored.get("Routing").is_none(),
            "case {label:?}: a refused update stores no routing, got {stored}"
        );

        // The identical update WITHOUT the routing is served, so the Region the
        // routing named is the only thing that was wrong with it.
        let without_routing = ok(
            &router,
            "UpdateUserPoolDomain",
            &json!({
                "UserPoolId": user_pool_id,
                "Domain": case.domain,
                "ManagedLoginVersion": UPDATED_VERSION,
            }),
        )
        .await;
        assert_eq!(
            without_routing["ManagedLoginVersion"],
            json!(UPDATED_VERSION),
            "case {label:?}: the same update without routing is served, got {without_routing}"
        );
    }
}

#[tokio::test]
async fn a_create_stores_a_routing_only_for_a_region_the_pool_is_active_in() {
    // The same rule on the operation that FIRST writes a domain's routing: the
    // Region is judged against the pool's active Regions, and a create that
    // names an inactive one stores no domain at all.
    for case in routing_cases().into_iter().filter(|case| case.custom) {
        let label = case.case;
        let router = router();
        let (user_pool_id, _) = pool_in_tier(&router, "failover-routing-create", None).await;
        case.standing
            .arrange(&router, &user_pool_id, case.secondary_region)
            .await;

        let routing = case.routing();
        let mut body = case
            .create_body(&user_pool_id)
            .as_object()
            .expect("the create request is an object")
            .clone();
        body.insert("Routing".to_string(), routing.clone());
        let body = Value::Object(body);
        let (status, payload) = call(&router, "CreateUserPoolDomain", &body).await;

        if case.standing.is_active() {
            assert_eq!(
                status, 200,
                "case {label:?}: a create routing to an active Region is served, \
                 got {status} with {payload}"
            );
            let stored = describe(&router, case.domain).await;
            assert_eq!(
                stored["Routing"], routing,
                "case {label:?}: the created domain stores the routing it was given, got {stored}"
            );
            continue;
        }

        assert_eq!(
            (status, error_code(&payload)),
            (400, "InvalidParameterException"),
            "case {label:?}: a create routing to an inactive Region is a 400 \
             InvalidParameterException, got {status} with {payload}"
        );
        let expected = region_not_active(case.secondary_region);
        assert_eq!(
            error_message(&payload),
            expected,
            "case {label:?}: expected {expected:?}, got {payload}"
        );
        let (read_status, read) = call(
            &router,
            "DescribeUserPoolDomain",
            &json!({ "Domain": case.domain }),
        )
        .await;
        assert_eq!(
            (read_status, read["DomainDescription"].clone()),
            (200, json!({})),
            "case {label:?}: a refused create stores no domain, got {read}"
        );
    }
}

#[tokio::test]
async fn activating_a_replica_is_what_opens_a_region_to_a_failover() {
    // The rule reads the pool's CURRENT replica set, so the same request that
    // was refused is served once the Region it names reports ACTIVE, and refused
    // again once that replica is deactivated.
    let router = router();
    let (user_pool_id, _) = pool_in_tier(&router, "failover-routing-sequence", None).await;
    let region = "eu-west-2";
    let domain = "fo-sequence-custom";
    ok(
        &router,
        "CreateUserPoolDomain",
        &json!({
            "UserPoolId": user_pool_id,
            "Domain": domain,
            "ManagedLoginVersion": CREATED_VERSION,
            "CustomDomainConfig": { "CertificateArn": CERTIFICATE },
        }),
    )
    .await;
    let routing = failover(region, "44444444-5555-6666-7777-888888888888");
    let update = json!({
        "UserPoolId": user_pool_id,
        "Domain": domain,
        "Routing": routing,
    });

    // (case, the standing to put the Region in first, whether the update is then
    // served)
    for (label, standing, served) in [
        ("before anything is replicated there", Standing::NoReplica, false),
        (
            "with a replica that was never activated",
            Standing::ReplicaNeverActivated,
            false,
        ),
        (
            "once that replica is activated",
            Standing::ReplicaActivated,
            true,
        ),
        (
            "once it is deactivated again",
            Standing::ReplicaDeactivated,
            false,
        ),
    ] {
        // `ReplicaNeverActivated` creates the replica; the later rows only move
        // the status of the replica that already exists.
        match standing {
            Standing::ReplicaNeverActivated => {
                standing.arrange(&router, &user_pool_id, region).await;
            }
            Standing::ReplicaActivated | Standing::ReplicaDeactivated => {
                let status = if standing == Standing::ReplicaActivated {
                    REPLICA_STATUS_ACTIVE
                } else {
                    REPLICA_STATUS_INACTIVE
                };
                ok(
                    &router,
                    "UpdateUserPoolReplica",
                    &json!({
                        "UserPoolId": user_pool_id,
                        "RegionName": region,
                        "Status": status,
                    }),
                )
                .await;
            }
            Standing::NoReplica | Standing::PrimaryRegion => {}
        }

        let (status, payload) = call(&router, "UpdateUserPoolDomain", &update).await;
        if served {
            assert_eq!(
                (status, payload["Routing"].clone()),
                (200, routing.clone()),
                "case {label:?}: the failover must be served, got {status} with {payload}"
            );
        } else {
            let expected = region_not_active(region);
            assert_eq!(
                (status, error_code(&payload), error_message(&payload)),
                (400, "InvalidParameterException", expected.as_str()),
                "case {label:?}: expected {expected:?}, got {status} with {payload}"
            );
        }
    }
}
