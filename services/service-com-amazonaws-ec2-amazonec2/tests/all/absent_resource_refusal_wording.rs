// SPDX-License-Identifier: CC0-1.0

//! What this service answers for a resource that is NOT THERE, over the wire it speaks
//! (`ec2Query`, through the crate's shared [`super::ec2_query`] harness).
//!
//! The rules under test:
//!
//! 1. A Client VPN endpoint whose take-down has COMPLETED no longer exists: a delete moves it
//!    to `deleting` and the clock owes it `deleted`
//!    (`ClientVpnEndpointStatusCode`), and from the instant that move falls due every request
//!    that names the id is refused `InvalidClientVpnEndpointId.NotFound` — `Endpoint <id> does
//!    not exist` — rather than reported as a delete of something that is not there. That is
//!    the reading this crate already has of an IPAM resource discovery on its way out
//!    (`crate::ops::modify_ipam_resource_discovery`), applied to the resource this surface
//!    takes down.
//! 2. `RevokeClientVpnIngress` for a grant the endpoint does not hold is refused
//!    `InvalidClientVpnEndpointAuthorizationRuleNotFound` with EC2's own sentence for that
//!    class — `Specified rule does not exist or cannot be deleted` — which is invariant: it
//!    names neither the network nor the endpoint, whatever the request asked to revoke.
//! 3. A well-formed `IpamResourceDiscoveryId` the account holds no discovery for is refused
//!    `InvalidIpamResourceDiscoveryId.NotFound` in the sentence the OPERATION that resolved it
//!    words that absence with: `The ipam-resource-discovery ID '<id>' does not exist` from the
//!    operations that mutate a discovery or read through one, and `The IPAM resource discovery
//!    (<id>) does not exist.` from `DescribeIpamResourceDiscoveries`.
//!
//! The rows differ along what the rules generalise over: the state the endpoint was in before
//! it was taken down and WHICH operation names the gone id (rule 1), how the grant is absent —
//! a network no rule covers, a group that network is not granted to, every group where only
//! one group's rule exists, and a rule already revoked (rule 2), and which operation resolves
//! the discovery id and how long that id is (rule 3).

use std::time::{Duration, Instant};

use ec2::ops::types::{ClientVpnEndpoint, ClientVpnEndpointStatus};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, CLIENT_VPN_ENDPOINT_STATUS_DELETING,
    CLIENT_VPN_ENDPOINT_STATUS_PENDING_ASSOCIATE,
    INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_RULE_NOT_FOUND,
    INVALID_CLIENT_VPN_ENDPOINT_ID_NOT_FOUND, INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message};
use super::wire::{param, Param};

/// The Region every call here is signed for. The Client VPN and IPAM stores are per account
/// rather than per Region, so the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// The deadline every poll below gives up at, and how often it looks again. Generous: what is
/// waited for is the CONDITION a clock-owed move settles into, so nothing here depends on how
/// fast the host runs — all the deadline bounds is a hang.
const POLL_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The fifth state `ClientVpnEndpointStatusCode` declares, which a Transit Gateway-based
/// endpoint waits in: "the Client VPN endpoint has been created with a Transit Gateway
/// configuration and is waiting for the Transit Gateway attachment to be accepted"
/// (`ClientVpnEndpointStatus$Code`).
const CLIENT_VPN_ENDPOINT_STATUS_PENDING: &str = "pending";

/// Write one Client VPN endpoint in the state `status` names, the way
/// `CreateClientVpnEndpoint` and the moves that follow it leave one, and answer its id.
fn seed_endpoint(engine: &engine::InMemoryEngine, description: &str, status: &str) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_endpoint(ClientVpnEndpoint {
            description: Some(description.to_string()),
            client_cidr_block: Some("10.100.0.0/22".to_string()),
            vpc_id: Some("vpc-00000000000000001".to_string()),
            status: Some(ClientVpnEndpointStatus {
                code: Some(status.to_string()),
                message: None,
            }),
            ..Default::default()
        })
        .expect("the store must take the Client VPN endpoint")
}

/// Take `endpoint_id` down and look again until the describe no longer finds it, answering
/// what that last describe said.
async fn take_down(router: &MultiServiceRouter, case: &str, endpoint_id: &str) -> (u16, String) {
    let (status, body) = call(
        router,
        REGION,
        "DeleteClientVpnEndpoint",
        &[param("ClientVpnEndpointId", endpoint_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the delete must be served, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "code").as_deref(),
        Some(CLIENT_VPN_ENDPOINT_STATUS_DELETING),
        "case {case:?}: the delete must answer {CLIENT_VPN_ENDPOINT_STATUS_DELETING:?}, got {body}"
    );
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let answered = call(
            router,
            REGION,
            "DescribeClientVpnEndpoints",
            &[param("ClientVpnEndpointId.1", endpoint_id)],
        )
        .await;
        if answered.0 != 200 || Instant::now() >= deadline {
            return answered;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Every operation of this surface that names a Client VPN endpoint by id, with the other
/// members it needs: `(action, the fields beside the endpoint id, the field the id arrives
/// in)`.
fn endpoint_id_operations() -> Vec<(&'static str, Vec<Param>, &'static str)> {
    vec![
        ("DeleteClientVpnEndpoint", Vec::new(), "ClientVpnEndpointId"),
        (
            "DescribeClientVpnEndpoints",
            Vec::new(),
            "ClientVpnEndpointId.1",
        ),
        ("ModifyClientVpnEndpoint", Vec::new(), "ClientVpnEndpointId"),
        (
            "AuthorizeClientVpnIngress",
            vec![
                param("TargetNetworkCidr", "10.5.0.0/16"),
                param("AuthorizeAllGroups", "true"),
            ],
            "ClientVpnEndpointId",
        ),
        (
            "RevokeClientVpnIngress",
            vec![
                param("TargetNetworkCidr", "10.5.0.0/16"),
                param("RevokeAllGroups", "true"),
            ],
            "ClientVpnEndpointId",
        ),
        (
            "DescribeClientVpnAuthorizationRules",
            Vec::new(),
            "ClientVpnEndpointId",
        ),
        (
            "DescribeClientVpnRoutes",
            Vec::new(),
            "ClientVpnEndpointId",
        ),
        (
            "DescribeClientVpnTargetNetworks",
            Vec::new(),
            "ClientVpnEndpointId",
        ),
        (
            "ExportClientVpnClientConfiguration",
            Vec::new(),
            "ClientVpnEndpointId",
        ),
    ]
}

#[tokio::test]
async fn an_endpoint_whose_take_down_has_completed_is_refused_as_absent() {
    // The states an endpoint can be reached in before one takes it down, from the states
    // `ClientVpnEndpointStatusCode` declares for an endpoint nothing is associated with.
    for (case, held) in [
        (
            "an endpoint with no target network associated yet",
            CLIENT_VPN_ENDPOINT_STATUS_PENDING_ASSOCIATE,
        ),
        (
            "an endpoint waiting for a Transit Gateway attachment",
            CLIENT_VPN_ENDPOINT_STATUS_PENDING,
        ),
    ] {
        let (router, engine) = super::ec2_query::emulator();
        let endpoint = seed_endpoint(&engine, case, held);
        // A second endpoint nobody deletes: what the account still holds is untouched by the
        // take-down of the first one.
        let kept = seed_endpoint(&engine, "the endpoint nobody deletes", held);

        let (status, body) = take_down(&router, case, &endpoint).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the settled take-down must leave no endpoint to describe, got \
             {status} with body {body}"
        );

        let expected = format!("Endpoint {endpoint} does not exist");
        for (action, fields, id_field) in endpoint_id_operations() {
            let case = format!("{case} read back through {action}");
            let mut params = vec![param(id_field, &endpoint)];
            params.extend_from_slice(&fields);
            let (status, body) = call(&router, REGION, action, &params).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {action}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, INVALID_CLIENT_VPN_ENDPOINT_ID_NOT_FOUND,
                "case {case:?}: expected {INVALID_CLIENT_VPN_ENDPOINT_ID_NOT_FOUND:?}, got \
                 {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal {expected:?}, got {message:?}"
            );
        }

        // The endpoint nobody named is still there, in the state it was seeded in: the
        // take-down removed the ONE endpoint it was asked for.
        let (status, body) = call(
            &router,
            REGION,
            "DescribeClientVpnEndpoints",
            &[param("ClientVpnEndpointId.1", &kept)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the endpoint nobody deleted must still be reported, got {status} \
             with body {body}"
        );
        assert_eq!(
            element(&body, "code").as_deref(),
            Some(held),
            "case {case:?}: expected {kept} to still hold {held:?}, got {body}"
        );
    }
}

#[tokio::test]
async fn revoking_a_grant_the_endpoint_does_not_hold_is_refused_in_aws_invariant_words() {
    // Fixed text, the whole sentence: AWS names neither the network nor the endpoint, so
    // every row below expects this one string.
    const RULE_NOT_FOUND_MESSAGE: &str = "Specified rule does not exist or cannot be deleted";

    let (router, engine) = super::ec2_query::emulator();
    let endpoint = seed_endpoint(
        &engine,
        "the endpoint the grants are on",
        CLIENT_VPN_ENDPOINT_STATUS_PENDING_ASSOCIATE,
    );

    // Two grants the endpoint really holds: one for every client, and one for a single group
    // of another network — so each row below is the ABSENCE of a grant rather than an
    // endpoint with nothing on it.
    for fields in [
        vec![
            param("TargetNetworkCidr", "10.1.0.0/16"),
            param("AuthorizeAllGroups", "true"),
        ],
        vec![
            param("TargetNetworkCidr", "10.2.0.0/16"),
            param("AccessGroupId", "engineering"),
        ],
    ] {
        let mut params = vec![param("ClientVpnEndpointId", &endpoint)];
        params.extend_from_slice(&fields);
        let (status, body) = call(&router, REGION, "AuthorizeClientVpnIngress", &params).await;
        assert_eq!(
            status, 200,
            "seeding a grant must be served, got {status} with body {body}"
        );
    }

    // The grant that IS there, revoked — which makes the last row below a rule that existed a
    // moment ago.
    let (status, body) = call(
        &router,
        REGION,
        "RevokeClientVpnIngress",
        &[
            param("ClientVpnEndpointId", &endpoint),
            param("TargetNetworkCidr", "10.1.0.0/16"),
            param("RevokeAllGroups", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "the revoke of a grant the endpoint holds must be served, got {status} with body {body}"
    );

    for (case, fields) in [
        (
            "a network no rule covers",
            vec![
                param("TargetNetworkCidr", "10.9.0.0/16"),
                param("RevokeAllGroups", "true"),
            ],
        ),
        (
            "a group the network is not granted to",
            vec![
                param("TargetNetworkCidr", "10.2.0.0/16"),
                param("AccessGroupId", "finance"),
            ],
        ),
        (
            "every group, where only one group's rule exists",
            vec![
                param("TargetNetworkCidr", "10.2.0.0/16"),
                param("RevokeAllGroups", "true"),
            ],
        ),
        (
            "the rule just revoked",
            vec![
                param("TargetNetworkCidr", "10.1.0.0/16"),
                param("RevokeAllGroups", "true"),
            ],
        ),
    ] {
        let mut params = vec![param("ClientVpnEndpointId", &endpoint)];
        params.extend_from_slice(&fields);
        let (status, body) = call(&router, REGION, "RevokeClientVpnIngress", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_RULE_NOT_FOUND,
            "case {case:?}: expected \
             {INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_RULE_NOT_FOUND:?}, got {code:?} in \
             {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message, RULE_NOT_FOUND_MESSAGE,
            "case {case:?}: expected the refusal {RULE_NOT_FOUND_MESSAGE:?}, got {message:?}"
        );
        assert!(
            !message.contains(&endpoint) && !message.contains("10."),
            "case {case:?}: the sentence is invariant, so it names neither the endpoint nor \
             the network, got {message:?}"
        );
    }
}

/// Every operation of this surface that resolves an `IpamResourceDiscoveryId` and words an
/// absent one by quoting the id after its id-type token, with the other members it needs:
/// `(action, the fields beside the discovery id, the field the id arrives in)`.
///
/// `DescribeIpamResourceDiscoveries` is NOT among them: the describe words the same absence as
/// "The IPAM resource discovery (<id>) does not exist.", asserted on its own below, because
/// which sentence a refusal carries is a fact of the operation that raises it.
fn discovery_id_operations() -> Vec<(&'static str, Vec<Param>, &'static str)> {
    vec![
        (
            "ModifyIpamResourceDiscovery",
            Vec::new(),
            "IpamResourceDiscoveryId",
        ),
        (
            "DeleteIpamResourceDiscovery",
            Vec::new(),
            "IpamResourceDiscoveryId",
        ),
        (
            "GetIpamDiscoveredAccounts",
            vec![param("DiscoveryRegion", REGION)],
            "IpamResourceDiscoveryId",
        ),
        (
            "GetIpamDiscoveredPublicAddresses",
            vec![param("AddressRegion", REGION)],
            "IpamResourceDiscoveryId",
        ),
    ]
}

#[tokio::test]
async fn an_absent_ipam_resource_discovery_is_refused_in_aws_words() {
    let (router, _engine) = super::ec2_query::emulator();

    // A discovery the account really holds, so what the rows below name is ABSENCE rather
    // than a surface that resolves nothing.
    let (status, body) = call(&router, REGION, "CreateIpamResourceDiscovery", &[]).await;
    assert_eq!(
        status, 200,
        "the create must be served, got {status} with body {body}"
    );
    let held = element(&body, "ipamResourceDiscoveryId")
        .unwrap_or_else(|| panic!("the create must report the discovery it minted, got {body}"));
    let (status, body) = call(
        &router,
        REGION,
        "DescribeIpamResourceDiscoveries",
        &[param("IpamResourceDiscoveryId.1", &held)],
    )
    .await;
    assert_eq!(
        status, 200,
        "the discovery the account holds must be reported, got {status} with body {body}"
    );

    // Three ids of this resource's own form that the account holds nothing under: the
    // all-zero one, the 17-hex-digit length EC2 mints ids at, and a shorter run of hex
    // digits — the id length is not part of what makes a value readable here, so each is
    // looked up and each is absent.
    for absent in [
        "ipam-res-disco-0000000000000000",
        "ipam-res-disco-0a1b2c3d4e5f60718",
        "ipam-res-disco-0a1b2c3d",
    ] {
        // The describe's own wording: the resource named in prose, the id parenthesised, the
        // sentence closed by a period.
        let described = format!("The IPAM resource discovery ({absent}) does not exist.");
        let case = format!("{absent} named by DescribeIpamResourceDiscoveries");
        let (status, body) = call(
            &router,
            REGION,
            "DescribeIpamResourceDiscoveries",
            &[param("IpamResourceDiscoveryId.1", absent)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
            "case {case:?}: expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND:?}, got \
             {code:?} in {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message, described,
            "case {case:?}: expected the refusal {described:?}, got {message:?}"
        );

        let expected = format!("The ipam-resource-discovery ID '{absent}' does not exist");
        for (action, fields, id_field) in discovery_id_operations() {
            let case = format!("{absent} named by {action}");
            let mut params = vec![param(id_field, absent)];
            params.extend_from_slice(&fields);
            let (status, body) = call(&router, REGION, action, &params).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {action}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND,
                "case {case:?}: expected {INVALID_IPAM_RESOURCE_DISCOVERY_ID_NOT_FOUND:?}, got \
                 {code:?} in {body}"
            );
            let message = error_message(&body);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal {expected:?}, got {message:?}"
            );
        }
    }

    // And the discovery the account holds is still there: the refusals wrote nothing.
    let (status, body) = call(
        &router,
        REGION,
        "DescribeIpamResourceDiscoveries",
        &[param("IpamResourceDiscoveryId.1", &held)],
    )
    .await;
    assert_eq!(
        status, 200,
        "the discovery the account holds must still be reported, got {status} with body {body}"
    );
}
