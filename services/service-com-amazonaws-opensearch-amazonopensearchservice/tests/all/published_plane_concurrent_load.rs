// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS a domain publishes, dialled as a client dials it: a TLS connection to the
//! `host:port` `DomainStatus$Endpoint` carries, with HTTP/1.1 spoken on it. Nothing here goes
//! through the emulator's front door — what is asserted is what a client configured with the
//! published value sees on the wire.
//!
//! The rule under test: **the address a domain publishes SERVES the requests a client sends it
//! concurrently: a burst of `_bulk` batches loaded from several connections at once is answered
//! `200` with a per-item `items` array each, every document it carried is in the index
//! afterwards, and no batch is shed. A cluster admits concurrent writes — that is what every
//! bulk ingest pipeline does — so the only answer a request may get instead is the engine's own
//! JSON envelope, never a body belonging to no protocol.**
//!
//! The burst is deliberately WIDER than the number of request bodies the address reads at once
//! (`emulator_server::listener_caps::MAX_HTTP_INFLIGHT`), so the case drives the admission
//! decision itself: a batch that arrives while the address is already reading its maximum
//! takes its turn rather than being refused. Every connection is opened before any request is
//! written and every writer waits on one barrier, so the batches really are in flight
//! together; nothing here sleeps or measures how long anything took.
//!
//! The control-plane harness comes from [`super::domain_lifecycle`], the created domain from
//! [`super::data_source_registry`] and the published address from
//! [`super::published_domain_address`]; this suite adds no second copy of them.

use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::data_source_registry::created_domain;
use super::domain_lifecycle::{settled_domain, Emulator, DEFAULT_ACCESS_KEY_ID, REGION};
use super::published_domain_address::{dialable_authority, published_endpoint};

/// The domain and the index the case drives.
const DOMAIN: &str = "concurrent-plane";
const INDEX: &str = "loaded";

/// How many batches are loaded at once, and how many documents each carries.
///
/// The count is past the request bodies one address reads at once, so the burst drives the
/// admission decision rather than fitting inside it.
const BATCHES: usize = ::emulator_server::listener_caps::MAX_HTTP_INFLIGHT + 8;
const DOCUMENTS_PER_BATCH: usize = 4;

/// One answer read off the wire: its status and its body as JSON.
#[derive(Debug)]
struct Wire {
    status: u16,
    body: Value,
    text: String,
}

/// The TLS connection a client opens to the published address, trusting the certificate this
/// emulator serves and nothing else.
async fn connect(
    address: &str,
) -> tokio_rustls::client::TlsStream<tokio::net::TcpStream> {
    let (host, port) = address
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("the published address must carry a port, got {address:?}"));
    let port: u16 = port
        .parse()
        .unwrap_or_else(|error| panic!("the published port must be a port: {error}"));
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(
            ::emulator_server::TlsCertificateAuthority::for_this_process()
                .der()
                .clone(),
        )
        .expect("the emulator's own certificate loads as a trust anchor");
    let client = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("the TLS client configures")
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
    let stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap_or_else(|error| {
            panic!("the published address {address:?} must accept a connection: {error}")
        });
    let server_name = rustls::pki_types::ServerName::try_from(host.trim_matches(['[', ']']).to_string())
        .unwrap_or_else(|error| panic!("{host:?} must be a server name: {error}"));
    connector
        .connect(server_name, stream)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "the certificate served at {address:?} must verify against the emulator's own \
                 authority: {error}"
            )
        })
}

/// Write one request on an open connection and read the whole answer back.
///
/// The request is signed the way every data-plane case of this crate signs one — the address
/// is the host it carries — and asks the connection to be closed after the answer, so the read
/// ends at the end of the body.
async fn exchange(
    mut tls: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    case: &str,
    address: &str,
    method: &str,
    path: &str,
    content_type: &str,
    payload: &[u8],
) -> Wire {
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: AWS4-HMAC-SHA256 \
         Credential={DEFAULT_ACCESS_KEY_ID}/20260101/{REGION}/es/aws4_request, \
         SignedHeaders=host, Signature=0\r\nContent-Type: {content_type}\r\nContent-Length: \
         {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let mut request = head.into_bytes();
    request.extend_from_slice(payload);
    tls.write_all(&request)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request must be written: {error}"));
    let mut raw = Vec::new();
    tls.read_to_end(&mut raw)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the answer must be read: {error}"));
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, answered) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("case {case:?}: expected an HTTP answer, got {text:?}"));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a status line, got {head:?}"));
    Wire {
        status,
        body: serde_json::from_str(answered).unwrap_or(Value::Null),
        text: answered.to_string(),
    }
}

/// The newline-delimited stream one batch loads: `DOCUMENTS_PER_BATCH` documents, each keyed
/// so no two batches write one id.
fn batch(index: &str, ordinal: usize) -> String {
    let mut stream = String::new();
    for document in 0..DOCUMENTS_PER_BATCH {
        let id = format!("b{ordinal}-d{document}");
        stream.push_str(
            &json!({ "index": { "_index": index, "_id": id } }).to_string(),
        );
        stream.push('\n');
        stream.push_str(&json!({ "batch": ordinal, "document": document }).to_string());
        stream.push('\n');
    }
    stream
}

/// RULE: every batch of a concurrent burst is served, and every document it carried is in the
/// index afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_bulk_batches_on_the_published_address_are_all_served() {
    let emulator = Emulator::new();
    created_domain(&emulator, DOMAIN).await;
    settled_domain(&emulator, DOMAIN).await;
    let address = published_endpoint(&emulator, DOMAIN, DOMAIN).await;
    assert!(
        dialable_authority(&address),
        "case \"the published address\": expected a bare host:port a client dials, got \
         {address:?}"
    );

    // ONE request first, on its own connection: the address answers HTTP on the wire at all,
    // and the index the burst loads into exists before it starts.
    let created = exchange(
        connect(&address).await,
        "the index create",
        &address,
        "PUT",
        &format!("/{INDEX}"),
        "application/json",
        json!({ "settings": { "index": { "number_of_shards": 1 } } })
            .to_string()
            .as_bytes(),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"the index create\": expected the address to serve it, got {} with {:?}",
        created.status, created.text
    );

    // Every connection is opened BEFORE any request is written, so the writes below are not
    // paced by handshakes.
    let mut connections = Vec::new();
    for ordinal in 0..BATCHES {
        connections.push((ordinal, connect(&address).await));
    }
    // One barrier every writer waits on: the batches are in flight together rather than one
    // after another, which is what the rule is about.
    let start = Arc::new(tokio::sync::Barrier::new(BATCHES));
    let mut loading = Vec::new();
    for (ordinal, tls) in connections {
        let start = Arc::clone(&start);
        let address = address.clone();
        loading.push(tokio::spawn(async move {
            let payload = batch(INDEX, ordinal);
            start.wait().await;
            let answered = exchange(
                tls,
                &format!("batch {ordinal}"),
                &address,
                "POST",
                &format!("/{INDEX}/_bulk"),
                "application/x-ndjson",
                payload.as_bytes(),
            )
            .await;
            (ordinal, answered)
        }));
    }

    let mut answered = Vec::new();
    for loaded in loading {
        answered.push(loaded.await.expect("each batch's task runs to its answer"));
    }
    answered.sort_by_key(|(ordinal, _)| *ordinal);

    for (ordinal, answer) in &answered {
        let case = format!("batch {ordinal}");
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected every concurrent batch to be served, got {} with {:?}",
            answer.status, answer.text
        );
        let items = answer.body["items"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            items.len(),
            DOCUMENTS_PER_BATCH,
            "case {case:?}: expected one item per document, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["errors"].as_bool(),
            Some(false),
            "case {case:?}: expected no item to carry an error, got {:?}",
            answer.body
        );
        for (document, item) in items.iter().enumerate() {
            assert_eq!(
                (
                    item["index"]["status"].as_u64(),
                    item["index"]["result"].as_str()
                ),
                (Some(201), Some("created")),
                "case {case:?} (document {document}): expected the item to report the write, \
                 got {item:?}"
            );
        }
    }

    // And the writes really landed: a refresh publishes them and the count is every document
    // of every batch.
    let refreshed = exchange(
        connect(&address).await,
        "the refresh",
        &address,
        "POST",
        &format!("/{INDEX}/_refresh"),
        "application/json",
        &[],
    )
    .await;
    assert_eq!(
        refreshed.status, 200,
        "case \"the refresh\": expected 200, got {} with {:?}",
        refreshed.status, refreshed.text
    );
    let counted = exchange(
        connect(&address).await,
        "the count",
        &address,
        "GET",
        &format!("/{INDEX}/_count"),
        "application/json",
        &[],
    )
    .await;
    assert_eq!(
        (counted.status, counted.body["count"].as_u64()),
        (
            200,
            Some((BATCHES * DOCUMENTS_PER_BATCH) as u64)
        ),
        "case \"the count\": expected every concurrently loaded document to be in the index, \
         got {} with {:?}",
        counted.status,
        counted.text
    );
}
