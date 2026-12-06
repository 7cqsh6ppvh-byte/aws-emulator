// SPDX-License-Identifier: CC0-1.0

//! How `DeleteInstanceConnectEndpoint` WORDS an id it cannot resolve to an endpoint it could
//! delete — driven over the wire the service actually speaks: `ec2Query`, an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=…`, answered with XML
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! RULE: a delete naming a well-formed EC2 Instance Connect Endpoint id the account holds no
//! endpoint for — one never minted, or one whose deletion this same caller has already taken
//! to `delete-complete` — is refused with HTTP 400,
//! `InvalidInstanceConnectEndpointId.NotFound` and the sentence EC2 words this resource's
//! absence with: the display name AWS publishes the resource under, the id UNQUOTED, and the
//! remedy that follows the verdict — `The Instance Connect Endpoint <id> does not exist. Add
//! an existing Instance Connect Endpoint ID and retry your request.` Everything but the id is
//! fixed text, and the id is the one the REQUEST named.
//!
//! The rows differ along what the rule generalises over: WHY the id resolves to nothing (never
//! minted, or minted and already deleted by this caller), WHICH id form it is (the short and
//! the long form EC2 issues, and a suffix inside the id space that is not hexadecimal), and
//! what else the request carries (`DryRun`). Two endpoints are deleted rather than one, so the
//! id in the refusal is shown to be the one the request named rather than whatever the store
//! deleted last.
//!
//! The same wording over the describe, the modify and the tag plane is
//! [`super::instance_connect_endpoint_unknown_id`]'s subject; this suite is about the delete,
//! and in particular about the SECOND delete of an endpoint whose deletion has completed,
//! which no other suite asks for.

use std::time::Duration;

use ec2::state::{
    INSTANCE_CONNECT_ENDPOINT_STATE_CREATE_COMPLETE as STATE_CREATE_COMPLETE,
    INSTANCE_CONNECT_ENDPOINT_STATE_DELETE_COMPLETE as STATE_DELETE_COMPLETE,
    INSTANCE_CONNECT_ENDPOINT_STATE_DELETE_IN_PROGRESS as STATE_DELETE_IN_PROGRESS,
    INVALID_INSTANCE_CONNECT_ENDPOINT_ID_NOT_FOUND,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message};
use super::wire::{param, Param};

/// The Region every call here is signed for; it only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// How long a wait for a clock-owed transition looks again before it gives up: far more than
/// the service's own span, so a loaded machine cannot turn the wait itself into a failure.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long such a wait pauses between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The sentence the delete answers an id it can resolve no endpoint for: the resource's display
/// name, the id unquoted, and the remedy. Written out here rather than read off the code under
/// test, because the WORDING is what this suite pins.
fn not_found_sentence(id: &str) -> String {
    format!(
        "The Instance Connect Endpoint {id} does not exist. Add an existing Instance \
         Connect Endpoint ID and retry your request."
    )
}

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn op(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = op(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// The `State` `DescribeInstanceConnectEndpoints` reports for the one endpoint `id` names.
async fn reported_state(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let body = ok(
        case,
        router,
        "DescribeInstanceConnectEndpoints",
        &[param("InstanceConnectEndpointId.1", id)],
    )
    .await;
    let mut states = elements(&body, "state");
    assert_eq!(
        states.len(),
        1,
        "case {case:?}: expected exactly one endpoint reported for {id}, got {body}"
    );
    states.remove(0)
}

/// Wait until the endpoint `id` reports `state` — the CONDITION is what is waited for, by
/// looking again until it holds or [`POLL_DEADLINE`] passes, so nothing here depends on how
/// fast the host runs.
async fn awaiting_state(router: &MultiServiceRouter, case: &str, id: &str, state: &str) {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        let reported = reported_state(router, case, id).await;
        if reported == state {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected {id} to reach {state}, it stayed {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE: every delete that can resolve no endpoint of the account — whatever the id's
/// provenance or form — is refused 400 `InvalidInstanceConnectEndpointId.NotFound` with the
/// resource's own sentence, naming the id the request carried.
#[tokio::test]
async fn a_delete_that_resolves_no_endpoint_is_refused_in_the_resources_own_wording() {
    let (router, _engine) = super::ec2_query::emulator();

    // The network the endpoints are created into, through the operations that own it.
    let case = "the fixture network";
    let vpc = ok(case, &router, "CreateVpc", &[param("CidrBlock", "10.72.0.0/16")]).await;
    let vpc_id = member(case, &vpc, "vpcId");
    let subnet = ok(
        case,
        &router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", "10.72.1.0/24")],
    )
    .await;
    let subnet_id = member(case, &subnet, "subnetId");

    // Two endpoints, each taken all the way through its own deletion: both creations are
    // asked for before either is waited for, so the two clock-owed spans overlap rather than
    // run one after the other.
    let created: Vec<(&str, String)> = {
        let mut minted = Vec::new();
        for which in ["the first endpoint", "the second endpoint"] {
            let body = ok(
                which,
                &router,
                "CreateInstanceConnectEndpoint",
                &[param("SubnetId", &subnet_id)],
            )
            .await;
            minted.push((which, member(which, &body, "instanceConnectEndpointId")));
        }
        minted
    };
    for (which, id) in &created {
        awaiting_state(&router, which, id, STATE_CREATE_COMPLETE).await;
    }
    for (which, id) in &created {
        let body = ok(
            which,
            &router,
            "DeleteInstanceConnectEndpoint",
            &[param("InstanceConnectEndpointId", id)],
        )
        .await;
        let state = member(which, &body, "state");
        assert_eq!(
            state, STATE_DELETE_IN_PROGRESS,
            "case {which:?}: the first delete of {id} must start its deletion, got {state:?} \
             with body {body}"
        );
    }
    for (which, id) in &created {
        awaiting_state(&router, which, id, STATE_DELETE_COMPLETE).await;
    }

    // (why this id resolves to no endpoint, the fields the request carries)
    let mut rows: Vec<(String, Vec<Param>)> = vec![
        (
            "a short id no endpoint of the account has".to_string(),
            vec![param("InstanceConnectEndpointId", "eice-0a1b2c3d")],
        ),
        (
            "a long id no endpoint of the account has".to_string(),
            vec![param("InstanceConnectEndpointId", "eice-0000000000000ffff")],
        ),
        (
            // Inside this id space — the prefix and lowercase alphanumeric characters — so it
            // is looked up and reported absent rather than unreadable.
            "an id inside the id space whose suffix is not hexadecimal".to_string(),
            vec![param("InstanceConnectEndpointId", "eice-zzzzzzzz")],
        ),
    ];
    for (which, id) in &created {
        rows.push((
            format!("{which}, already taken to {STATE_DELETE_COMPLETE}"),
            vec![param("InstanceConnectEndpointId", id)],
        ));
        // `DryRun` asks whether the delete WOULD have worked: one that would have been
        // refused is refused with that reason, so the wording is the same.
        rows.push((
            format!("{which} under a dry run, already taken to {STATE_DELETE_COMPLETE}"),
            vec![
                param("InstanceConnectEndpointId", id),
                param("DryRun", "true"),
            ],
        ));
    }

    for (case, params) in rows {
        let named = params
            .iter()
            .find(|(key, _)| key == "InstanceConnectEndpointId")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        let (status, body) = op(&router, "DeleteInstanceConnectEndpoint", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_INSTANCE_CONNECT_ENDPOINT_ID_NOT_FOUND,
            "case {case:?}: expected the code \
             {INVALID_INSTANCE_CONNECT_ENDPOINT_ID_NOT_FOUND}, got {code:?} with body {body}"
        );
        let expected = not_found_sentence(&named);
        let actual = error_message(&body);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the message {expected:?}, got {actual:?}"
        );
    }

    // A refused delete changed nothing a later caller sees: each endpoint is still exactly
    // where its own deletion left it.
    for (which, id) in &created {
        let state = reported_state(&router, which, id).await;
        assert_eq!(
            state, STATE_DELETE_COMPLETE,
            "case {which:?}: a refused delete must leave {id} as the deletion left it, \
             got {state:?}"
        );
    }
}
