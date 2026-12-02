// SPDX-License-Identifier: CC0-1.0

//! What a client reaches when it dials a published `GraphqlApi$uris` entry WITH THE SCHEME
//! that entry names.
//!
//! The rule these cases assert, one level above the recorded case (one `CreateGraphqlApi`
//! whose `uris.GRAPHQL` / `uris.REALTIME` a client reads and then dials):
//!
//! > Every URL a GraphQL API publishes is dialable exactly as published: the authority is a
//! > socket this emulator answers on — the socket that endpoint is SERVED on, which is why it
//! > carries that socket's port rather than the port the control-plane call arrived on — and
//! > the scheme is one that very socket speaks. So a client that reads `uris.GRAPHQL` and
//! > opens an `https://` connection there has its GraphQL document EXECUTED, and a client
//! > that reads `uris.REALTIME` and opens a `wss://` WebSocket there completes the opening
//! > handshake and is acknowledged. The same address also serves the request in the clear,
//! > because encryption on it is negotiated in band, and every later read of the API
//! > publishes the URL that was dialled.
//!
//! The rows span what the rule generalises over: the API's authorization configuration (the
//! type it serves, a second provider set up beside it, and its visibility), and both
//! endpoints the family publishes with the scheme each is addressed over.
//!
//! What no other suite of this crate covers: every existing client of a published address
//! dials it IN THE CLEAR ([`crate::graphql_api_published_uri`],
//! [`crate::graphql_api_realtime_endpoint`]), so nothing yet holds the announced `https://`
//! and `wss://` to being schemes the announced socket actually speaks. These cases dial them
//! with a real TLS client.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

use crate::event_api_data_plane::{
    appsync, dial, emulator, encoded_auth_object, CLIENT_KEY,
};
use crate::graphql_api_mapping_template_resolvers::{install_schema, try_post_answer};
use crate::graphql_api_published_uri::split_uri;

/// How long a case waits for an answer on a published address, or for one WebSocket frame:
/// generous for a loaded test machine, and bounded so an address nothing serves fails
/// instead of hanging.
const ANSWER_DEADLINE: Duration = Duration::from_secs(30);

/// The two endpoints a GraphQL API publishes, with the scheme the `uris` entry of each one
/// names. Source: `GraphqlApi$uris` ("The URIs.") and `GraphqlApi$dns` ("The DNS records for
/// the API"), as `smithy_query(query="shape", shape="GraphqlApi")` documents them; the
/// service's own copy of the keys is `crate::state::GRAPHQL_ENDPOINT` /
/// `crate::state::REALTIME_ENDPOINT`.
const PUBLISHED: [(&str, &str); 2] = [("GRAPHQL", "https"), ("REALTIME", "wss")];

/// The path both endpoints serve; the service's own copy is
/// `service::graphql_api::query::GRAPHQL_PATH`.
const GRAPHQL_PATH: &str = "/graphql";

/// The subprotocol a GraphQL API's real-time client offers; the service's own copy is
/// `service::graphql_api::realtime::SUBPROTOCOL`.
const SUBPROTOCOL: &str = "graphql-ws";

/// The status a completed opening handshake carries (RFC 6455 §4.1).
const SWITCHING_PROTOCOLS: u16 = 101;

/// The schema every API of this suite is created with: one field, so a document that reaches
/// the published address can be answered with a value.
const SCHEMA: &str = "schema { query: Query }\n\ntype Query {\n  probe: String\n}\n";

/// The value that field resolves to, written by the resolver's own request template.
const PROBE: &str = "probe";

/// The `NONE` data source the field's resolver resolves against.
const DATA_SOURCE: &str = "local";

/// One row: the API created, and the case it stands for.
struct Row {
    case: &'static str,
    create: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an api authorizing with its own key",
            create: json!({
                "name": "published-scheme-keyed",
                "authenticationType": "API_KEY",
            }),
        },
        Row {
            case: "an api whose visibility is private",
            create: json!({
                "name": "published-scheme-private",
                "authenticationType": "API_KEY",
                "visibility": "PRIVATE",
            }),
        },
        Row {
            case: "an api with a second provider set up beside its key",
            create: json!({
                "name": "published-scheme-additional",
                "authenticationType": "API_KEY",
                "additionalAuthenticationProviders": [{"authenticationType": "AWS_IAM"}],
            }),
        },
    ]
}

#[tokio::test]
async fn a_published_uri_is_served_at_the_authority_and_over_the_scheme_it_names() {
    let router = emulator();

    for Row { case, create } in rows() {
        let (status, created) = appsync(&router, "POST", "/v1/apis", Some(create)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateGraphqlApi must answer 200, got {status} and {created}"
        );
        let api = created["graphqlApi"].clone();
        let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
        let api_key = create_key(&router, case, &api_id).await;
        install_schema(&router, &api_id, SCHEMA).await;
        create_resolver(&router, case, &api_id).await;

        // What the API published, parsed as a client parses it: the scheme, the authority
        // and the path of each entry, with the `dns` record of the same endpoint the bare
        // host of that URL.
        let mut dialled: Vec<(String, String)> = Vec::new();
        for (endpoint, scheme) in PUBLISHED {
            let label = format!("{case} ({endpoint})");
            let published = api["uris"][endpoint].as_str().unwrap_or_else(|| {
                panic!("case {label:?}: the api must publish this endpoint, got {api}")
            });
            let (announced, authority, path) = split_uri(&label, published);
            assert_eq!(
                (announced.as_str(), path.as_str()),
                (scheme, GRAPHQL_PATH),
                "case {label:?}: expected the scheme and path this endpoint is addressed \
                 over, got {published:?}"
            );
            assert_eq!(
                api["dns"][endpoint].as_str(),
                Some(::service_common::data_plane_addressing::host_only(&authority)),
                "case {label:?}: dns.{endpoint} must be the bare host of {published:?}, got \
                 {api}"
            );
            dialled.push((authority, path));
        }

        // The GRAPHQL entry, dialled over the TLS its own scheme names: the document is
        // EXECUTED at the address the API published.
        let (authority, path) = dialled[0].clone();
        let document = json!({"query": "query { probe }"});
        let fields: &[(&str, &str)] = &[("x-api-key", api_key.as_str())];
        let (status, answered) =
            post_over_tls(case, &authority, &path, &document, fields).await;
        assert_eq!(
            (status, answered["data"]["probe"].as_str()),
            (200, Some(PROBE)),
            "case {case:?}: the published https endpoint {authority}{path} must execute the \
             document, got {status} and {answered}"
        );

        // The same address serves the request in the clear as well, because what encryption
        // a connection carries is negotiated in band on it: ONE announced authority, both
        // schemes.
        let cleartext = try_post_answer(case, &authority, &path, "POST", &document, fields)
            .await
            .map(|(status, _fields, answered)| {
                (
                    status,
                    answered["data"]["probe"].as_str().map(str::to_string),
                )
            });
        assert_eq!(
            cleartext,
            Some((200, Some(PROBE.to_string()))),
            "case {case:?}: the published authority {authority} must serve the same request \
             in the clear, got {cleartext:?}"
        );

        // The REALTIME entry, dialled over the TLS its own scheme names: the opening
        // handshake completes and the connection is acknowledged.
        let (authority, path) = dialled[1].clone();
        let mut socket = handshake_over_tls(case, &authority, &path, &api_key).await;
        let acked = exchange(case, &mut socket, &json!({"type": "connection_init"})).await;
        assert_eq!(
            acked.as_ref().and_then(|frame| frame["type"].as_str()),
            Some("connection_ack"),
            "case {case:?}: the published wss endpoint {authority}{path} must acknowledge the \
             connection, got {acked:?}"
        );

        // And the API publishes the very URLs that were just dialled, so a client that reads
        // it back dials the same addresses.
        let (status, fetched) = appsync(&router, "GET", &format!("/v1/apis/{api_id}"), None).await;
        assert_eq!(
            (status, &fetched["graphqlApi"]["uris"]),
            (200, &api["uris"]),
            "case {case:?}: GetGraphqlApi must publish the uris the create did, got {fetched}"
        );
    }
}

/// Mint one API key for `api_id` and answer the key a client presents.
async fn create_key(router: &MultiServiceRouter, case: &str, api_id: &str) -> String {
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateApiKey must answer 200, got {key}"
    );
    key["apiKey"]["id"].as_str().unwrap_or_default().to_string()
}

/// Attach the one resolver this suite's field is answered by: a local resolver whose request
/// template writes the payload a `NONE` data source passes through.
async fn create_resolver(router: &MultiServiceRouter, case: &str, api_id: &str) {
    let (status, source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": DATA_SOURCE, "type": "NONE"})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateDataSource must answer 200, got {source}"
    );
    let (status, resolver) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Query/resolvers"),
        Some(json!({
            "fieldName": PROBE,
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "requestMappingTemplate":
                format!("{{\"version\": \"2017-02-28\", \"payload\": {{\"msg\": \"{PROBE}\"}}}}"),
            "responseMappingTemplate": "$util.toJson($ctx.result.msg)",
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateResolver must answer 200, got {resolver}"
    );
}

/// POST one document to a published address over TLS — the scheme the `GRAPHQL` entry names
/// — and answer the status and the parsed body.
async fn post_over_tls(
    case: &str,
    authority: &str,
    path: &str,
    body: &Value,
    fields: &[(&str, &str)],
) -> (u16, Value) {
    let mut stream = upgrade_to_tls(case, authority).await;
    let payload = body.to_string();
    let mut request = format!(
        "POST {path} HTTP/1.1\r\nhost: {authority}\r\ncontent-type: application/json\r\n\
         content-length: {}\r\nconnection: close\r\n",
        payload.len()
    );
    for (field, value) in fields {
        request.push_str(&format!("{field}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(&payload);
    stream
        .write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the published address must take the request, got {error}")
        });
    let answered = read_response(case, &mut stream).await;
    let (head, body) = answered.split_once("\r\n\r\n").unwrap_or_else(|| {
        panic!("case {case:?}: expected an HTTP response over TLS, got {answered:?}")
    });
    let status: u16 = head
        .split("\r\n")
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|status| status.parse().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a status line, got {head:?}"));
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

/// Read one whole HTTP response off an encrypted connection: until the body the head
/// declares has arrived, or until the connection ends, whichever comes first — so a case
/// never waits on a peer that has already said everything it will say.
async fn read_response<S>(case: &str, stream: &mut S) -> String
where
    S: AsyncRead + Unpin,
{
    let mut raw: Vec<u8> = Vec::new();
    loop {
        if complete(&raw) {
            break;
        }
        let mut chunk = [0u8; 4_096];
        match tokio::time::timeout(ANSWER_DEADLINE, stream.read(&mut chunk)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(read)) => raw.extend_from_slice(&chunk[..read]),
            Err(_elapsed) => panic!(
                "case {case:?}: the published address must answer within {ANSWER_DEADLINE:?}"
            ),
        }
    }
    String::from_utf8_lossy(&raw).to_string()
}

/// Whether `raw` already holds a whole HTTP response: its head, and as many body bytes as
/// the head's `content-length` declares.
fn complete(raw: &[u8]) -> bool {
    let text = String::from_utf8_lossy(raw);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let declared = head
        .split("\r\n")
        .filter_map(|line| line.split_once(": "))
        .find(|(field, _)| field.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok());
    declared.is_some_and(|length| body.len() >= length)
}

/// The socket a completed handshake over TLS gives a client.
type ClientSocket = tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>;

/// Complete an opening handshake against a published real-time address over TLS — the scheme
/// the `REALTIME` entry names — presenting the API's own key.
async fn handshake_over_tls(
    case: &str,
    authority: &str,
    path: &str,
    api_key: &str,
) -> ClientSocket {
    let stream = upgrade_to_tls(case, authority).await;
    // The authorization object travels in the handshake's `header` parameter, base64url
    // encoded, which is where a GraphQL API's real-time client puts a request's fields.
    let header = encoded_auth_object(&json!({"host": authority, "x-api-key": api_key}));
    let request = http::Request::builder()
        .uri(format!("wss://{authority}{path}?header={header}&payload=e30"))
        .header("host", authority.to_string())
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", CLIENT_KEY)
        .header("sec-websocket-protocol", SUBPROTOCOL)
        .body(())
        .expect("a well-formed handshake request");
    match tokio_tungstenite::client_async(request, stream).await {
        Ok((socket, response)) => {
            assert_eq!(
                response.status().as_u16(),
                SWITCHING_PROTOCOLS,
                "case {case:?}: a completed handshake must answer {SWITCHING_PROTOCOLS}"
            );
            assert_eq!(
                response
                    .headers()
                    .get("sec-websocket-protocol")
                    .and_then(|value| value.to_str().ok()),
                Some(SUBPROTOCOL),
                "case {case:?}: the answer must name the subprotocol this endpoint selected"
            );
            socket
        }
        Err(error) => panic!(
            "case {case:?}: the published wss address {authority}{path} must complete the \
             handshake, got {error}"
        ),
    }
}

/// Send one message and read the frame the endpoint answers with.
async fn exchange<S>(
    case: &str,
    socket: &mut tokio_tungstenite::WebSocketStream<S>,
    message: &Value,
) -> Option<Value>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the message must be sent, got {error}"));
    match tokio::time::timeout(ANSWER_DEADLINE, socket.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str(text.as_str()).ok(),
        _ => None,
    }
}

/// Dial `authority` and run the CLIENT side of a TLS handshake on the connection, which is
/// what a client that read an `https://` or `wss://` URL does.
///
/// The verifier accepts the certificate the EMULATOR'S OWN core generated for its listeners,
/// which is self-signed and names loopback: this client is the emulator's own test, dialling
/// a port the same process opened, so there is no authority to check it against.
async fn upgrade_to_tls(
    case: &str,
    authority: &str,
) -> tokio_rustls::client::TlsStream<TcpStream> {
    let connection = dial(case, authority).await.unwrap_or_else(|error| {
        panic!(
            "case {case:?}: the published address {authority:?} must accept a connection, got \
             {error}"
        )
    });
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("the provider supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptTheEmulatorsCertificate(provider)))
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let server_name =
        rustls::pki_types::ServerName::try_from("localhost").expect("localhost is a server name");
    connector
        .connect(server_name, connection)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the published address {authority:?} must speak the TLS its \
                 scheme names, got {error}"
            )
        })
}

/// See [`upgrade_to_tls`].
#[derive(Debug)]
struct AcceptTheEmulatorsCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptTheEmulatorsCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
