// SPDX-License-Identifier: CC0-1.0

//! Source endpoints, end to end over HTTP: `/v1/sourceEndpoint` and `/v1/sourceEndpoints`.
//!
//! The rule the cases below pin: a source endpoint is a RESOURCE this service stores, and
//! every member any of its operations reports is computed from that one record — the kind of
//! endpoint from the variant of the `SourceEndpointConfiguration` it was registered with, the
//! name and the protocol from inside that configuration, and everything about a router output
//! it projects from the router output's OWN record. So the register, the two reads, the listing
//! and the update agree member for member, and a register is readable afterwards exactly as it
//! answered.
//!
//! The rows vary what that rule generalises over: which configuration variant (and so which
//! source type and associated resource) the endpoint carries, which of the four protocols a
//! STANDARD one is configured with, whether that protocol names an encryption secret, whether
//! the request names a description, a Region and tags, and how many endpoints the store holds
//! beside the one under test.
//!
//! Every call travels the whole request path (routing, restJson1 deserialization, constraint
//! validation, handler, serialization) through the harness [`crate::flow_lifecycle::Emulator`].
//! The union payloads are built with the helper `router_input_restart` owns, so a body keys
//! each union member both ways and the rows do not depend on which key the codec matches.
//!
//! Nothing here waits on the wall clock: a change the store OWES is made due by rewriting the
//! instant it falls due at, which is the same way the router suites read a settled state.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use service_com_amazonaws_mediaconnect_mediaconnect::state as mc;

use crate::flow_lifecycle::{Emulator, REGION};
use crate::router_input_restart::{union, union_member};
use crate::router_outputs::minted_network_interface;

/// Far enough behind that a change the store owes is certainly due — the instant a reader
/// compares against, written onto the record instead of waited out.
const DUE_A_WHILE_AGO: Duration = Duration::from_secs(600);

/// An ARN satisfying the modelled `SourceEndpointArn` pattern that no register minted, so no
/// store holds a source endpoint for it.
const UNKNOWN_SOURCE_ENDPOINT_ARN: &str =
    "arn:aws:mediaconnect:us-east-1:000000000000:sourceEndpoint:ffffffffffff";

/// An ARN satisfying the modelled `RouterOutputArn` pattern that no create minted.
const UNKNOWN_ROUTER_OUTPUT_ARN: &str =
    "arn:aws:mediaconnect:us-east-1:000000000000:routerOutput:ffffffffffff";

/// A Secrets Manager secret ARN, for the SRT protocol configurations that name one.
const SECRET_ARN: &str = "arn:aws:secretsmanager:us-east-1:000000000000:secret:srt-passphrase";

/// RegisterSourceEndpoint (`POST /v1/sourceEndpoint`).
async fn register_source_endpoint(emulator: &Emulator, body: Value) -> (u16, Option<String>, Value) {
    emulator.send("POST", "/v1/sourceEndpoint", Some(body)).await
}

/// GetSourceEndpoint (`GET /v1/sourceEndpoint/{Arn}`).
async fn get_source_endpoint(emulator: &Emulator, arn: &str) -> (u16, Option<String>, Value) {
    emulator
        .send("GET", &format!("/v1/sourceEndpoint/{arn}"), None)
        .await
}

/// UpdateSourceEndpoint (`PUT /v1/sourceEndpoint/{Arn}`).
async fn update_source_endpoint(
    emulator: &Emulator,
    arn: &str,
    body: Value,
) -> (u16, Option<String>, Value) {
    emulator
        .send("PUT", &format!("/v1/sourceEndpoint/{arn}"), Some(body))
        .await
}

/// DeregisterSourceEndpoint (`DELETE /v1/sourceEndpoint/{Arn}`).
async fn deregister_source_endpoint(emulator: &Emulator, arn: &str) -> (u16, Option<String>, Value) {
    emulator
        .send("DELETE", &format!("/v1/sourceEndpoint/{arn}"), None)
        .await
}

/// BatchGetSourceEndpoint binds its `Arns` member to the `arns` query parameter, one parameter
/// per ARN (`GET /v1/sourceEndpoints`).
async fn batch_get_source_endpoints(
    emulator: &Emulator,
    arns: &[&str],
) -> (u16, Option<String>, Value) {
    let query = arns
        .iter()
        .map(|arn| format!("arns={arn}"))
        .collect::<Vec<String>>()
        .join("&");
    emulator
        .send("GET", &format!("/v1/sourceEndpoints?{query}"), None)
        .await
}

/// ListSourceEndpoints (`POST /v1/sourceEndpoints`), whose `MaxResults` and `NextToken` are
/// query parameters and whose `Filters` are the body.
async fn list_source_endpoints(
    emulator: &Emulator,
    query: &str,
    body: Value,
) -> (u16, Option<String>, Value) {
    let uri = if query.is_empty() {
        "/v1/sourceEndpoints".to_string()
    } else {
        format!("/v1/sourceEndpoints?{query}")
    };
    emulator.send("POST", &uri, Some(body)).await
}

/// One STANDARD source endpoint configuration over the protocol `protocol_configuration`,
/// reachable from a public network.
fn standard(name: &str, protocol_member: &str, protocol_json: &str, protocol: Value) -> Value {
    union(
        "Standard",
        "standard",
        json!({
            "name": name,
            "sourceNetworkingConfiguration": union(
                "Public",
                "public",
                json!({ "sourceAllowRules": [{ "cidr": "203.0.113.0/24" }] }),
            ),
            "protocolConfiguration": union(protocol_member, protocol_json, protocol),
        }),
    )
}

/// Mint one router output over the wire and answer `(ARN, name)` — the resource a ROUTER
/// OUTPUT source endpoint projects, so the suite reads the endpoint's associated details
/// against the output's own record.
async fn minted_router_output(emulator: &Emulator, name: &str) -> (String, String) {
    let interface_arn = minted_network_interface(emulator, &format!("rni-{name}")).await;
    let body = json!({
        "name": name,
        "configuration": union(
            "Standard",
            "standard",
            json!({
                "networkInterfaceArn": interface_arn,
                "protocolConfiguration": union(
                    "Rtp",
                    "rtp",
                    json!({ "destinationAddress": "198.51.100.10", "destinationPort": 5004 }),
                ),
            }),
        ),
        "maximumBitrate": 20_000_000i64,
        "routingScope": "REGIONAL",
        "tier": "OUTPUT_20",
    });
    let (status, code, created) = emulator.send("POST", "/v1/routerOutput", Some(body)).await;
    assert_eq!(
        (status, code.as_deref()),
        (201, None),
        "CreateRouterOutput expected 201 for {name:?}, got {status} {code:?}: {created}"
    );
    let arn = created["routerOutput"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("the minted router output carries its ARN: {created}"))
        .to_string();
    (arn, name.to_string())
}

/// Make the registration change the store owes `arn` due, without waiting for it: the record
/// holds the instant it falls due at, so moving that instant into the past is what a reader
/// then materialises.
fn make_registration_due(emulator: &Emulator, arn: &str) {
    let state = emulator
        .engine
        .state::<mc::ComAmazonawsMediaconnectMediaconnectState>();
    let mut store = state.lock();
    let endpoint = store
        .source_endpoints
        .get_mut(arn)
        .expect("the store holds the source endpoint under test");
    if let Some(pending) = endpoint.pending_registration.as_mut() {
        pending.due_at = SystemTime::now() - DUE_A_WHILE_AGO;
    }
}

/// Make the removal a deregistration owes `arn` due. See [`make_registration_due`].
fn make_removal_due(emulator: &Emulator, arn: &str) {
    let state = emulator
        .engine
        .state::<mc::ComAmazonawsMediaconnectMediaconnectState>();
    let mut store = state.lock();
    let endpoint = store
        .source_endpoints
        .get_mut(arn)
        .expect("the store holds the source endpoint under test");
    endpoint.removal_due_at = Some(SystemTime::now() - DUE_A_WHILE_AGO);
}

/// One row of [`registration_rows`]: the case name, the request body, the `SourceType` the
/// endpoint must report, the `Name` it must report and the `EncryptionType` it must report.
type RegistrationRow = (
    &'static str,
    Value,
    &'static str,
    String,
    Option<&'static str>,
);

/// The rows the registration case spans: one per configuration variant, and one per protocol a
/// STANDARD configuration admits (`SourceEndpointProtocol`: RTP | RIST | SRT_CALLER |
/// SRT_LISTENER, written out here rather than read from the crate so a bug in the crate's own
/// encoding of that catalog cannot hide), with and without the encryption secret the SRT
/// protocols can name.
fn registration_rows(router_output_arn: &str, router_output_name: &str) -> Vec<RegistrationRow> {
    vec![
        (
            "standard rtp",
            json!({
                "configuration": standard(
                    "endpoint-rtp",
                    "Rtp",
                    "rtp",
                    json!({
                        "destinationIngestPort": 5004,
                        "forwardErrorCorrectionState": "DISABLED",
                    }),
                ),
                "description": "an rtp source",
            }),
            "STANDARD",
            "endpoint-rtp".to_string(),
            None,
        ),
        (
            "standard rist",
            json!({
                "configuration": standard(
                    "endpoint-rist",
                    "Rist",
                    "rist",
                    json!({
                        "destinationIngestPort": 5006,
                        "recoveryLatencyMilliseconds": 500,
                    }),
                ),
                "tags": { "team": "ingest", "tier": "gold" },
            }),
            "STANDARD",
            "endpoint-rist".to_string(),
            None,
        ),
        (
            "standard srt caller with a passphrase",
            json!({
                "configuration": standard(
                    "endpoint-srt-caller",
                    "SrtCaller",
                    "srtCaller",
                    json!({
                        "destinationIngestPort": 5008,
                        "minimumLatencyMilliseconds": 120,
                        "encryptionPassphrase": { "secretArn": SECRET_ARN },
                    }),
                ),
                "regionName": "us-west-2",
            }),
            "STANDARD",
            "endpoint-srt-caller".to_string(),
            Some("SECRETS_MANAGER"),
        ),
        (
            "standard srt listener without a passphrase",
            json!({
                "configuration": standard(
                    "endpoint-srt-listener",
                    "SrtListener",
                    "srtListener",
                    json!({
                        "sourceListenerPort": 5010,
                        "sourceAddress": "198.51.100.44",
                        "minimumLatencyMilliseconds": 140,
                    }),
                ),
            }),
            "STANDARD",
            "endpoint-srt-listener".to_string(),
            None,
        ),
        (
            "router output",
            json!({
                "configuration": union(
                    "RouterOutput",
                    "routerOutput",
                    json!({ "routerOutputArn": router_output_arn }),
                ),
            }),
            "ROUTER_OUTPUT",
            router_output_name.to_string(),
            None,
        ),
    ]
}

#[tokio::test]
async fn register_source_endpoint_persists_every_endpoint_it_returns() {
    let emulator = Emulator::new();
    let (router_output_arn, router_output_name) =
        minted_router_output(&emulator, "projected-output").await;

    for (case, body, source_type, name, encryption_type) in
        registration_rows(&router_output_arn, &router_output_name)
    {
        let (status, code, registered) = register_source_endpoint(&emulator, body.clone()).await;
        assert_eq!(
            (status, code.as_deref()),
            (201, None),
            "case {case:?}: RegisterSourceEndpoint answers 201, got {status} {code:?}: \
             {registered}"
        );
        let endpoint = &registered["sourceEndpoint"];
        let arn = endpoint["arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the endpoint carries its ARN: {registered}"))
            .to_string();
        assert!(
            mc::is_mintable_source_endpoint_arn(&arn),
            "case {case:?}: the minted ARN satisfies the modelled SourceEndpointArn pattern, \
             got {arn:?}"
        );
        assert_eq!(
            endpoint["id"].as_str(),
            arn.rsplit(':').next(),
            "case {case:?}: Id is the id segment of the ARN, got {endpoint}"
        );
        assert_eq!(
            endpoint["sourceType"].as_str(),
            Some(source_type),
            "case {case:?}: SourceType follows from the configuration variant, got {endpoint}"
        );
        assert_eq!(
            endpoint["name"].as_str(),
            Some(name.as_str()),
            "case {case:?}: Name is the configuration's own name, or the projected router \
             output's, got {endpoint}"
        );
        assert_eq!(
            endpoint["registrationState"].as_str(),
            Some(mc::ENDPOINT_REGISTRATION_STATE_REGISTERING),
            "case {case:?}: a newly registered endpoint is REGISTERING, got {endpoint}"
        );
        assert_eq!(
            endpoint["connectionState"].as_str(),
            Some(mc::ENDPOINT_CONNECTION_STATE_DISCONNECTED),
            "case {case:?}: nothing is connected to a new endpoint, got {endpoint}"
        );
        assert_eq!(
            endpoint["connectedDestinations"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: a new endpoint feeds no destination, got {endpoint}"
        );
        assert_eq!(
            endpoint["lifecycleManagement"].as_str(),
            Some(mc::ENDPOINT_LIFECYCLE_UNMANAGED),
            "case {case:?}: an endpoint the caller registered is UNMANAGED, got {endpoint}"
        );
        assert_eq!(
            endpoint["resourceShareOwnership"].as_str(),
            Some(mc::RESOURCE_SHARE_OWNERSHIP_OWNED),
            "case {case:?}: this account owns the endpoint it registered, got {endpoint}"
        );
        assert_eq!(
            union_member(&endpoint["resourceShareDetails"], "Owned", "owned")["shareState"].as_str(),
            Some(mc::RESOURCE_SHARE_STATE_UNSHARED),
            "case {case:?}: an owned endpoint nothing shared is UNSHARED, got {endpoint}"
        );
        assert_eq!(
            endpoint["messages"].as_array().map(Vec::len),
            Some(0),
            "case {case:?}: nothing has recorded a message about the endpoint, got {endpoint}"
        );
        assert_eq!(
            endpoint["encryptionType"].as_str(),
            encryption_type,
            "case {case:?}: EncryptionType follows from the key material the configuration \
             names, got {endpoint}"
        );
        assert_eq!(
            endpoint["description"].as_str(),
            Some(body["description"].as_str().unwrap_or_default()),
            "case {case:?}: Description is the one the request gave, or empty, got {endpoint}"
        );
        assert_eq!(
            endpoint["regionName"].as_str(),
            Some(body["regionName"].as_str().unwrap_or(REGION)),
            "case {case:?}: RegionName is the one the request named, or the signing Region, \
             got {endpoint}"
        );
        let requested_tags = body["tags"].as_object().map_or(0, serde_json::Map::len);
        assert_eq!(
            endpoint["tags"].as_object().map(serde_json::Map::len),
            Some(requested_tags),
            "case {case:?}: the tags the request set are the ones reported, got {endpoint}"
        );

        // The register is READABLE afterwards, member for member: the response was the stored
        // record, so the read of that record answers the same thing.
        let (read_status, read_code, read) = get_source_endpoint(&emulator, &arn).await;
        assert_eq!(
            (read_status, read_code.as_deref()),
            (200, None),
            "case {case:?}: GetSourceEndpoint answers 200 for the endpoint just registered, \
             got {read_status} {read_code:?}: {read}"
        );
        assert_eq!(
            read["sourceEndpoint"], registered["sourceEndpoint"],
            "case {case:?}: the read answers the record the register stored, got {read}"
        );

        // And so does the batch read, which is the other read side of the same record.
        let (batch_status, _, batch) =
            batch_get_source_endpoints(&emulator, &[&arn, UNKNOWN_SOURCE_ENDPOINT_ARN]).await;
        assert_eq!(
            batch_status, 200,
            "case {case:?}: BatchGetSourceEndpoint answers 200, got {batch}"
        );
        assert_eq!(
            batch["sourceEndpoints"].as_array().map(Vec::len),
            Some(1),
            "case {case:?}: the batch read reports the one endpoint that resolved, got {batch}"
        );
        assert_eq!(
            batch["sourceEndpoints"][0], registered["sourceEndpoint"],
            "case {case:?}: the batch read agrees with the single read, got {batch}"
        );
        assert_eq!(
            batch["errors"][0]["arn"].as_str(),
            Some(UNKNOWN_SOURCE_ENDPOINT_ARN),
            "case {case:?}: an ARN that resolves nothing is an Errors entry, not a failure, \
             got {batch}"
        );
        assert_eq!(
            batch["errors"][0]["code"].as_str(),
            Some("NotFoundException"),
            "case {case:?}: the per-ARN error carries the code that ARN would earn alone, \
             got {batch}"
        );
    }
}

#[tokio::test]
async fn a_router_output_endpoint_reports_the_router_outputs_own_record() {
    let emulator = Emulator::new();
    let (router_output_arn, router_output_name) =
        minted_router_output(&emulator, "projected-details").await;
    let (status, _, registered) = register_source_endpoint(
        &emulator,
        json!({
            "configuration": union(
                "RouterOutput",
                "routerOutput",
                json!({ "routerOutputArn": router_output_arn }),
            ),
        }),
    )
    .await;
    assert_eq!(status, 201, "the register answers 201: {registered}");
    let endpoint = &registered["sourceEndpoint"];
    let details = union_member(
        &endpoint["associatedResourceDetails"],
        "RouterOutput",
        "routerOutput",
    );

    // The members the endpoint reports about the resource it projects are read from THAT
    // resource's record, so they agree with the router output's own read.
    let (_, _, router_output) = emulator
        .send("GET", &format!("/v1/routerOutput/{router_output_arn}"), None)
        .await;
    assert_eq!(
        details["name"].as_str(),
        Some(router_output_name.as_str()),
        "the associated details name the router output: {registered}"
    );
    assert_eq!(
        details["maximumBitrate"], router_output["routerOutput"]["maximumBitrate"],
        "the associated details report the router output's own bitrate: {registered}"
    );
    assert_eq!(
        details["state"], router_output["routerOutput"]["state"],
        "the associated details report the router output's own state: {registered}"
    );
    assert_eq!(
        endpoint["availabilityZone"], router_output["routerOutput"]["availabilityZone"],
        "the endpoint is located where the router output it projects is: {registered}"
    );

    // And the router output reports the endpoint back, because the relation is held once — on
    // the endpoint record — and read from there by both sides.
    assert_eq!(
        router_output["routerOutput"]["associatedSourceEndpointArns"],
        json!([endpoint["arn"].as_str().unwrap_or_default()]),
        "the router output lists the source endpoint that projects it: {router_output}"
    );
}

#[tokio::test]
async fn register_source_endpoint_refuses_what_it_cannot_store() {
    let emulator = Emulator::new();

    // A `Protocol` or a `SourceNetworkingType` that contradicts the configuration beside it,
    // and a router output the account does not hold: each is a semantic error in a well-formed
    // request, which is what `BadRequestException` is for.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a protocol that contradicts the protocol configuration",
            json!({
                "configuration": union(
                    "Standard",
                    "standard",
                    json!({
                        "name": "contradicting-protocol",
                        "sourceNetworkingConfiguration": union(
                            "Public",
                            "public",
                            json!({ "sourceAllowRules": [{ "cidr": "203.0.113.0/24" }] }),
                        ),
                        "protocolConfiguration": union(
                            "Rtp",
                            "rtp",
                            json!({
                                "destinationIngestPort": 5004,
                                "forwardErrorCorrectionState": "DISABLED",
                            }),
                        ),
                        "protocol": "RIST",
                    }),
                ),
            }),
        ),
        (
            "a networking type that contradicts the networking configuration",
            json!({
                "configuration": union(
                    "Standard",
                    "standard",
                    json!({
                        "name": "contradicting-networking",
                        "sourceNetworkingConfiguration": union(
                            "Public",
                            "public",
                            json!({ "sourceAllowRules": [{ "cidr": "203.0.113.0/24" }] }),
                        ),
                        "protocolConfiguration": union(
                            "Rtp",
                            "rtp",
                            json!({
                                "destinationIngestPort": 5004,
                                "forwardErrorCorrectionState": "DISABLED",
                            }),
                        ),
                        "sourceNetworkingType": "VPC",
                    }),
                ),
            }),
        ),
        (
            "a router output the account does not hold",
            json!({
                "configuration": union(
                    "RouterOutput",
                    "routerOutput",
                    json!({ "routerOutputArn": UNKNOWN_ROUTER_OUTPUT_ARN }),
                ),
            }),
        ),
    ];

    for (case, body) in rows {
        let (status, code, refused) = register_source_endpoint(&emulator, body).await;
        assert_eq!(
            (status, code.as_deref()),
            (400, Some("BadRequestException")),
            "case {case:?}: the register refuses it with the modelled client error, got \
             {status} {code:?}: {refused}"
        );
    }

    // And nothing was stored for any of them.
    let (_, _, listed) = list_source_endpoints(&emulator, "", json!({})).await;
    assert_eq!(
        listed["sourceEndpoints"].as_array().map(Vec::len),
        Some(0),
        "a refused register stores nothing, got {listed}"
    );
}

#[tokio::test]
async fn a_repeated_client_token_answers_the_endpoint_it_minted() {
    let emulator = Emulator::new();
    let body = json!({
        "configuration": standard(
            "idempotent-endpoint",
            "Rtp",
            "rtp",
            json!({ "destinationIngestPort": 5004, "forwardErrorCorrectionState": "DISABLED" }),
        ),
        "clientToken": "token-one",
    });

    let (_, _, first) = register_source_endpoint(&emulator, body.clone()).await;
    let (status, code, second) = register_source_endpoint(&emulator, body).await;
    assert_eq!(
        (status, code.as_deref()),
        (201, None),
        "the replay is answered, not refused: {second}"
    );
    assert_eq!(
        second["sourceEndpoint"]["arn"], first["sourceEndpoint"]["arn"],
        "a repeated ClientToken answers the endpoint it minted: {second}"
    );

    // A second token mints a second endpoint, so the replay is keyed to the token and not to
    // the rest of the request.
    let (_, _, other) = register_source_endpoint(
        &emulator,
        json!({
            "configuration": standard(
                "idempotent-endpoint",
                "Rtp",
                "rtp",
                json!({
                    "destinationIngestPort": 5004,
                    "forwardErrorCorrectionState": "DISABLED",
                }),
            ),
            "clientToken": "token-two",
        }),
    )
    .await;
    assert_ne!(
        other["sourceEndpoint"]["arn"], first["sourceEndpoint"]["arn"],
        "a different ClientToken mints a different endpoint: {other}"
    );
}

#[tokio::test]
async fn the_registration_state_settles_once_the_clock_makes_it_due() {
    let emulator = Emulator::new();
    let (_, _, registered) = register_source_endpoint(
        &emulator,
        json!({
            "configuration": standard(
                "settling-endpoint",
                "Rtp",
                "rtp",
                json!({
                    "destinationIngestPort": 5004,
                    "forwardErrorCorrectionState": "DISABLED",
                }),
            ),
        }),
    )
    .await;
    let arn = registered["sourceEndpoint"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // Before the change falls due the endpoint is still REGISTERING: a read reports the state
    // the record is in and does not hurry the clock.
    let (_, _, before) = get_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        before["sourceEndpoint"]["registrationState"].as_str(),
        Some(mc::ENDPOINT_REGISTRATION_STATE_REGISTERING),
        "the registration is still in flight: {before}"
    );

    make_registration_due(&emulator, &arn);
    let (_, _, after) = get_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        after["sourceEndpoint"]["registrationState"].as_str(),
        Some(mc::ENDPOINT_REGISTRATION_STATE_REGISTERED),
        "the change the clock made due is materialised: {after}"
    );

    // PERSISTED, not merely reported: the next caller sees the settled state too.
    let (_, _, again) = get_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        again["sourceEndpoint"]["registrationState"].as_str(),
        Some(mc::ENDPOINT_REGISTRATION_STATE_REGISTERED),
        "the settled state is persisted: {again}"
    );
}

#[tokio::test]
async fn update_source_endpoint_replaces_only_what_it_names() {
    let emulator = Emulator::new();
    let (_, _, registered) = register_source_endpoint(
        &emulator,
        json!({
            "configuration": standard(
                "updated-endpoint",
                "Rtp",
                "rtp",
                json!({
                    "destinationIngestPort": 5004,
                    "forwardErrorCorrectionState": "DISABLED",
                }),
            ),
            "description": "before",
        }),
    )
    .await;
    let arn = registered["sourceEndpoint"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // A request that names only the description leaves the configuration alone.
    let (status, code, updated) =
        update_source_endpoint(&emulator, &arn, json!({ "description": "after" })).await;
    assert_eq!(
        (status, code.as_deref()),
        (202, None),
        "UpdateSourceEndpoint accepts the change with 202, got {status} {code:?}: {updated}"
    );
    assert_eq!(
        updated["sourceEndpoint"]["description"].as_str(),
        Some("after"),
        "the description the request named is stored: {updated}"
    );
    assert_eq!(
        updated["sourceEndpoint"]["configuration"], registered["sourceEndpoint"]["configuration"],
        "a member the request omits leaves the stored value alone: {updated}"
    );

    // A replacement configuration is stored, and the name and the protocol the endpoint
    // reports are re-derived from it.
    let (_, _, reconfigured) = update_source_endpoint(
        &emulator,
        &arn,
        json!({
            "configuration": standard(
                "renamed-endpoint",
                "Rist",
                "rist",
                json!({ "destinationIngestPort": 5007, "recoveryLatencyMilliseconds": 300 }),
            ),
        }),
    )
    .await;
    assert_eq!(
        reconfigured["sourceEndpoint"]["name"].as_str(),
        Some("renamed-endpoint"),
        "the name is re-derived from the replacement configuration: {reconfigured}"
    );
    assert_eq!(
        union_member(
            &reconfigured["sourceEndpoint"]["configuration"],
            "Standard",
            "standard",
        )["protocol"]
            .as_str(),
        Some("RIST"),
        "the protocol reported is the one the new configuration configures: {reconfigured}"
    );
    assert_eq!(
        reconfigured["sourceEndpoint"]["description"].as_str(),
        Some("after"),
        "the description survives a configuration-only update: {reconfigured}"
    );

    // The update is READABLE: the response was the stored record.
    let (_, _, read) = get_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        read["sourceEndpoint"], reconfigured["sourceEndpoint"],
        "the read answers the record the update left behind: {read}"
    );

    // An ARN the store holds no endpoint for addresses nothing.
    let (missing_status, missing_code, missing) = update_source_endpoint(
        &emulator,
        UNKNOWN_SOURCE_ENDPOINT_ARN,
        json!({ "description": "nowhere" }),
    )
    .await;
    assert_eq!(
        (missing_status, missing_code.as_deref()),
        (404, Some("NotFoundException")),
        "an unresolvable ARN is refused 404, got {missing_status} {missing_code:?}: {missing}"
    );
}

#[tokio::test]
async fn deregister_source_endpoint_takes_the_endpoint_away() {
    let emulator = Emulator::new();
    let (_, _, registered) = register_source_endpoint(
        &emulator,
        json!({
            "configuration": standard(
                "deregistered-endpoint",
                "Rtp",
                "rtp",
                json!({
                    "destinationIngestPort": 5004,
                    "forwardErrorCorrectionState": "DISABLED",
                }),
            ),
        }),
    )
    .await;
    let arn = registered["sourceEndpoint"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let name = registered["sourceEndpoint"]["name"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let (status, code, deregistered) = deregister_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        (status, code.as_deref()),
        (200, None),
        "DeregisterSourceEndpoint answers 200, got {status} {code:?}: {deregistered}"
    );
    assert_eq!(
        (
            deregistered["arn"].as_str(),
            deregistered["name"].as_str()
        ),
        (Some(arn.as_str()), Some(name.as_str())),
        "the response names the endpoint the call acted on: {deregistered}"
    );

    // Until the clock completes it the endpoint is readable, in the state the accepted call
    // reported.
    let (read_status, _, read) = get_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        read_status, 200,
        "the endpoint is still readable while its deregistration is in flight: {read}"
    );
    assert_eq!(
        read["sourceEndpoint"]["registrationState"].as_str(),
        Some(mc::ENDPOINT_REGISTRATION_STATE_DEREGISTERING),
        "the endpoint reports DEREGISTERING: {read}"
    );

    // `@idempotent`: the repeat answers the same thing rather than restarting anything.
    let (repeat_status, _, repeat) = deregister_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        (repeat_status, repeat["arn"].as_str()),
        (200, Some(arn.as_str())),
        "the repeated deregistration answers the same endpoint: {repeat}"
    );

    // Once the clock completes it the record is GONE: there is no terminal deregistered state
    // for it to be reported in.
    make_removal_due(&emulator, &arn);
    let (gone_status, gone_code, gone) = get_source_endpoint(&emulator, &arn).await;
    assert_eq!(
        (gone_status, gone_code.as_deref()),
        (404, Some("NotFoundException")),
        "the deregistered endpoint is gone, got {gone_status} {gone_code:?}: {gone}"
    );
    let (_, _, listed) = list_source_endpoints(&emulator, "", json!({})).await;
    assert_eq!(
        listed["sourceEndpoints"].as_array().map(Vec::len),
        Some(0),
        "and it is listed nowhere: {listed}"
    );
}

#[tokio::test]
async fn list_source_endpoints_pages_and_filters_every_stored_endpoint() {
    let emulator = Emulator::new();
    let (router_output_arn, _) = minted_router_output(&emulator, "listed-output").await;

    // Three endpoints that differ along what the filters select on: the Region they are in,
    // the type they are, and the name they carry.
    let mut registered: Vec<String> = Vec::new();
    for (name, region) in [("alpha-one", "us-east-1"), ("beta-two", "eu-west-1")] {
        let (_, _, body) = register_source_endpoint(
            &emulator,
            json!({
                "configuration": standard(
                    name,
                    "Rtp",
                    "rtp",
                    json!({
                        "destinationIngestPort": 5004,
                        "forwardErrorCorrectionState": "DISABLED",
                    }),
                ),
                "regionName": region,
            }),
        )
        .await;
        registered.push(
            body["sourceEndpoint"]["arn"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
    }
    let (_, _, projected) = register_source_endpoint(
        &emulator,
        json!({
            "configuration": union(
                "RouterOutput",
                "routerOutput",
                json!({ "routerOutputArn": router_output_arn }),
            ),
        }),
    )
    .await;
    registered.push(
        projected["sourceEndpoint"]["arn"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
    );

    // Every stored endpoint is listed, exactly once, however small the page.
    let mut seen: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    loop {
        let query = match next_token.as_deref() {
            Some(token) => format!("maxResults=1&nextToken={token}"),
            None => "maxResults=1".to_string(),
        };
        let (status, _, page) = list_source_endpoints(&emulator, &query, json!({})).await;
        assert_eq!(status, 200, "ListSourceEndpoints answers 200: {page}");
        for entry in page["sourceEndpoints"].as_array().unwrap_or(&Vec::new()) {
            seen.push(entry["arn"].as_str().unwrap_or_default().to_string());
        }
        next_token = page["nextToken"].as_str().map(ToString::to_string);
        if next_token.is_none() {
            break;
        }
    }
    seen.sort();
    let mut expected = registered.clone();
    expected.sort();
    assert_eq!(
        seen, expected,
        "paging reports every stored endpoint exactly once"
    );

    // And each filter selects on its own attribute.
    let rows: Vec<(&str, Value, usize)> = vec![
        (
            "regionNames",
            union("RegionNames", "regionNames", json!(["eu-west-1"])),
            1,
        ),
        (
            "sourceTypes",
            union("SourceTypes", "sourceTypes", json!(["ROUTER_OUTPUT"])),
            1,
        ),
        (
            "nameContains",
            union("NameContains", "nameContains", json!(["alpha"])),
            1,
        ),
        (
            "a filter nothing satisfies",
            union("NameContains", "nameContains", json!(["no-such-name"])),
            0,
        ),
    ];
    for (case, filter, expected_count) in rows {
        let (status, _, filtered) =
            list_source_endpoints(&emulator, "", json!({ "filters": [filter] })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the filtered listing answers 200: {filtered}"
        );
        assert_eq!(
            filtered["sourceEndpoints"].as_array().map(Vec::len),
            Some(expected_count),
            "case {case:?}: the filter selects on its own attribute, got {filtered}"
        );
    }

    // A pagination token this service never issued is a semantic error, not a key to page
    // from.
    let (token_status, token_code, token) =
        list_source_endpoints(&emulator, "nextToken=not-an-arn", json!({})).await;
    assert_eq!(
        (token_status, token_code.as_deref()),
        (400, Some("BadRequestException")),
        "an invented NextToken is refused, got {token_status} {token_code:?}: {token}"
    );
}
