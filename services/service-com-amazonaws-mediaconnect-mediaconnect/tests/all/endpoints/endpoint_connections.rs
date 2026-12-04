// SPDX-License-Identifier: CC0-1.0

//! Destination endpoints and the connection between the two kinds of endpoint, end to end over
//! HTTP: `/v1/destinationEndpoint`, `/v1/destinationEndpoints`, `/v1/connectEndpoints/{Arn}`
//! and `/v1/disconnectEndpoints/{Arn}`.
//!
//! The rules the cases below pin:
//!
//! * a destination endpoint is the destination-side mirror of a source endpoint — the same
//!   record, the same derivations — and its type follows from the variant of the
//!   `DestinationEndpointConfiguration` it was registered with;
//! * a connection is held ONCE and read from both sides: ConnectEndpoints records it on both
//!   records at the same instant, so `DestinationEndpoint$ConnectedSource` and
//!   `SourceEndpoint$ConnectedDestinations` cannot disagree, and each side reports the
//!   non-terminal state the accepted call answered in until the clock settles it;
//! * a destination endpoint carries at most ONE connected source (the member is a single ARN
//!   while the source's is a list), so a second one is refused and the one it already has is
//!   answered again;
//! * an endpoint whose lifecycle a ROUTER resource says MediaConnect MANAGES exists because
//!   that resource's create brought it into existence — so the ARNs the router resource reports
//!   resolve to endpoints a later read answers.
//!
//! The rows vary what those rules generalise over: which configuration variant and which
//! protocol the endpoint carries, which side of the connection is read back, how many
//! destinations one source feeds, and whether the lifecycle the router configuration declares
//! is MANAGED or UNMANAGED.
//!
//! Nothing here waits on the wall clock — see `endpoints/source_endpoints.rs`.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use service_com_amazonaws_mediaconnect_mediaconnect::state as mc;

use crate::flow_lifecycle::Emulator;
use crate::router_input_restart::{create_router_input, union, union_member};

/// Far enough behind that a change the store owes is certainly due.
const DUE_A_WHILE_AGO: Duration = Duration::from_secs(600);

/// An ARN satisfying the modelled `DestinationEndpointArn` pattern that no register minted.
const UNKNOWN_DESTINATION_ENDPOINT_ARN: &str =
    "arn:aws:mediaconnect:us-east-1:000000000000:destinationEndpoint:ffffffffffff";

/// An ARN satisfying the modelled `SourceEndpointArn` pattern that no register minted.
const UNKNOWN_SOURCE_ENDPOINT_ARN: &str =
    "arn:aws:mediaconnect:us-east-1:000000000000:sourceEndpoint:ffffffffffff";

/// RegisterDestinationEndpoint (`POST /v1/destinationEndpoint`).
async fn register_destination_endpoint(
    emulator: &Emulator,
    body: Value,
) -> (u16, Option<String>, Value) {
    emulator
        .send("POST", "/v1/destinationEndpoint", Some(body))
        .await
}

/// GetDestinationEndpoint (`GET /v1/destinationEndpoint/{Arn}`).
async fn get_destination_endpoint(emulator: &Emulator, arn: &str) -> (u16, Option<String>, Value) {
    emulator
        .send("GET", &format!("/v1/destinationEndpoint/{arn}"), None)
        .await
}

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

/// ConnectEndpoints (`PUT /v1/connectEndpoints/{DestinationEndpointArn}`).
async fn connect_endpoints(
    emulator: &Emulator,
    destination_arn: &str,
    source_arn: &str,
) -> (u16, Option<String>, Value) {
    emulator
        .send(
            "PUT",
            &format!("/v1/connectEndpoints/{destination_arn}"),
            Some(json!({ "sourceEndpointArn": source_arn })),
        )
        .await
}

/// DisconnectEndpoints (`PUT /v1/disconnectEndpoints/{DestinationEndpointArn}`).
async fn disconnect_endpoints(
    emulator: &Emulator,
    destination_arn: &str,
    source_arn: &str,
) -> (u16, Option<String>, Value) {
    emulator
        .send(
            "PUT",
            &format!("/v1/disconnectEndpoints/{destination_arn}"),
            Some(json!({ "sourceEndpointArn": source_arn })),
        )
        .await
}

/// One STANDARD destination endpoint configuration over `protocol`.
fn standard_destination(
    name: &str,
    protocol_member: &str,
    protocol_json: &str,
    protocol: Value,
) -> Value {
    union(
        "Standard",
        "standard",
        json!({
            "name": name,
            "destinationNetworkingConfiguration": union(
                "Public",
                "public",
                json!({ "destinationAllowRules": [{ "cidr": "203.0.113.0/24" }] }),
            ),
            "protocolConfiguration": union(protocol_member, protocol_json, protocol),
        }),
    )
}

/// One STANDARD source endpoint configuration over RTP, for the connection cases: the source
/// side of a connection, registered the way `endpoints/source_endpoints.rs` registers one.
fn standard_source(name: &str) -> Value {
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
            "protocolConfiguration": union(
                "Rtp",
                "rtp",
                json!({
                    "destinationIngestPort": 5004,
                    "forwardErrorCorrectionState": "DISABLED",
                }),
            ),
        }),
    )
}

/// Register one source endpoint over the wire and answer its ARN.
async fn minted_source_endpoint(emulator: &Emulator, name: &str) -> String {
    let (status, code, registered) =
        register_source_endpoint(emulator, json!({ "configuration": standard_source(name) })).await;
    assert_eq!(
        (status, code.as_deref()),
        (201, None),
        "RegisterSourceEndpoint expected 201 for {name:?}, got {status} {code:?}: {registered}"
    );
    registered["sourceEndpoint"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("the registered endpoint carries its ARN: {registered}"))
        .to_string()
}

/// Register one destination endpoint over the wire and answer its ARN.
async fn minted_destination_endpoint(emulator: &Emulator, name: &str) -> String {
    let body = json!({
        "configuration": standard_destination(
            name,
            "Rtp",
            "rtp",
            json!({
                "destinationAddress": "198.51.100.33",
                "destinationIngestPort": 5004,
                "forwardErrorCorrectionState": "DISABLED",
            }),
        ),
    });
    let (status, code, registered) = register_destination_endpoint(emulator, body).await;
    assert_eq!(
        (status, code.as_deref()),
        (201, None),
        "RegisterDestinationEndpoint expected 201 for {name:?}, got {status} {code:?}: \
         {registered}"
    );
    registered["destinationEndpoint"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("the registered endpoint carries its ARN: {registered}"))
        .to_string()
}

/// Make the connection change both sides of a connection owe due, without waiting for it.
fn make_connection_due(emulator: &Emulator, destination_arn: &str, source_arn: &str) {
    let state = emulator
        .engine
        .state::<mc::ComAmazonawsMediaconnectMediaconnectState>();
    let mut store = state.lock();
    let due_at = SystemTime::now() - DUE_A_WHILE_AGO;
    if let Some(pending) = store
        .destination_endpoints
        .get_mut(destination_arn)
        .and_then(|endpoint| endpoint.pending_connection.as_mut())
    {
        pending.due_at = due_at;
    }
    if let Some(pending) = store
        .source_endpoints
        .get_mut(source_arn)
        .and_then(|endpoint| endpoint.pending_connection.as_mut())
    {
        pending.due_at = due_at;
    }
}

#[tokio::test]
async fn register_destination_endpoint_persists_every_endpoint_it_returns() {
    let emulator = Emulator::new();

    // One row per protocol a STANDARD destination endpoint admits
    // (`DestinationEndpointProtocol`: RTP | RIST | SRT_CALLER | SRT_LISTENER), written out here
    // rather than read from the crate, so the rows span the whole published list.
    let rows: Vec<(&str, Value, &str, Option<&str>)> = vec![
        (
            "standard rtp",
            standard_destination(
                "dest-rtp",
                "Rtp",
                "rtp",
                json!({
                    "destinationAddress": "198.51.100.33",
                    "destinationIngestPort": 5004,
                    "forwardErrorCorrectionState": "ENABLED",
                }),
            ),
            "dest-rtp",
            None,
        ),
        (
            "standard rist",
            standard_destination(
                "dest-rist",
                "Rist",
                "rist",
                json!({
                    "destinationAddress": "198.51.100.34",
                    "destinationIngestPort": 5006,
                }),
            ),
            "dest-rist",
            None,
        ),
        (
            "standard srt listener with a passphrase",
            standard_destination(
                "dest-srt-listener",
                "SrtListener",
                "srtListener",
                json!({
                    "destinationAddress": "198.51.100.35",
                    "destinationIngestPort": 5010,
                    "minimumLatencyMilliseconds": 120,
                    "encryptionPassphrase": {
                        "secretArn":
                            "arn:aws:secretsmanager:us-east-1:000000000000:secret:srt",
                    },
                }),
            ),
            "dest-srt-listener",
            Some("SECRETS_MANAGER"),
        ),
        (
            "standard srt caller",
            standard_destination(
                "dest-srt-caller",
                "SrtCaller",
                "srtCaller",
                json!({ "sourceListenerPort": 5012, "minimumLatencyMilliseconds": 140 }),
            ),
            "dest-srt-caller",
            None,
        ),
    ];

    for (case, configuration, name, decryption_type) in rows {
        let (status, code, registered) =
            register_destination_endpoint(&emulator, json!({ "configuration": configuration })).await;
        assert_eq!(
            (status, code.as_deref()),
            (201, None),
            "case {case:?}: RegisterDestinationEndpoint answers 201, got {status} {code:?}: \
             {registered}"
        );
        let endpoint = &registered["destinationEndpoint"];
        let arn = endpoint["arn"].as_str().unwrap_or_default().to_string();
        assert!(
            mc::is_mintable_destination_endpoint_arn(&arn),
            "case {case:?}: the minted ARN satisfies the modelled DestinationEndpointArn \
             pattern, got {arn:?}"
        );
        assert_eq!(
            endpoint["destinationType"].as_str(),
            Some("STANDARD"),
            "case {case:?}: DestinationType follows from the configuration variant, got \
             {endpoint}"
        );
        assert_eq!(
            endpoint["name"].as_str(),
            Some(name),
            "case {case:?}: Name is the configuration's own name, got {endpoint}"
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
        assert!(
            endpoint["connectedSource"].is_null(),
            "case {case:?}: a new endpoint has no connected source, got {endpoint}"
        );
        assert_eq!(
            endpoint["decryptionType"].as_str(),
            decryption_type,
            "case {case:?}: DecryptionType follows from the key material the configuration \
             names, got {endpoint}"
        );

        let (read_status, _, read) = get_destination_endpoint(&emulator, &arn).await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: the registered endpoint is readable: {read}"
        );
        assert_eq!(
            read["destinationEndpoint"], registered["destinationEndpoint"],
            "case {case:?}: the read answers the record the register stored, got {read}"
        );
    }
}

#[tokio::test]
async fn connect_endpoints_records_one_connection_both_sides_report() {
    let emulator = Emulator::new();
    let destination_arn = minted_destination_endpoint(&emulator, "connected-dest").await;
    let source_arn = minted_source_endpoint(&emulator, "connected-source").await;

    let (status, code, connected) =
        connect_endpoints(&emulator, &destination_arn, &source_arn).await;
    assert_eq!(
        (status, code.as_deref()),
        (202, None),
        "ConnectEndpoints accepts the connection with 202, got {status} {code:?}: {connected}"
    );
    assert_eq!(
        (
            connected["destinationEndpointArn"].as_str(),
            connected["sourceEndpointArn"].as_str(),
        ),
        (Some(destination_arn.as_str()), Some(source_arn.as_str())),
        "the response names both ends of the connection: {connected}"
    );
    assert_eq!(
        (
            connected["destinationEndpointName"].as_str(),
            connected["sourceEndpointName"].as_str(),
        ),
        (Some("connected-dest"), Some("connected-source")),
        "and the names those two records carry: {connected}"
    );

    // Both sides report the connection, and both report the non-terminal state the accepted
    // call answered in.
    let (_, _, destination) = get_destination_endpoint(&emulator, &destination_arn).await;
    assert_eq!(
        destination["destinationEndpoint"]["connectedSource"].as_str(),
        Some(source_arn.as_str()),
        "the destination endpoint names the source it is connected to: {destination}"
    );
    assert_eq!(
        destination["destinationEndpoint"]["connectionState"].as_str(),
        Some(mc::ENDPOINT_CONNECTION_STATE_CONNECTING),
        "the connection is still being established: {destination}"
    );
    let (_, _, source) = get_source_endpoint(&emulator, &source_arn).await;
    assert_eq!(
        source["sourceEndpoint"]["connectedDestinations"],
        json!([destination_arn.as_str()]),
        "the source endpoint names the destination it feeds: {source}"
    );
    assert_eq!(
        source["sourceEndpoint"]["connectionState"].as_str(),
        Some(mc::ENDPOINT_CONNECTION_STATE_CONNECTING),
        "both sides of one connection report the same state: {source}"
    );

    // Once the clock settles the change both sides are CONNECTED, and each reports what it
    // knows about the OTHER end — read from the peer's record.
    make_connection_due(&emulator, &destination_arn, &source_arn);
    let (_, _, settled_destination) = get_destination_endpoint(&emulator, &destination_arn).await;
    assert_eq!(
        settled_destination["destinationEndpoint"]["connectionState"].as_str(),
        Some(mc::ENDPOINT_CONNECTION_STATE_CONNECTED),
        "the destination endpoint settles CONNECTED: {settled_destination}"
    );
    let details = union_member(
        &settled_destination["destinationEndpoint"]["connectionDetails"],
        "Standard",
        "standard",
    );
    assert_eq!(
        details["sourceEndpointType"].as_str(),
        Some("STANDARD"),
        "the connection details report the peer's own type: {settled_destination}"
    );
    let (_, _, settled_source) = get_source_endpoint(&emulator, &source_arn).await;
    assert_eq!(
        settled_source["sourceEndpoint"]["connectionState"].as_str(),
        Some(mc::ENDPOINT_CONNECTION_STATE_CONNECTED),
        "the source endpoint settles CONNECTED: {settled_source}"
    );
    let source_details = union_member(
        &settled_source["sourceEndpoint"]["connectionDetails"],
        "Standard",
        "standard",
    );
    assert_eq!(
        source_details["destinationIpAddress"].as_str(),
        Some("198.51.100.33"),
        "the source's details report the address the peer receives on: {settled_source}"
    );
    assert_eq!(
        source_details["destinationIngestPort"].as_i64(),
        Some(5004),
        "and the port it receives on: {settled_source}"
    );
}

#[tokio::test]
async fn one_destination_endpoint_carries_one_connected_source() {
    let emulator = Emulator::new();
    let destination_arn = minted_destination_endpoint(&emulator, "single-dest").await;
    let first_source = minted_source_endpoint(&emulator, "first-source").await;
    let second_source = minted_source_endpoint(&emulator, "second-source").await;

    let (status, _, _) = connect_endpoints(&emulator, &destination_arn, &first_source).await;
    assert_eq!(status, 202, "the first connection is accepted");

    // A second source endpoint would be a second connection on a member that holds one, so it
    // is refused rather than silently replacing what the caller has.
    let (conflict_status, conflict_code, conflict) =
        connect_endpoints(&emulator, &destination_arn, &second_source).await;
    assert_eq!(
        (conflict_status, conflict_code.as_deref()),
        (409, Some("ConflictException")),
        "a second source endpoint is refused, got {conflict_status} {conflict_code:?}: \
         {conflict}"
    );

    // `@idempotent`: repeating the connection it already has answers that connection again.
    let (repeat_status, _, repeat) =
        connect_endpoints(&emulator, &destination_arn, &first_source).await;
    assert_eq!(
        (repeat_status, repeat["sourceEndpointArn"].as_str()),
        (202, Some(first_source.as_str())),
        "the repeated connection answers the connection it already has: {repeat}"
    );
    let (_, _, destination) = get_destination_endpoint(&emulator, &destination_arn).await;
    assert_eq!(
        destination["destinationEndpoint"]["connectedSource"].as_str(),
        Some(first_source.as_str()),
        "and the stored connection is untouched: {destination}"
    );
    let (_, _, rejected_source) = get_source_endpoint(&emulator, &second_source).await;
    assert_eq!(
        rejected_source["sourceEndpoint"]["connectedDestinations"]
            .as_array()
            .map(Vec::len),
        Some(0),
        "the refused connection left the other source endpoint alone: {rejected_source}"
    );

    // One source endpoint, on the other hand, feeds as many destinations as are connected to
    // it: its member is a LIST.
    let other_destination = minted_destination_endpoint(&emulator, "second-dest").await;
    let (fan_out_status, _, _) = connect_endpoints(&emulator, &other_destination, &first_source).await;
    assert_eq!(fan_out_status, 202, "the second destination is accepted");
    let (_, _, source) = get_source_endpoint(&emulator, &first_source).await;
    let mut connected: Vec<String> = source["sourceEndpoint"]["connectedDestinations"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|arn| arn.as_str().unwrap_or_default().to_string())
        .collect();
    connected.sort();
    let mut expected = vec![destination_arn.clone(), other_destination.clone()];
    expected.sort();
    assert_eq!(
        connected, expected,
        "one source endpoint feeds every destination connected to it: {source}"
    );
    assert_eq!(
        source["sourceEndpoint"]["connectedDestinations"]
            .as_array()
            .map(Vec::len),
        Some(2),
        "and the count the summary reports is the length of that list: {source}"
    );
}

#[tokio::test]
async fn disconnect_endpoints_releases_the_connection_the_clock_settles() {
    let emulator = Emulator::new();
    let destination_arn = minted_destination_endpoint(&emulator, "disconnected-dest").await;
    let source_arn = minted_source_endpoint(&emulator, "disconnected-source").await;
    connect_endpoints(&emulator, &destination_arn, &source_arn).await;
    make_connection_due(&emulator, &destination_arn, &source_arn);

    let (status, code, disconnected) =
        disconnect_endpoints(&emulator, &destination_arn, &source_arn).await;
    assert_eq!(
        (status, code.as_deref()),
        (202, None),
        "DisconnectEndpoints accepts the change with 202, got {status} {code:?}: \
         {disconnected}"
    );

    // The association is released only when the clock settles the change, so a caller reading
    // either side straight after the call still sees the connection going away.
    let (_, _, going) = get_destination_endpoint(&emulator, &destination_arn).await;
    assert_eq!(
        going["destinationEndpoint"]["connectionState"].as_str(),
        Some(mc::ENDPOINT_CONNECTION_STATE_DISCONNECTING),
        "the destination endpoint is DISCONNECTING: {going}"
    );
    assert_eq!(
        going["destinationEndpoint"]["connectedSource"].as_str(),
        Some(source_arn.as_str()),
        "and it still names the source it is being disconnected from: {going}"
    );

    make_connection_due(&emulator, &destination_arn, &source_arn);
    let (_, _, released) = get_destination_endpoint(&emulator, &destination_arn).await;
    assert_eq!(
        released["destinationEndpoint"]["connectionState"].as_str(),
        Some(mc::ENDPOINT_CONNECTION_STATE_DISCONNECTED),
        "the destination endpoint settles DISCONNECTED: {released}"
    );
    assert!(
        released["destinationEndpoint"]["connectedSource"].is_null(),
        "and the association is gone: {released}"
    );
    let (_, _, source) = get_source_endpoint(&emulator, &source_arn).await;
    assert_eq!(
        source["sourceEndpoint"]["connectedDestinations"]
            .as_array()
            .map(Vec::len),
        Some(0),
        "the source endpoint released the same connection: {source}"
    );
    assert_eq!(
        source["sourceEndpoint"]["connectionState"].as_str(),
        Some(mc::ENDPOINT_CONNECTION_STATE_DISCONNECTED),
        "and it settles DISCONNECTED too: {source}"
    );

    // `@idempotent`: a pair that is not connected is already in the state the call asks for.
    let (repeat_status, repeat_code, repeat) =
        disconnect_endpoints(&emulator, &destination_arn, &source_arn).await;
    assert_eq!(
        (repeat_status, repeat_code.as_deref()),
        (202, None),
        "the repeat is answered, not refused, got {repeat_status} {repeat_code:?}: {repeat}"
    );

    // But a source endpoint the destination is NOT connected to names a connection that does
    // not exist.
    let other_source = minted_source_endpoint(&emulator, "unconnected-source").await;
    connect_endpoints(&emulator, &destination_arn, &source_arn).await;
    let (wrong_status, wrong_code, wrong) =
        disconnect_endpoints(&emulator, &destination_arn, &other_source).await;
    assert_eq!(
        (wrong_status, wrong_code.as_deref()),
        (400, Some("BadRequestException")),
        "a pair that is not connected is refused, got {wrong_status} {wrong_code:?}: {wrong}"
    );

    // And either ARN addressing nothing is a 404, whichever side it is.
    for (case, destination, source) in [
        (
            "an unknown destination endpoint",
            UNKNOWN_DESTINATION_ENDPOINT_ARN,
            source_arn.as_str(),
        ),
        (
            "an unknown source endpoint",
            destination_arn.as_str(),
            UNKNOWN_SOURCE_ENDPOINT_ARN,
        ),
    ] {
        let (missing_status, missing_code, missing) =
            connect_endpoints(&emulator, destination, source).await;
        assert_eq!(
            (missing_status, missing_code.as_deref()),
            (404, Some("NotFoundException")),
            "case {case:?}: it is refused 404, got {missing_status} {missing_code:?}: \
             {missing}"
        );
    }
}

#[tokio::test]
async fn a_managed_endpoint_exists_because_the_router_resource_brought_it_into_existence() {
    let emulator = Emulator::new();

    // One row per `EndpointLifecycle` the router input's configuration can declare: MediaConnect
    // manages the destination endpoint, or the caller does.
    for (case, lifecycle, expects_endpoint) in [
        ("managed", mc::ENDPOINT_LIFECYCLE_MANAGED, true),
        ("unmanaged", mc::ENDPOINT_LIFECYCLE_UNMANAGED, false),
    ] {
        let (status, code, created) = create_router_input(
            &emulator,
            json!({
                "name": format!("{case}-input"),
                "configuration": union(
                    "DestinationEndpoint",
                    "destinationEndpoint",
                    json!({
                        "endpointLifecycleManagement": lifecycle,
                        "sourceTransitDecryption": union("Automatic", "automatic", json!({})),
                    }),
                ),
                "maximumBitrate": 20_000_000i64,
                "routingScope": "REGIONAL",
                "tier": "INPUT_20",
            }),
        )
        .await;
        assert_eq!(
            (status, code.as_deref()),
            (201, None),
            "case {case:?}: CreateRouterInput answers 201, got {status} {code:?}: {created}"
        );
        let router_input = &created["routerInput"];
        assert_eq!(
            router_input["inputType"].as_str(),
            Some("DESTINATION_ENDPOINT"),
            "case {case:?}: InputType follows from the configuration variant, got \
             {router_input}"
        );

        let endpoint_arns: Vec<String> = router_input["associatedDestinationEndpointArns"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|arn| arn.as_str().unwrap_or_default().to_string())
            .collect();
        if !expects_endpoint {
            assert!(
                endpoint_arns.is_empty(),
                "case {case:?}: the caller registers an UNMANAGED endpoint itself, so the \
                 create reports none: {router_input}"
            );
            continue;
        }

        assert_eq!(
            endpoint_arns.len(),
            1,
            "case {case:?}: MediaConnect manages one destination endpoint for the input, got \
             {router_input}"
        );
        // BACKED: the ARN the router input reports resolves to an endpoint the endpoint
        // operations answer for, and that endpoint reports the input back.
        let (read_status, _, endpoint) = get_destination_endpoint(&emulator, &endpoint_arns[0]).await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: the managed endpoint is readable: {endpoint}"
        );
        assert_eq!(
            endpoint["destinationEndpoint"]["destinationType"].as_str(),
            Some("ROUTER_INPUT"),
            "case {case:?}: it is the ROUTER INPUT kind of endpoint: {endpoint}"
        );
        assert_eq!(
            endpoint["destinationEndpoint"]["lifecycleManagement"].as_str(),
            Some(mc::ENDPOINT_LIFECYCLE_MANAGED),
            "case {case:?}: and it reports that MediaConnect manages it: {endpoint}"
        );
        assert_eq!(
            endpoint["destinationEndpoint"]["name"].as_str(),
            router_input["name"].as_str(),
            "case {case:?}: it is named after the resource it projects: {endpoint}"
        );
        let details = union_member(
            &endpoint["destinationEndpoint"]["associatedResourceDetails"],
            "RouterInput",
            "routerInput",
        );
        assert_eq!(
            details["state"], router_input["state"],
            "case {case:?}: the associated details are read from the router input's own \
             record: {endpoint}"
        );
        assert_eq!(
            details["maximumBitrate"], router_input["maximumBitrate"],
            "case {case:?}: including its bitrate: {endpoint}"
        );
    }
}

#[tokio::test]
async fn an_endpoint_that_projects_a_router_resource_goes_when_that_resource_does() {
    let emulator = Emulator::new();
    let (status, _, created) = create_router_input(
        &emulator,
        json!({
            "name": "retired-input",
            "configuration": union(
                "DestinationEndpoint",
                "destinationEndpoint",
                json!({
                    "endpointLifecycleManagement": mc::ENDPOINT_LIFECYCLE_MANAGED,
                    "sourceTransitDecryption": union("Automatic", "automatic", json!({})),
                }),
            ),
            "maximumBitrate": 20_000_000i64,
            "routingScope": "REGIONAL",
            "tier": "INPUT_20",
        }),
    )
    .await;
    assert_eq!(status, 201, "CreateRouterInput answers 201: {created}");
    let router_input_arn = created["routerInput"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let endpoint_arn = created["routerInput"]["associatedDestinationEndpointArns"][0]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // The endpoint is a PROJECTION of the router input: once the clock has completed the
    // input's delete there is nothing for the endpoint to project, so it goes with it.
    let (delete_status, _, deleted) = emulator
        .send("DELETE", &format!("/v1/routerInput/{router_input_arn}"), None)
        .await;
    assert_eq!(
        delete_status, 200,
        "DeleteRouterInput answers the accepted delete: {deleted}"
    );
    let state = emulator
        .engine
        .state::<mc::ComAmazonawsMediaconnectMediaconnectState>();
    {
        let mut store = state.lock();
        let router_input = store
            .router_inputs
            .get_mut(&router_input_arn)
            .expect("the store holds the router input under test");
        router_input.removal_due_at = Some(SystemTime::now() - DUE_A_WHILE_AGO);
    }

    let (gone_status, gone_code, gone) = get_destination_endpoint(&emulator, &endpoint_arn).await;
    assert_eq!(
        (gone_status, gone_code.as_deref()),
        (404, Some("NotFoundException")),
        "the endpoint that projected the removed router input is gone, got {gone_status} \
         {gone_code:?}: {gone}"
    );
}
