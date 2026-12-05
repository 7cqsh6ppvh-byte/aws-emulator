// SPDX-License-Identifier: CC0-1.0

//! The ICE-SERVER SET `GetIceServerConfig` answers with.
//!
//! The rule these cases assert, one level above the recorded case (one channel, one call,
//! two ICE servers):
//!
//! > `GetIceServerConfigResponse$IceServerList` carries ONE `IceServer` per relay the
//! > service offers the channel — the whole set the channel holds, more than one of them —
//! > each with its own `Uris` (one per offered transport), its own `Username` and
//! > `Password`, and a `Ttl` inside the modelled `IceServer$Ttl` range; the set is the
//! > CHANNEL's, so every viewer asking inside its lifetime is answered with exactly that
//! > set, and an issuance the clock has run down is reissued as a whole set.
//!
//! The rows span what the rule generalises over: the channel (region, account, name,
//! creation id), the lifetime it issues (the default, each modelled bound), the viewer
//! asking (a named client, an id the modelled pattern does not admit, no client at all) and
//! whether the request names the `Service`. None of those changes the cardinality of the
//! answer or the address the entries name — only the credentials differ between entries.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use engine::InMemoryEngine;
use service_com_amazonaws_kinesisvideosignaling_awsacuitysignalingservice as signaling;
use signaling::state::{
    ComAmazonawsKinesisvideosignalingAwsacuitysignalingserviceState as SignalingState,
    SignalingChannel, MAX_ICE_CREDENTIAL_TTL_SECS, MIN_ICE_CREDENTIAL_TTL_SECS, OFFERED_RELAYS,
};
use smithy_server_runtime::MultiServiceRouter;

/// The route `GetIceServerConfig` is served at.
const GET_ICE_SERVER_CONFIG: &str = "/v1/get-ice-server-config";

/// The EMULATOR'S OWN endpoint a client on this machine addresses it at, and the base this
/// process is served at in these cases: the one address the answer may name.
const OWN_ENDPOINT: &str = "127.0.0.1:9297";

/// The transports one relay is offered over, each as the URI scheme carrying it and its
/// `transport` parameter — the URI form `IceServer$Uris` documents
/// (`smithy_query(query="shape", shape="IceServer")`).
const RELAY_TRANSPORTS: [(&str, &str); 3] = [("turn", "udp"), ("turns", "udp"), ("turns", "tcp")];

/// An emulator carrying only this service, served at [`OWN_ENDPOINT`].
fn emulator() -> (Arc<InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These cases exercise the answered set, not SigV4: each request carries a credential
    // scope so the router can name the service, but no signature.
    router.set_request_authentication(false);
    router.register_service(signaling::EmulatedService::new(Arc::clone(&engine)));
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(&format!("https://{OWN_ENDPOINT}"))
            .expect("the served base parses"),
    );
    (engine, router)
}

/// Put a channel in the registry the way the Kinesis Video control plane's
/// `CreateSignalingChannel` does, then apply `tune` to it.
fn seed_channel(engine: &InMemoryEngine, arn: &str, tune: impl FnOnce(&mut SignalingChannel)) {
    let mut channel = SignalingChannel::from_arn(arn)
        .unwrap_or_else(|| panic!("{arn} must parse as a signaling channel ARN"));
    tune(&mut channel);
    let registered = engine
        .state::<SignalingState>()
        .lock()
        .register_channel(channel);
    assert!(
        registered,
        "case {arn:?}: the registry must accept the seeded channel"
    );
}

/// One `GetIceServerConfig` call with `body`, answered as (status, parsed JSON).
async fn get_ice_server_config(
    router: &MultiServiceRouter,
    body: &str,
) -> (u16, serde_json::Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{OWN_ENDPOINT}{GET_ICE_SERVER_CONFIG}"))
        .header("host", OWN_ENDPOINT)
        .header("content-type", "application/json")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/kinesisvideo/aws4_request, \
             SignedHeaders=host, Signature=00",
        )
        .body(Bytes::from(body.to_string()))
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

/// One ICE server of an answer, read off the wire.
///
/// `Debug` is written by hand so the minted `password` is never rendered into an assertion
/// message, the way the stored record does it (`crate::state::IceServerRecord`): what a
/// failing case needs to name is which entry diverged and the address and lifetime it
/// carried, not the secret the caller alone is meant to hold.
#[derive(Clone, PartialEq, Eq)]
struct AnsweredServer {
    uris: Vec<String>,
    username: String,
    password: String,
    ttl: i64,
}

impl std::fmt::Debug for AnsweredServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AnsweredServer")
            .field("uris", &self.uris)
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("ttl", &self.ttl)
            .finish()
    }
}

/// Every ICE server a 200 carries, in the order the answer lists them.
fn answered_servers(case: &str, answer: &serde_json::Value) -> Vec<AnsweredServer> {
    answer
        .get("IceServerList")
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: no IceServerList in {answer}"))
        .iter()
        .map(|server| AnsweredServer {
            uris: server
                .get("Uris")
                .and_then(serde_json::Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: no Uris in {server}"))
                .iter()
                .map(|uri| {
                    uri.as_str()
                        .unwrap_or_else(|| panic!("case {case:?}: a Uri is not a string"))
                        .to_string()
                })
                .collect(),
            username: server
                .get("Username")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: no Username in {server}"))
                .to_string(),
            password: server
                .get("Password")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: no Password in {server}"))
                .to_string(),
            ttl: server
                .get("Ttl")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or_else(|| panic!("case {case:?}: no Ttl in {server}")),
        })
        .collect()
}

/// Require that `servers` is the set the rule owes: one entry per offered relay, more than
/// one of them, each carrying the documented URI form at the one address this emulator
/// answers on, a `Ttl` inside the modelled range, and credentials of its own.
fn assert_is_the_offered_set(case: &str, servers: &[AnsweredServer], expected_ttl: i32) {
    const { assert!(OFFERED_RELAYS > 1, "the service offers more than one relay") };
    assert_eq!(
        servers.len(),
        OFFERED_RELAYS,
        "case {case:?}: expected one ICE server per offered relay ({OFFERED_RELAYS}), got \
         {servers:?}"
    );
    for (index, server) in servers.iter().enumerate() {
        let expected_uris: Vec<String> = RELAY_TRANSPORTS
            .iter()
            .map(|(scheme, transport)| format!("{scheme}:{OWN_ENDPOINT}?transport={transport}"))
            .collect();
        assert_eq!(
            server.uris, expected_uris,
            "case {case:?}: ICE server {index} must offer the relay over every transport at \
             the address this emulator answers on, expected {expected_uris:?}, got {:?}",
            server.uris
        );
        assert_eq!(
            server.ttl,
            i64::from(expected_ttl),
            "case {case:?}: ICE server {index} must report Ttl {expected_ttl}, got {}",
            server.ttl
        );
        assert!(
            (i64::from(MIN_ICE_CREDENTIAL_TTL_SECS)..=i64::from(MAX_ICE_CREDENTIAL_TTL_SECS))
                .contains(&server.ttl),
            "case {case:?}: ICE server {index} reports Ttl {} outside the modelled range, got \
             {server:?}",
            server.ttl
        );
        assert!(
            !server.username.is_empty() && !server.password.is_empty(),
            "case {case:?}: ICE server {index} must carry credentials of its own, got {server:?}"
        );
    }
    // Each offered relay is logged in to with a credential set of ITS OWN, as AWS answers
    // one credential set per relay: no two entries share a password.
    for (index, server) in servers.iter().enumerate() {
        for (other_index, other) in servers.iter().enumerate() {
            if index == other_index {
                continue;
            }
            assert!(
                server.password != other.password,
                "case {case:?}: ICE servers {index} and {other_index} must each carry their own \
                 credential set, got one password shared across {servers:?}"
            );
        }
    }
}

/// One row: the channel the call asks about, the lifetime it issues, and what the request
/// names beside its `ChannelARN`.
struct SetCase {
    case: &'static str,
    arn: &'static str,
    channel_ttl_secs: Option<i32>,
    client_id: Option<&'static str>,
    service: Option<&'static str>,
    expected_ttl: i32,
}

/// The request body a row sends.
fn request_body(case: &SetCase) -> String {
    let mut body = serde_json::Map::new();
    body.insert("ChannelARN".to_string(), case.arn.into());
    if let Some(client_id) = case.client_id {
        body.insert("ClientId".to_string(), client_id.into());
    }
    if let Some(service) = case.service {
        body.insert("Service".to_string(), service.into());
    }
    serde_json::Value::Object(body).to_string()
}

/// RULE: every answer carries the channel's WHOLE ICE-server set — one entry per offered
/// relay, each with its own credentials — and a repeat call inside its lifetime re-serves
/// exactly that set.
#[tokio::test]
async fn get_ice_server_config_answers_with_every_offered_ice_server() {
    let cases = [
        SetCase {
            case: "the default lifetime, a named viewer, Service named",
            arn: "arn:aws:kinesisvideo:us-west-2:123456789012:channel/probe-channel/1700000000",
            channel_ttl_secs: None,
            client_id: Some("viewer-1"),
            service: Some("TURN"),
            expected_ttl: 300,
        },
        SetCase {
            case: "another region and account, no Service named",
            arn: "arn:aws:kinesisvideo:eu-west-2:000000000001:channel/second.channel_2/1",
            channel_ttl_secs: None,
            client_id: Some("viewer_2"),
            service: None,
            expected_ttl: 300,
        },
        SetCase {
            case: "a channel issuing the modelled minimum lifetime, no viewer named",
            arn: "arn:aws:kinesisvideo:ap-southeast-1:999999999999:channel/short-lived/42",
            channel_ttl_secs: Some(MIN_ICE_CREDENTIAL_TTL_SECS),
            client_id: None,
            service: None,
            expected_ttl: MIN_ICE_CREDENTIAL_TTL_SECS,
        },
        SetCase {
            case: "a channel issuing the modelled maximum lifetime",
            arn: "arn:aws:kinesisvideo:sa-east-1:123456789012:channel/long-lived/1700000002",
            channel_ttl_secs: Some(MAX_ICE_CREDENTIAL_TTL_SECS),
            client_id: Some("viewer-4"),
            service: Some("TURN"),
            expected_ttl: MAX_ICE_CREDENTIAL_TTL_SECS,
        },
        SetCase {
            case: "a ClientId the modelled pattern does not admit, which AWS still serves",
            arn: "arn:aws:kinesisvideo:us-east-2:123456789012:channel/loose-client/1700000003",
            channel_ttl_secs: None,
            client_id: Some("not a valid client id!"),
            service: None,
            expected_ttl: 300,
        },
    ];

    for case in &cases {
        let (engine, router) = emulator();
        seed_channel(&engine, case.arn, |channel| {
            if let Some(ttl) = case.channel_ttl_secs {
                channel.ice_credential_ttl_secs = ttl;
            }
        });

        let body = request_body(case);
        let (status, answer) = get_ice_server_config(&router, &body).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200, got {status} with {answer}",
            case.case
        );
        let servers = answered_servers(case.case, &answer);
        assert_is_the_offered_set(case.case, &servers, case.expected_ttl);

        // The set is RECORDED on the channel, whole: the answer is read out of state, not
        // synthesized one entry at a time.
        let recorded = {
            let state = engine.state::<SignalingState>();
            let store = state.lock();
            let channel = store
                .resolve_channel(case.arn)
                .unwrap_or_else(|error| panic!("case {:?}: {error:?}", case.case));
            channel.ice_servers.clone()
        };
        assert_eq!(
            recorded.len(),
            servers.len(),
            "case {:?}: the channel must record one issuance per answered ICE server, got {:?}",
            case.case,
            recorded
        );
        for (index, held) in recorded.iter().enumerate() {
            assert_eq!(
                (held.uris.clone(), held.username.clone()),
                (servers[index].uris.clone(), servers[index].username.clone()),
                "case {:?}: ICE server {index} must be the recorded issuance",
                case.case
            );
            assert!(
                held.password == servers[index].password,
                "case {:?}: ICE server {index} must carry the recorded issuance's password, got \
                 {:?} beside the record {held:?}",
                case.case,
                servers[index]
            );
        }

        // A repeat call inside the lifetime re-serves THAT set: same entries, same order.
        let (repeat_status, repeat) = get_ice_server_config(&router, &body).await;
        assert_eq!(
            repeat_status, 200,
            "case {:?}: a repeat call must succeed, got {repeat_status} with {repeat}",
            case.case
        );
        let repeated = answered_servers(case.case, &repeat);
        assert_is_the_offered_set(case.case, &repeated, case.expected_ttl);
        for (index, server) in repeated.iter().enumerate() {
            assert_eq!(
                server.username, servers[index].username,
                "case {:?}: a repeat call must re-serve ICE server {index} of the recorded set, \
                 got {server:?}",
                case.case
            );
            assert!(
                server.password == servers[index].password,
                "case {:?}: a repeat call must re-serve ICE server {index}'s own credential, got \
                 {server:?} beside {:?}",
                case.case,
                servers[index]
            );
        }
    }
}

/// RULE, on the clock: an issuance the clock has run down is reissued as a WHOLE set — every
/// entry is replaced and the answer still carries one entry per offered relay.
///
/// The clock is advanced by moving the STORED issuance's own `issued_at` back, which is the
/// same thing from the handler's side: the anchor is the instant the first call recorded, so
/// nothing here reads the wall clock or waits for it.
#[tokio::test]
async fn an_expired_ice_server_set_is_reissued_whole() {
    const ARN: &str = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/expiring-set/1700000000";
    let (engine, router) = emulator();
    seed_channel(&engine, ARN, |_| {});

    let body = format!(r#"{{"ChannelARN":"{ARN}","ClientId":"viewer-1"}}"#);
    let (status, first) = get_ice_server_config(&router, &body).await;
    assert_eq!(status, 200, "expected HTTP 200, got {status} with {first}");
    let stale = answered_servers("the first call", &first);
    assert_is_the_offered_set("the first call", &stale, 300);

    // Age the whole recorded set well past its own lifetime.
    let state = engine.state::<SignalingState>();
    {
        let mut store = state.lock();
        let channel = store
            .resolve_channel_mut(ARN)
            .expect("the channel is registered");
        for held in &mut channel.ice_servers {
            held.issued_at -= Duration::from_secs(3_600);
        }
    }

    let (status, answer) = get_ice_server_config(&router, &body).await;
    assert_eq!(status, 200, "expected HTTP 200, got {status} with {answer}");
    let reissued = answered_servers("the call after the lifetime", &answer);
    assert_is_the_offered_set("the call after the lifetime", &reissued, 300);
    for (index, server) in reissued.iter().enumerate() {
        assert!(
            stale
                .iter()
                .all(|previous| previous.password != server.password),
            "ICE server {index} of an expired set must be reissued, got {server:?} beside \
             {stale:?}"
        );
    }
}
