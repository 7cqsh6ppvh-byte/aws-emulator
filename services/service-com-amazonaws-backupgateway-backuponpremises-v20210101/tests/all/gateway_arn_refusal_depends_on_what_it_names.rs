// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for ONE rule: a well-formed `gateway/<id>` ARN of this endpoint that
//! names no gateway the store holds is refused for WHAT THE MEMBER THAT CARRIED IT IS, and
//! for nothing else.
//!
//! * Where the ARN names the resource the call reads, writes or acts on, the gateway is a
//!   resource the operation looked for and missed: the modelled `ResourceNotFoundException`
//!   at HTTP 400 with `ErrorCode` `GatewayNotFound` and the fixed sentence for that kind —
//!   the same answer whichever operation resolved it, the tagging operations that take any
//!   of this service's resources in one member included.
//! * Where the ARN is one PARAMETER of something the caller asked this service to judge —
//!   `TestHypervisorConfiguration`, whose whole request is the configuration under test —
//!   the ARN resolving to nothing makes the REQUEST one this service will not act on: the
//!   common `ValidationException` at HTTP 400 with `ErrorCode` `InvalidParameter` and the
//!   fixed sentence for that condition.
//!
//! So the two answers are never swapped: no operation that acts on the gateway re-tells a
//! missing resource as an invalid parameter, and the connection test is not routed through
//! the missing-gateway refusal the rest of the service gives. That is the half a reader of
//! `crate::state` could get wrong, because the missing-resource refusal is what every
//! operation that RESOLVES a gateway in order to act on it answers with.
//!
//! The exception belongs to the MEMBER and not to the operation: the same connection test
//! answers the service's missing-hypervisor refusal for the end of the configuration it
//! resolves as a resource, and both refusals are facts of the STORE, so the very same calls
//! succeed once the records they needed exist.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the `MultiServiceRouter`,
//! reusing the harness of `gateway_lifecycle`, so what is asserted is the wire behaviour.
//!
//! The tables below span the class: every operation of this service that takes a gateway
//! ARN in a member of its own, crossed with ARNs that differ in how they came to name
//! nothing (never created, created and deleted), in their id's spelling and in their
//! length — including the published maximum of the modelled `GatewayArn`
//! (`@length(min: 50, max: 180)`, `smithy_query(query="shape",shape="GatewayArn")`; the
//! 50-character minimum cannot spell a `gateway/` segment at all, so an ARN that short
//! names no gateway resource and is refused as the invalid resource identifier it is, which
//! `missing_resource_refusal_is_one_answer` covers).

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::gateway_lifecycle::{
    build_engine, build_router, call, create, gateway_count, never_created_arn, Reply,
};
use crate::gateway_server_association::{arn_of, import, message_of};
use crate::hypervisor_configuration_test::store_snapshot;

/// A `Host` the modelled `@length(min: 3, max: 128)` accepts.
const HOST: &str = "198.51.100.90";

/// The three parts of a refusal a client branches on, written out here rather than read off
/// the crate, so what is asserted does not depend on the code under test.
const GATEWAY_NOT_FOUND: &str = "GatewayNotFound";
const GATEWAY_NOT_FOUND_MESSAGE: &str = "The specified gateway was not found.";
const INVALID_PARAMETER: &str = "InvalidParameter";
const INVALID_PARAMETER_MESSAGE: &str = "The specified request contains invalid parameters.";
const HYPERVISOR_NOT_FOUND: &str = "HypervisorNotFound";
const HYPERVISOR_NOT_FOUND_MESSAGE: &str = "The hypervisor is not found.";

/// One refusal, reduced to the four parts this rule is about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Refusal {
    status: u16,
    /// The awsJson error discriminator, namespace stripped.
    shape: Option<String>,
    /// The `ErrorCode` member of the modelled error shape.
    error_code: Option<String>,
    message: String,
}

fn refusal_of(reply: &Reply) -> Refusal {
    Refusal {
        status: reply.status,
        shape: reply.code.clone(),
        error_code: reply.str_at("/ErrorCode").map(str::to_string),
        message: message_of(reply),
    }
}

/// The refusal for a resource this service looked for and missed.
fn not_found(error_code: &str, message: &str) -> Refusal {
    Refusal {
        status: 400,
        shape: Some("ResourceNotFoundException".to_string()),
        error_code: Some(error_code.to_string()),
        message: message.to_string(),
    }
}

/// The refusal for a request whose parameters this service will not act on.
fn invalid_parameters() -> Refusal {
    Refusal {
        status: 400,
        shape: Some("ValidationException".to_string()),
        error_code: Some(INVALID_PARAMETER.to_string()),
        message: INVALID_PARAMETER_MESSAGE.to_string(),
    }
}

/// A `gateway/<id>` ARN of this endpoint of exactly `len` characters, so a length case still
/// names the KIND the member names. The id segment absorbs the length, keeping every
/// character inside the modelled pattern's `[a-zA-Z-0-9]+`.
fn gateway_arn_of_length(len: usize) -> String {
    let prefix = arn_of("gateway", "");
    assert!(
        len > prefix.len(),
        "a {len}-character ARN cannot hold the {}-character prefix",
        prefix.len()
    );
    format!("{prefix}{}", "x".repeat(len - prefix.len()))
}

/// Every operation of this service that takes a gateway ARN in a member of its OWN, with a
/// request body that satisfies every other modelled constraint — so the only thing left for
/// the handler to refuse is that the ARN names no gateway.
///
/// `server` is the ARN of a hypervisor that really exists, so the association's other end
/// resolves and the gateway end is the only one left to refuse. The tagging operations take
/// ANY of this service's resources in one member, spelled `ResourceARN` by `TagResource` and
/// `UntagResource` and `ResourceArn` by `ListTagsForResource`, as this service's model does.
fn requests_carrying_a_gateway_arn(arn: &str, server: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("GetGateway", json!({ "GatewayArn": arn })),
        ("DeleteGateway", json!({ "GatewayArn": arn })),
        (
            "UpdateGatewayInformation",
            json!({ "GatewayArn": arn, "GatewayDisplayName": "renamed" }),
        ),
        ("UpdateGatewaySoftwareNow", json!({ "GatewayArn": arn })),
        (
            "PutMaintenanceStartTime",
            json!({ "GatewayArn": arn, "HourOfDay": 3, "MinuteOfHour": 30 }),
        ),
        (
            "PutBandwidthRateLimitSchedule",
            json!({ "GatewayArn": arn, "BandwidthRateLimitIntervals": [] }),
        ),
        ("GetBandwidthRateLimitSchedule", json!({ "GatewayArn": arn })),
        (
            "DisassociateGatewayFromServer",
            json!({ "GatewayArn": arn }),
        ),
        (
            "AssociateGatewayToServer",
            json!({ "GatewayArn": arn, "ServerArn": server }),
        ),
        (
            "TagResource",
            json!({ "ResourceARN": arn, "Tags": [{ "Key": "env", "Value": "test" }] }),
        ),
        ("ListTagsForResource", json!({ "ResourceArn": arn })),
        (
            "UntagResource",
            json!({ "ResourceARN": arn, "TagKeys": ["env"] }),
        ),
        (
            "TestHypervisorConfiguration",
            json!({ "GatewayArn": arn, "Host": HOST }),
        ),
    ]
}

/// The ONE operation whose gateway ARN is a parameter of the configuration it was asked to
/// test rather than the resource the call is about.
const CONFIGURATION_UNDER_TEST: &str = "TestHypervisorConfiguration";

/// The answer each operation above must give for an ARN that names no gateway.
fn expected_for(operation: &str) -> Refusal {
    if operation == CONFIGURATION_UNDER_TEST {
        invalid_parameters()
    } else {
        not_found(GATEWAY_NOT_FOUND, GATEWAY_NOT_FOUND_MESSAGE)
    }
}

/// The ARNs that name no gateway, each well formed enough to reach a handler rather than the
/// boundary validator, and each differing in how it came to name nothing.
async fn gateway_arns_naming_nothing(router: &MultiServiceRouter) -> Vec<(String, String)> {
    // A gateway that really existed and was deleted: its ARN was minted and served by this
    // service, so no refusal of it can be about the ARN's shape.
    let deleted = create(router, "gw-deleted").await;
    let removed = call(
        router,
        "DeleteGateway",
        &json!({ "GatewayArn": deleted.clone() }),
    )
    .await;
    assert_eq!(
        removed.status, 200,
        "DeleteGateway must answer 200 before its ARN is reused as a missing one, got {} {:?}",
        removed.status, removed.body
    );

    vec![
        (
            "a gateway that was never created".to_string(),
            never_created_arn(),
        ),
        ("a gateway that was deleted".to_string(), deleted),
        (
            "an id this service never minted".to_string(),
            arn_of("gateway", "bgw-notaMintedGatewayId"),
        ),
        (
            "another gateway id".to_string(),
            arn_of("gateway", "bgw-2222222222222222"),
        ),
        (
            "the 180-character maximum".to_string(),
            gateway_arn_of_length(180),
        ),
    ]
}

/// RULE: the refusal for a gateway ARN that names nothing is chosen by what the member that
/// carried it is — the resource the call acts on, or one parameter of a configuration under
/// test — so it is the same for every operation of the first kind and the request refusal
/// for the one operation of the second.
#[tokio::test]
async fn a_gateway_arn_naming_nothing_is_refused_for_what_its_member_is() {
    let engine = build_engine();
    let router = build_router(&engine);

    // A gateway and a hypervisor that really exist, so every refusal below is about the ARN
    // the request carried and not about an empty store.
    let live = create(&router, "gw-live").await;
    let server = import(&router, "hv-live", HOST).await;

    // The scene is complete — including the gateway one row names by its ARN after having
    // deleted it — so what the store holds from here on is what no refusal may touch.
    let arns = gateway_arns_naming_nothing(&router).await;
    let held = gateway_count(&engine);
    let before = store_snapshot(&engine);

    for (case, arn) in arns {
        let mut answers: Vec<(&str, Refusal)> = Vec::new();
        for (operation, body) in requests_carrying_a_gateway_arn(&arn, &server) {
            let reply = call(&router, operation, &body).await;
            let answer = refusal_of(&reply);
            assert_eq!(
                answer,
                expected_for(operation),
                "case {case:?}: {operation} must answer the refusal its member's role \
                 decides, got {answer:?}"
            );
            // The sentence is AWS's fixed text for the condition, so the ARN the caller
            // sent — a request value — may not appear in it.
            assert!(
                !answer.message.contains(arn.as_str()),
                "case {case:?}: {operation} must not echo the ARN the request carried, got \
                 {answer:?}"
            );
            answers.push((operation, answer));
        }

        // Stated as the invariant too, so a wording or shape change that drifts in only
        // SOME of the operations fails here even if the rows above were updated with it: one
        // answer for the operations that act on the gateway, and exactly one operation —
        // the one whose whole request is the configuration under test — refusing the
        // request instead.
        let acting: BTreeSet<&Refusal> = answers
            .iter()
            .filter(|(operation, _)| *operation != CONFIGURATION_UNDER_TEST)
            .map(|(_, answer)| answer)
            .collect();
        assert_eq!(
            acting.len(),
            1,
            "case {case:?}: every operation that acts on the gateway must answer one \
             condition one way, got {acting:?}"
        );
        let refusing_the_request: BTreeSet<&str> = answers
            .iter()
            .filter(|(_, answer)| answer.error_code.as_deref() == Some(INVALID_PARAMETER))
            .map(|(operation, _)| *operation)
            .collect();
        assert_eq!(
            refusing_the_request,
            BTreeSet::from([CONFIGURATION_UNDER_TEST]),
            "case {case:?}: only the operation whose request is the configuration under \
             test may refuse the request itself, got {refusing_the_request:?}"
        );
    }

    // Nothing above wrote: the gateway that exists still reads back, and the store holds
    // exactly the records it held before the refusals.
    let fetched = call(&router, "GetGateway", &json!({ "GatewayArn": live })).await;
    assert_eq!(
        (fetched.status, fetched.str_at("/Gateway/GatewayDisplayName")),
        (200, Some("gw-live")),
        "the gateway that exists must be unchanged after the refusals, got {} {:?}",
        fetched.status,
        fetched.body
    );
    assert_eq!(
        gateway_count(&engine),
        held,
        "no refusal may add or remove a stored gateway"
    );
    assert_eq!(
        store_snapshot(&engine),
        before,
        "no refusal may write anything to the store"
    );
}

/// The exception belongs to the MEMBER, not to the operation: the connection test resolves
/// its hypervisor end as a resource, so for that end it answers the service's one
/// missing-hypervisor refusal — and once both ends resolve, the very same call succeeds. So
/// neither answer is the operation's only one, and neither is a refusal the operation gives
/// whatever the store holds.
#[tokio::test]
async fn the_connection_test_still_states_a_missing_resource_for_the_end_it_resolves() {
    let engine = build_engine();
    let router = build_router(&engine);

    let gateway = create(&router, "gw-under-test").await;
    let hypervisor = import(&router, "hv-under-test", HOST).await;
    assert!(
        !hypervisor.is_empty(),
        "the imported hypervisor must carry an ARN, got {hypervisor:?}"
    );

    // (case, the host asked for, the answer the pair must take)
    let rows: Vec<(&str, String, Option<Refusal>)> = vec![
        (
            "a host no record of this service carries",
            "203.0.113.77".to_string(),
            Some(not_found(HYPERVISOR_NOT_FOUND, HYPERVISOR_NOT_FOUND_MESSAGE)),
        ),
        (
            "another host no record carries",
            "vcenter.absent.example.com".to_string(),
            Some(not_found(HYPERVISOR_NOT_FOUND, HYPERVISOR_NOT_FOUND_MESSAGE)),
        ),
        ("the host a record carries", HOST.to_string(), None),
    ];

    for (case, host, expected) in &rows {
        let reply = call(
            &router,
            CONFIGURATION_UNDER_TEST,
            &json!({ "GatewayArn": gateway.clone(), "Host": host }),
        )
        .await;
        match expected {
            Some(refusal) => {
                let answer = refusal_of(&reply);
                assert_eq!(
                    &answer, refusal,
                    "case {case:?}: the connection test must answer the service's refusal \
                     for the resource it resolved, got {answer:?}"
                );
            }
            None => assert_eq!(
                reply.status, 200,
                "case {case:?}: a configuration this service holds both ends of must pass, \
                 got {} {:?}",
                reply.status, reply.body
            ),
        }
    }

    // And the gateway end: refused as an invalid request while the ARN names nothing, served
    // once it does, so that refusal is a fact of the store too.
    let missing = call(
        &router,
        CONFIGURATION_UNDER_TEST,
        &json!({ "GatewayArn": never_created_arn(), "Host": HOST }),
    )
    .await;
    assert_eq!(
        refusal_of(&missing),
        invalid_parameters(),
        "a gateway ARN naming nothing must refuse the request, got {:?}",
        missing.body
    );
    let served = call(
        &router,
        CONFIGURATION_UNDER_TEST,
        &json!({ "GatewayArn": gateway, "Host": HOST }),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "the same call must pass once the gateway it named exists, got {} {:?}",
        served.status, served.body
    );
}
