// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the two values every Voice Connector response PROJECTS off
//! the stored record and nothing else: the connector's network type, and the outbound host
//! a client then directs SIP traffic at.
//!
//! Both rules are pinned over a SET of inputs rather than one request: the network-type
//! table spans the whole `NetworkType` catalog plus the create that names none, and reads
//! the connector back through every operation that reports one (the get, the listing and
//! the update); the outbound-host table spans both readings of where this emulator is
//! reached — the endpoint the request addressed and the address this process is served at —
//! and every form each of them takes.
//!
//! The harness — the emulator, the call and the answer it hands back — is the sibling
//! suite's (`voice_connector_lifecycle`), so every case drives one wire path:
//! `MultiServiceRouter::dispatch` with a signed restJson1 request.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_common::data_plane_addressing::{AWS_ENDPOINT_DNS_SUFFIXES, LOOPBACK_ZONE};
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::voice_connector_lifecycle::{call, emulator, Reply, AUTHORIZATION};

/// Every value `NetworkType` admits.
/// Source: `smithy_query(query="shape", shape="VoiceConnector,NetworkType")` —
/// `VoiceConnector$NetworkType` targets the enum `NetworkType`, values
/// `['IPV4_ONLY','DUAL_STACK']`.
const NETWORK_TYPES: [&str; 2] = ["IPV4_ONLY", "DUAL_STACK"];

/// The network type a connector created without one carries: the IPv4-only network, the
/// value the service's own recordings show for a create that names none (the model declares
/// no default for the input member).
const DEFAULT_NETWORK_TYPE: &str = "IPV4_ONLY";

/// The host one of Amazon Web Services' own endpoints of this service is published at,
/// which is what an SDK-built request addresses: the service's `endpointPrefix` and the
/// Region, under the zone AWS publishes its endpoints in.
const AWS_ENDPOINT_HOST: &str = "voice-chime.us-east-1.amazonaws.com";

/// An emulator whose OWN endpoint is `base`: the base URL `OperationContext::endpoint`
/// reports, which is what the data port publishes when the emulator is served on one — and
/// therefore the address every host a handler announces for a client to dial has to name.
fn emulator_served_at(base: &str) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(base)
            .unwrap_or_else(|| panic!("{base:?} is a usable endpoint base")),
    );
    router.register_service(
        service_com_amazonaws_chimesdkvoice_chimesdktelephonyservice::EmulatedService::new(engine),
    );
    router
}

/// Create one connector and answer the `VoiceConnector` the create reported.
async fn create(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let created = call(router, "POST", "/voice-connectors", Some(body)).await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected HTTP 201, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    let connector = created.json(case)["VoiceConnector"].clone();
    assert!(
        connector.is_object(),
        "case {case:?}: expected a VoiceConnector object, got {connector}"
    );
    connector
}

/// The string a member of `connector` carries, or a panic naming the case and the member.
fn member(case: &str, connector: &Value, name: &str) -> String {
    connector[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {name} is not a string: {connector}"))
        .to_string()
}

/// RULE: a Voice Connector always HAS a network type — the one its create named, or the
/// service's default when the create named none — and every operation that reports a
/// connector reports that stored value: the create, the read, the listing and the update
/// alike, with the update (whose input declares no network type) leaving it as it stands.
#[tokio::test]
async fn every_response_reports_the_connectors_stored_network_type() {
    let router = emulator();

    // The rows span what the rule generalises over: each value the enum admits, named
    // explicitly, and the create that names none — plus the encryption flag and a named
    // Region, so the defaulting cannot be keyed to one request's shape.
    let mut rows: Vec<(String, Option<&str>, bool, Option<&str>)> = vec![
        ("no network type named".to_string(), None, true, None),
        (
            "no network type named, encryption off".to_string(),
            None,
            false,
            None,
        ),
        (
            "no network type named, in another Region".to_string(),
            None,
            true,
            Some("eu-west-1"),
        ),
    ];
    for network in NETWORK_TYPES {
        rows.push((format!("network type {network}"), Some(network), true, None));
        rows.push((
            format!("network type {network} in another Region"),
            Some(network),
            true,
            Some("ap-southeast-2"),
        ));
    }

    for (case, requested, require_encryption, region) in rows {
        let mut body = json!({
            "Name": "projected-connector",
            "RequireEncryption": require_encryption,
        });
        if let Some(network) = requested {
            body["NetworkType"] = json!(network);
        }
        if let Some(region) = region {
            body["AwsRegion"] = json!(region);
        }
        let expected = requested.unwrap_or(DEFAULT_NETWORK_TYPE);

        let created = create(&router, &case, body).await;
        let id = member(&case, &created, "VoiceConnectorId");
        assert_eq!(
            created["NetworkType"],
            json!(expected),
            "case {case:?}: the create must report NetworkType {expected:?}, got {}",
            created["NetworkType"]
        );

        // The read reports the stored connector, so it reports the same value — twice,
        // because a read must not change what a later caller sees.
        for attempt in 1..=2 {
            let fetched = call(&router, "GET", &format!("/voice-connectors/{id}"), None).await;
            assert_eq!(
                fetched.status, 200,
                "case {case:?}: read {attempt} expected HTTP 200, got {}",
                fetched.status
            );
            assert_eq!(
                fetched.json(&case)["VoiceConnector"]["NetworkType"],
                json!(expected),
                "case {case:?}: read {attempt} must report NetworkType {expected:?}, got {}",
                fetched.json(&case)["VoiceConnector"]["NetworkType"]
            );
        }

        // The listing projects the same record, so the member is there too.
        let listed = call(&router, "GET", "/voice-connectors?max-results=100", None).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: the listing expected HTTP 200, got {}",
            listed.status
        );
        let body = listed.json(&case);
        let entry = body["VoiceConnectors"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: VoiceConnectors is not a list: {body}"))
            .iter()
            .find(|entry| entry["VoiceConnectorId"] == json!(id))
            .unwrap_or_else(|| panic!("case {case:?}: the listing omits {id}"))
            .clone();
        assert_eq!(
            entry["NetworkType"],
            json!(expected),
            "case {case:?}: the listing must report NetworkType {expected:?}, got {}",
            entry["NetworkType"]
        );

        // An update declares no network type, so the stored one survives the write and is
        // what the update's own answer — and the read after it — reports.
        let updated = call(
            &router,
            "PUT",
            &format!("/voice-connectors/{id}"),
            Some(json!({ "Name": "renamed-connector", "RequireEncryption": !require_encryption })),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: the update expected HTTP 200, got {} with body {:?}",
            updated.status,
            String::from_utf8_lossy(&updated.body)
        );
        assert_eq!(
            updated.json(&case)["VoiceConnector"]["NetworkType"],
            json!(expected),
            "case {case:?}: the update must report NetworkType {expected:?}, got {}",
            updated.json(&case)["VoiceConnector"]["NetworkType"]
        );
        let after = call(&router, "GET", &format!("/voice-connectors/{id}"), None).await;
        assert_eq!(
            after.json(&case)["VoiceConnector"]["NetworkType"],
            json!(expected),
            "case {case:?}: the read after the update must report NetworkType {expected:?}, \
             got {}",
            after.json(&case)["VoiceConnector"]["NetworkType"]
        );
    }
}

/// One request ADDRESSED to `host`, so a case can drive the reading of which endpoint a
/// request reached: the sibling suite's `call` always addresses one of Amazon Web Services'
/// own hosts, which is what an SDK-built request carries.
async fn call_addressed_to(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path_and_query: &str,
    body: Option<Value>,
) -> Reply {
    let body_bytes = match body {
        Some(value) => Bytes::from(serde_json::to_vec(&value).expect("serializable request body")),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(path_and_query)
        .header("host", host)
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(body_bytes)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|named| named.to_str().ok())
        .map(str::to_string);
    Reply {
        status,
        body: response.into_body(),
        error_type,
    }
}

/// The addresses this emulator can be reached at, with the host a Voice Connector announces
/// its outbound SIP traffic at when it is created through a request that arrived there.
///
/// The rows span both readings the rule takes — the endpoint the REQUEST addressed when that
/// is the emulator's own, and the address this process is SERVED at otherwise — and the
/// forms each takes: a loopback literal with a port, a loopback name with another port, a
/// name with no port at all, a routable address, a bracketed IPv6 literal (which no bare
/// hostname can carry) and the base of an emulator served on no port at all
/// (`smithy_server_runtime::UNSERVED_URL_BASE`, the base of one embedded in another
/// process). The loopback zone — the interface the core binds its listeners on — stands in
/// wherever neither reading names a host this emulator can be dialled by.
///
/// (case, the host the request addresses, the base this emulator is served at, the host it
/// announces)
const REACHED_ADDRESSES: [(&str, &str, &str, &str); 8] = [
    (
        "a request that reached the emulator's own endpoint",
        "127.0.0.1:9297",
        "https://127.0.0.1:9297",
        "127.0.0.1",
    ),
    (
        "a request that reached it by a loopback name",
        "localhost:39355",
        "https://localhost:39355",
        "localhost",
    ),
    (
        "an AWS host on an emulator served at an address",
        AWS_ENDPOINT_HOST,
        "https://127.0.0.1:9297",
        "127.0.0.1",
    ),
    (
        "an emulator served at a name with a port",
        AWS_ENDPOINT_HOST,
        "https://emulator.test:39355",
        "emulator.test",
    ),
    (
        "an emulator served at a name with no port",
        AWS_ENDPOINT_HOST,
        "https://emulator-host",
        "emulator-host",
    ),
    (
        "an emulator served at a routable address",
        AWS_ENDPOINT_HOST,
        "https://198.51.100.7:8443",
        "198.51.100.7",
    ),
    (
        "an emulator served at a bracketed IPv6 literal",
        AWS_ENDPOINT_HOST,
        "https://[::1]:8443",
        LOOPBACK_ZONE,
    ),
    (
        "an emulator served on no port at all",
        AWS_ENDPOINT_HOST,
        smithy_server_runtime::UNSERVED_URL_BASE,
        LOOPBACK_ZONE,
    ),
];

/// RULE: a host this emulator hands a client back to DIAL is an address this emulator is
/// reached at — the endpoint the request itself addressed when that is the emulator's own,
/// else the address this process is served at — as a bare hostname, and never a name in a
/// zone Amazon Web Services publishes its own names in; every operation that reports a
/// connector reports the one host its record holds.
#[tokio::test]
async fn every_reported_outbound_host_is_an_address_this_emulator_is_reached_at() {
    for (case, addressed, base, announced) in REACHED_ADDRESSES {
        let router = emulator_served_at(base);
        // Two Regions per case: where this process is reached is a property of the PROCESS
        // and of the request, not of the Region a connector was created in.
        for region in ["us-east-1", "eu-west-1"] {
            let case = format!("{case} in {region}");
            let created = call_addressed_to(
                &router,
                addressed,
                "POST",
                "/voice-connectors",
                Some(json!({
                    "Name": "dialable-connector",
                    "RequireEncryption": true,
                    "AwsRegion": region,
                })),
            )
            .await;
            assert_eq!(
                created.status, 201,
                "case {case:?}: expected HTTP 201, got {} with body {:?}",
                created.status,
                String::from_utf8_lossy(&created.body)
            );
            let created = created.json(&case)["VoiceConnector"].clone();
            let id = member(&case, &created, "VoiceConnectorId");

            // Every later read projects the stored host, whatever host the reading request
            // itself addressed — so a connector is announced at one stable address.
            let fetched = call(&router, "GET", &format!("/voice-connectors/{id}"), None).await;
            let listed = call(&router, "GET", "/voice-connectors?max-results=100", None).await;
            let listed_body = listed.json(&case);
            let entry = listed_body["VoiceConnectors"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: VoiceConnectors is not a list"))
                .iter()
                .find(|entry| entry["VoiceConnectorId"] == json!(id))
                .unwrap_or_else(|| panic!("case {case:?}: the listing omits {id}"))
                .clone();
            let updated = call(
                &router,
                "PUT",
                &format!("/voice-connectors/{id}"),
                Some(json!({ "Name": "redialable", "RequireEncryption": false })),
            )
            .await;

            for (operation, reported) in [
                ("CreateVoiceConnector", member(&case, &created, "OutboundHostName")),
                (
                    "GetVoiceConnector",
                    member(&case, &fetched.json(&case)["VoiceConnector"], "OutboundHostName"),
                ),
                ("ListVoiceConnectors", member(&case, &entry, "OutboundHostName")),
                (
                    "UpdateVoiceConnector",
                    member(&case, &updated.json(&case)["VoiceConnector"], "OutboundHostName"),
                ),
            ] {
                assert_eq!(
                    reported, announced,
                    "case {case:?}: {operation} must report {announced:?}, got {reported:?}"
                );
                for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
                    assert!(
                        !reported.ends_with(suffix),
                        "case {case:?}: {operation} must name no endpoint of Amazon Web \
                         Services' own ({suffix}), got {reported:?}"
                    );
                }
                assert!(
                    !reported.contains("chime.aws"),
                    "case {case:?}: {operation} must name no zone of the real service's, got \
                     {reported:?}"
                );
                // A bare hostname: no scheme, no port and no path, because a SIP client
                // dials the value on the signalling port as it is.
                assert!(
                    !reported.contains("://")
                        && !reported.contains(':')
                        && !reported.contains('/'),
                    "case {case:?}: {operation} must report a bare hostname, got {reported:?}"
                );
            }
        }
    }
}
