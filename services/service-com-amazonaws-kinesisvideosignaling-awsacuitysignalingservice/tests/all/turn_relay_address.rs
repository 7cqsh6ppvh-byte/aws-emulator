// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS `GetIceServerConfig` hands a viewer for the TURN relay.
//!
//! The rule these cases assert, one level above the recorded case (one channel, one call,
//! one address):
//!
//! > Every address this plane announces for a client to DIAL names the host and port THIS
//! > emulator ANSWERS on — the endpoint this process is served at, which the core sets from
//! > the data port's post-bind address, else the one it is configured to serve on — never a
//! > host AWS publishes an endpoint at and never an address a request merely carried, in the
//! > `turn:`/`turns:` URI form `IceServer$Uris` documents.
//!
//! So a case asserts the announced authority as a PROPERTY as well as a value: it is the
//! authority of the base this process is served at, it names the interface this emulator's
//! listeners are bound on (an address of this process, by the tree's own reading of that
//! question), and it is none of the addressings the request carried.
//!
//! The rows span what the rule generalises over: the addressing a request carries (the served
//! endpoint itself, another of this emulator's own names, a bracketed IPv6 literal, a port
//! this process does not serve, a name carrying no port, one of AWS's own hosts) and the base
//! this process is served at (a port of its own, a bracketed IPv6 literal, a name carrying no
//! port, a trailing separator, no port at all) — none of which moves the answer. The
//! channel's region and name differ with the rows, because neither is part of the answer
//! either.

use std::sync::Arc;

use bytes::Bytes;
use engine::InMemoryEngine;
use service_com_amazonaws_kinesisvideosignaling_awsacuitysignalingservice as signaling;
use signaling::state::{
    ComAmazonawsKinesisvideosignalingAwsacuitysignalingserviceState as SignalingState,
    SignalingChannel,
};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

/// The route `GetIceServerConfig` is served at.
const GET_ICE_SERVER_CONFIG: &str = "/v1/get-ice-server-config";

/// The transports the answer offers the relay over, each as the URI scheme carrying it and
/// its `transport` parameter — the URI form `IceServer$Uris` documents
/// (`smithy_query(query="shape", shape="IceServer")`).
const RELAY_TRANSPORTS: [(&str, &str); 3] = [("turn", "udp"), ("turns", "udp"), ("turns", "tcp")];

/// An emulator carrying only this service, served at `base` when this process is served on
/// a port at all (`MultiServiceRouter::set_url_base`, which is what
/// `OperationContext::endpoint` reports).
fn emulator_served_at(base: Option<&str>) -> (Arc<InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These cases exercise the announced address, not SigV4: each request carries a
    // credential scope so the router can name the service, but no signature.
    router.set_request_authentication(false);
    router.register_service(signaling::EmulatedService::new(Arc::clone(&engine)));
    if let Some(base) = base {
        router.set_url_base(
            EndpointUrl::parse(base).unwrap_or_else(|| panic!("the base URL {base} must parse")),
        );
    }
    (engine, router)
}

/// Put a channel in the registry the way the Kinesis Video control plane's
/// `CreateSignalingChannel` does.
fn seed_channel(engine: &InMemoryEngine, arn: &str) {
    let channel = SignalingChannel::from_arn(arn)
        .unwrap_or_else(|| panic!("{arn} must parse as a signaling channel ARN"));
    let registered = engine
        .state::<SignalingState>()
        .lock()
        .register_channel(channel);
    assert!(
        registered,
        "case {arn:?}: the registry must accept the seeded channel"
    );
}

/// `GetIceServerConfig` for `arn`, from a client that addressed `authority`.
async fn get_ice_server_config(
    router: &MultiServiceRouter,
    authority: &str,
    arn: &str,
) -> (u16, serde_json::Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{authority}{GET_ICE_SERVER_CONFIG}"))
        .header("host", authority)
        .header("content-type", "application/json")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/kinesisvideo/aws4_request, \
             SignedHeaders=host, Signature=00",
        )
        .body(Bytes::from(
            serde_json::json!({ "ChannelARN": arn }).to_string(),
        ))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "the response body is not JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The `Uris` every ICE server of a 200 carries, having checked the answer holds one entry
/// per relay this service offers and that they all name one authority.
fn served_uris(case: &str, answer: &serde_json::Value) -> Vec<String> {
    let servers = answer
        .get("IceServerList")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: no IceServerList in {answer}"));
    assert_eq!(
        servers.len(),
        signaling::state::OFFERED_RELAYS,
        "case {case:?}: expected one ICE server per offered relay, got {servers:?}"
    );
    let per_server: Vec<Vec<String>> = servers
        .iter()
        .map(|server| {
            server
                .get("Uris")
                .and_then(serde_json::Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: no Uris in {server}"))
                .iter()
                .map(|uri| {
                    uri.as_str()
                        .unwrap_or_else(|| panic!("case {case:?}: a Uri is not a string"))
                        .to_string()
                })
                .collect()
        })
        .collect();
    for (index, uris) in per_server.iter().enumerate() {
        assert_eq!(
            uris, &per_server[0],
            "case {case:?}: every offered relay is reached at the one address this emulator \
             answers on, so ICE server {index} must carry {:?}, got {uris:?}",
            per_server[0]
        );
    }
    per_server
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: the answer announced no ICE server at all"))
}

/// The ONE authority every announced URI of a 200 names, having checked they agree on it and
/// carry the documented URI form: `scheme ":" host [":" port] "?transport=" transport`, with
/// no `//` authority marker, one URI per offered transport and in that order.
fn announced_authority(case: &str, uris: &[String]) -> String {
    assert_eq!(
        uris.len(),
        RELAY_TRANSPORTS.len(),
        "case {case:?}: expected one URI per offered transport, got {uris:?}"
    );
    let mut authority: Option<String> = None;
    for (uri, (scheme, transport)) in uris.iter().zip(RELAY_TRANSPORTS) {
        let rest = uri
            .strip_prefix(&format!("{scheme}:"))
            .unwrap_or_else(|| panic!("case {case:?}: expected a {scheme}: URI, got {uri:?}"));
        // The documented TURN URI form carries no `//` authority marker: a client parses
        // `scheme:host:port?transport=…` by that grammar.
        assert!(
            !rest.starts_with("//"),
            "case {case:?}: an announced URI must keep the documented TURN URI form, got \
             {uri:?}"
        );
        let named = rest
            .strip_suffix(&format!("?transport={transport}"))
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected ?transport={transport} on {uri:?}")
            })
            .to_string();
        match &authority {
            Some(first) => assert_eq!(
                &named, first,
                "case {case:?}: every announced URI must name one authority, got {uris:?}"
            ),
            None => authority = Some(named),
        }
    }
    authority.unwrap_or_else(|| panic!("case {case:?}: the answer announced no URI at all"))
}

/// Require that `authority` is an address of THIS emulator and of nothing else: it names the
/// interface this emulator's listeners are bound on, by the tree's own reading of that
/// question, and no host AWS publishes an endpoint at.
fn names_an_address_of_this_emulator(case: &str, authority: &str) {
    use service_common::data_plane_addressing as addressing;
    assert!(
        addressing::host_names_the_bound_interface(authority),
        "case {case:?}: the announced relay authority must name the interface this emulator \
         is bound on, got {authority:?}"
    );
    assert!(
        !addressing::addresses_an_aws_endpoint(authority),
        "case {case:?}: the announced relay authority must name no AWS endpoint, got \
         {authority:?}"
    );
    assert!(
        addressing::addressed_port(Some(authority)).is_some(),
        "case {case:?}: the announced relay authority must name the port a client dials, got \
         {authority:?}"
    );
}

/// One row: the address a client addressed, the address this process is served at, and the
/// authority every announced relay URI must then name.
struct AddressCase {
    case: &'static str,
    /// The channel the call asks about: its region and name differ along the rows and are
    /// part of no answer.
    arn: &'static str,
    /// The `host[:port]` the client addressed.
    addressed: &'static str,
    /// The base URL this process is served at, or `None` for an emulator served on no port.
    served_base: Option<&'static str>,
    /// The `host:port` every announced relay URI must name.
    expected_authority: &'static str,
}

#[tokio::test]
async fn every_announced_relay_uri_names_an_address_this_emulator_is_served_at() {
    let cases = [
        AddressCase {
            case: "the loopback endpoint the client addressed, which is the served one",
            arn: "arn:aws:kinesisvideo:us-west-2:123456789012:channel/probe-channel/1700000000",
            addressed: "127.0.0.1:9297",
            served_base: Some("https://127.0.0.1:9297"),
            expected_authority: "127.0.0.1:9297",
        },
        AddressCase {
            case: "another port of the same emulator",
            arn: "arn:aws:kinesisvideo:eu-west-2:000000000001:channel/second.channel_2/1",
            addressed: "127.0.0.1:18443",
            served_base: Some("https://127.0.0.1:18443"),
            expected_authority: "127.0.0.1:18443",
        },
        AddressCase {
            case: "another of this emulator's own names does not move the answer",
            arn: "arn:aws:kinesisvideo:ap-southeast-1:999999999999:channel/named-host/42",
            addressed: "localhost:9297",
            served_base: Some("https://127.0.0.1:9297"),
            expected_authority: "127.0.0.1:9297",
        },
        AddressCase {
            case: "a bracketed IPv6 addressing does not move the answer either",
            arn: "arn:aws:kinesisvideo:sa-east-1:123456789012:channel/ipv6-host/7",
            addressed: "[::1]:9297",
            served_base: Some("https://127.0.0.1:9297"),
            expected_authority: "127.0.0.1:9297",
        },
        AddressCase {
            case: "a served IPv6 endpoint keeps its brackets",
            arn: "arn:aws:kinesisvideo:ca-central-1:123456789012:channel/ipv6-served/8",
            addressed: "[::1]:9443",
            served_base: Some("https://[::1]:9443"),
            expected_authority: "[::1]:9443",
        },
        AddressCase {
            case: "a carried port this process does not serve is not announced",
            arn: "arn:aws:kinesisvideo:us-west-1:123456789012:channel/foreign-port/1700000001",
            addressed: "127.0.0.1:43577",
            served_base: Some("https://127.0.0.1:35713"),
            expected_authority: "127.0.0.1:35713",
        },
        AddressCase {
            case: "a loopback name carrying no port is not announced either",
            arn: "arn:aws:kinesisvideo:eu-central-1:123456789012:channel/no-port/1700000002",
            addressed: "localhost",
            served_base: Some("https://127.0.0.1:9297"),
            expected_authority: "127.0.0.1:9297",
        },
        AddressCase {
            case: "a served base naming no port is dialled on the port https implies",
            arn: "arn:aws:kinesisvideo:eu-north-1:123456789012:channel/implicit-port/1700000005",
            addressed: "localhost:39355",
            served_base: Some("https://localhost"),
            expected_authority: "localhost:443",
        },
        AddressCase {
            case: "a served base with a trailing path separator",
            arn: "arn:aws:kinesisvideo:ap-south-1:123456789012:channel/trailing-slash/1700000006",
            addressed: "127.0.0.1:9297",
            served_base: Some("https://127.0.0.1:9443/"),
            expected_authority: "127.0.0.1:9443",
        },
        AddressCase {
            case: "a client that addressed AWS's own host is told where this process is served",
            arn: "arn:aws:kinesisvideo:us-east-1:123456789012:channel/aws-addressed/1700000003",
            addressed: "kinesisvideo.us-east-1.amazonaws.com",
            served_base: Some("https://127.0.0.1:19297"),
            expected_authority: "127.0.0.1:19297",
        },
    ];

    for case in &cases {
        let (engine, router) = emulator_served_at(case.served_base);
        seed_channel(&engine, case.arn);

        let (status, answer) = get_ice_server_config(&router, case.addressed, case.arn).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200, got {status} with {answer}",
            case.case
        );

        let uris = served_uris(case.case, &answer);
        let authority = announced_authority(case.case, &uris);
        assert_eq!(
            authority, case.expected_authority,
            "case {:?}: expected the relay authority {:?}, got {authority:?}",
            case.case, case.expected_authority
        );
        names_an_address_of_this_emulator(case.case, &authority);
        // Nothing the request carried is announced, unless it happens to BE the address this
        // process is served at.
        if case.addressed != case.expected_authority {
            assert_ne!(
                authority, case.addressed,
                "case {:?}: the addressing a request carried must not be announced",
                case.case
            );
        }

        // The channel's own identity names no part of the address.
        let channel_name = case.arn.split('/').nth(1).expect("the ARN names a channel");
        let region = case
            .arn
            .split(':')
            .nth(3)
            .expect("the ARN names a region")
            .to_string();
        for uri in &uris {
            assert!(
                !uri.contains("amazonaws.com") && !uri.contains(&region),
                "case {:?}: an announced URI must name no AWS endpoint, got {uri:?}",
                case.case
            );
            assert!(
                !uri.contains(channel_name),
                "case {:?}: an announced URI must not name the channel ({channel_name}), got \
                 {uri:?}",
                case.case
            );
        }

        // The records the call stored carry the SAME addresses it answered with, so a
        // later read of them announces nothing else.
        let recorded = {
            let state = engine.state::<SignalingState>();
            let store = state.lock();
            let channel = store
                .resolve_channel(case.arn)
                .unwrap_or_else(|error| panic!("case {:?}: {error:?}", case.case));
            assert_eq!(
                channel.ice_servers.len(),
                signaling::state::OFFERED_RELAYS,
                "case {:?}: the call must record one issuance per offered relay, got {:?}",
                case.case,
                channel.ice_servers
            );
            channel
                .ice_servers
                .first()
                .unwrap_or_else(|| panic!("case {:?}: the call recorded no issuance", case.case))
                .uris
                .clone()
        };
        assert_eq!(
            recorded, uris,
            "case {:?}: the recorded issuance must carry the announced relay URIs",
            case.case
        );
    }
}

/// RULE, stated as the invariant it is: a credential set minted under this emulator's address
/// is never replayed under another — the issuance keeps its credentials for its whole
/// lifetime, and every call is answered with the address this process is served at, whichever
/// of this emulator's addresses the asking client used.
#[tokio::test]
async fn a_stored_credential_set_keeps_the_address_this_process_is_served_at() {
    const ARN: &str = "arn:aws:kinesisvideo:us-west-2:123456789012:channel/re-addressed/1700000000";
    const SERVED_AUTHORITY: &str = "127.0.0.1:9297";
    // The emulator is served at one address and addressed at several: the rows are the
    // endpoints one client after another addresses it on, in order, differing along the
    // spelling (a literal, a name, a bracketed IPv6 literal, a port this process does not
    // serve, one of AWS's own hosts).
    let addressings = [
        "127.0.0.1:9297",
        "localhost:9297",
        "[::1]:9297",
        "127.0.0.1:43577",
        "kinesisvideo.us-west-2.amazonaws.com",
    ];

    let (engine, router) = emulator_served_at(Some("https://127.0.0.1:9297"));
    seed_channel(&engine, ARN);

    let mut credentials: Option<(String, String)> = None;
    for addressed in addressings {
        let (status, answer) = get_ice_server_config(&router, addressed, ARN).await;
        assert_eq!(
            status, 200,
            "case {addressed:?}: expected HTTP 200, got {status} with {answer}"
        );

        let uris = served_uris(addressed, &answer);
        let authority = announced_authority(addressed, &uris);
        assert_eq!(
            authority, SERVED_AUTHORITY,
            "case {addressed:?}: expected the relay authority {SERVED_AUTHORITY:?}, got \
             {authority:?}"
        );
        names_an_address_of_this_emulator(addressed, &authority);

        let server = &answer["IceServerList"][0];
        let issued = (
            server["Username"]
                .as_str()
                .unwrap_or_else(|| panic!("case {addressed:?}: no Username in {server}"))
                .to_string(),
            server["Password"]
                .as_str()
                .unwrap_or_else(|| panic!("case {addressed:?}: no Password in {server}"))
                .to_string(),
        );
        match &credentials {
            // The credentials are the channel's and outlive the addressing: only the
            // address a client is sent to follows the call.
            Some(first) => assert_eq!(
                &issued, first,
                "case {addressed:?}: a repeat call must answer with the recorded credentials"
            ),
            None => credentials = Some(issued),
        }
    }
}

/// RULE, stated as the invariant it is: whatever a request CARRIES as its address, every
/// announced relay URI names the authority this process is SERVED at — so no client is ever
/// sent to an address this emulator does not answer on.
///
/// The rows differ along the addressing a request can carry (an address of a front end
/// between the client and this process, a routable host, a host naming a service, a name
/// with no port, the served endpoint itself under each of this emulator's own names) and
/// along the port this process is served on, which is the one every answer has to carry.
#[tokio::test]
async fn every_announced_relay_uri_names_the_authority_this_process_is_served_at() {
    const SERVED_PORTS: [u16; 3] = [9297, 35713, 18443];
    // One carried addressing per row, with the channel it asks about: the channel's name
    // and region are part of no answer, so they differ with the rows.
    let carried: [(&str, &str); 6] = [
        (
            "a front end between the client and this process",
            "arn:aws:kinesisvideo:us-west-2:123456789012:channel/front-end/1700000000",
        ),
        (
            "a routable host this process is not bound on",
            "arn:aws:kinesisvideo:eu-west-1:000000000001:channel/routable-host/1700000001",
        ),
        (
            "a host naming one of AWS's own endpoints",
            "arn:aws:kinesisvideo:ap-northeast-1:999999999999:channel/aws-host/1700000002",
        ),
        (
            "a loopback name carrying no port at all",
            "arn:aws:kinesisvideo:sa-east-1:123456789012:channel/no-port/1700000003",
        ),
        (
            "the loopback literal on the served port",
            "arn:aws:kinesisvideo:us-east-1:123456789012:channel/own-literal/1700000004",
        ),
        (
            "the loopback name on the served port",
            "arn:aws:kinesisvideo:us-east-2:123456789012:channel/own-name/1700000005",
        ),
    ];

    for served_port in SERVED_PORTS {
        let served_authority = format!("127.0.0.1:{served_port}");
        let (engine, router) = emulator_served_at(Some(&format!("https://{served_authority}")));
        for (index, (addressing, arn)) in carried.iter().enumerate() {
            // The addressings are built from the served port so the rows that carry a
            // DIFFERENT port stay different at every served port.
            let addressed = match index {
                0 => format!("127.0.0.1:{}", served_port + 1),
                1 => "10.0.0.7:8443".to_string(),
                2 => "kinesisvideo.us-west-2.amazonaws.com".to_string(),
                3 => "localhost".to_string(),
                4 => served_authority.clone(),
                _ => format!("localhost:{served_port}"),
            };
            let case = format!("{addressing} at the served port {served_port}");
            seed_channel(&engine, arn);

            let (status, answer) = get_ice_server_config(&router, &addressed, arn).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with {answer}"
            );

            let uris = served_uris(&case, &answer);
            let authority = announced_authority(&case, &uris);
            assert_eq!(
                authority, served_authority,
                "case {case:?}: expected the relay authority {served_authority:?}, got \
                 {authority:?}"
            );
            names_an_address_of_this_emulator(&case, &authority);
        }
    }
}

/// RULE: an emulator served on no port at all announces the address it is CONFIGURED to serve
/// on — an address of this emulator, with the port a client dials named — rather than the
/// host nothing resolves that such a process reports as its base, and rather than anything
/// the request carried.
#[tokio::test]
async fn an_emulator_served_on_no_port_announces_the_address_it_is_configured_to_serve_on() {
    const ARN: &str = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/unserved/1700000007";
    // The rows are the addressings a client of such a process can carry: one of this
    // emulator's own, a port it does not serve, and one of AWS's own hosts.
    let addressings = ["127.0.0.1:21443", "localhost", "kinesisvideo.us-east-1.amazonaws.com"];
    let configured = signaling::state::relay_authority(smithy_server_runtime::UNSERVED_URL_BASE);

    for addressed in addressings {
        let (engine, router) = emulator_served_at(None);
        seed_channel(&engine, ARN);

        let (status, answer) = get_ice_server_config(&router, addressed, ARN).await;
        assert_eq!(
            status, 200,
            "case {addressed:?}: expected HTTP 200, got {status} with {answer}"
        );
        let uris = served_uris(addressed, &answer);
        let authority = announced_authority(addressed, &uris);
        assert_eq!(
            authority, configured,
            "case {addressed:?}: expected the configured relay authority {configured:?}, got \
             {authority:?}"
        );
        names_an_address_of_this_emulator(addressed, &authority);
        assert!(
            !authority.contains("invalid"),
            "case {addressed:?}: the announced relay authority must not name the host an \
             unserved base reports, got {authority:?}"
        );
    }
}
