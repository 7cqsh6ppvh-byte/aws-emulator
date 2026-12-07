// SPDX-License-Identifier: CC0-1.0

//! An object KEY that looks like a relative PATH, driven over a real socket: the request line
//! this service is handed carries the key's `.`, `..` and empty segments verbatim, and what the
//! store holds is the key those characters spell.
//!
//! The rule under test is the one the sibling suites
//! ([`super::relative_path_segment_keys`], [`super::opaque_object_key_segments`]) state over an
//! in-process request: an object key is "a sequence of Unicode characters whose UTF-8 encoding
//! is at most 1,024 bytes long" (`smithy_query(query="doc",shape="ObjectKey")`) — an OPAQUE
//! string, in which `.`, `..` and an empty segment are ordinary characters and not path
//! navigation. What is new here is WHERE the rule is asserted, and that is the whole point of
//! this suite:
//!
//! * the key travels in the REQUEST TARGET of a request written onto a TCP connection, so the
//!   whole server stack this emulator serves a client with — the HTTP reader, the routing seam
//!   and the greedy `{Key+}` label of `/{Bucket}/{Key+}` — sits between the characters the
//!   client wrote and the key the store holds. RFC 3986 dot-segment removal applied anywhere
//!   along it would store a key the client never named, and no in-process request can observe
//!   that layer;
//! * the key is then read back, headed, listed, rolled up under a delimiter and resolved as a
//!   copy source over that same connection form, so each address is asserted against the one
//!   store the write filled;
//! * and the key those segments would COLLAPSE to is a different key, which the bucket holds
//!   nothing at.
//!
//! The rows differ along which segment the key carries and where it sits: two parent segments
//! that climb back to the bucket root, a current-directory segment, an empty segment, and a key
//! that is nothing but a parent segment.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

use service_com_amazonaws_s3_amazons3::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::elements_of;
use super::relative_path_segment_keys::collapsed_form;

/// The router picks a service by the SigV4 credential scope's service field, so every request
/// carries one naming `s3`; this harness verifies no signature, exactly as the in-process ones
/// do.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=emulator-test-key/20260101/us-east-1/s3/aws4_request, \
     SignedHeaders=host, Signature=not-verified";

/// The endpoint host every request states it was addressed to: the Regional one, which carries
/// no bucket, so each request is PATH-STYLE and its target carries the bucket and the key.
const ENDPOINT_HOST: &str = "s3.us-east-1.amazonaws.com";

/// The bucket each test of this suite fills; one per test, since each serves its own emulator.
const BUCKET: &str = "wire-target-key-segments";

/// What one exchange answered: the status line's code and the body.
struct Served {
    status: u16,
    body: Vec<u8>,
}

impl Served {
    /// The body as text, for an XML document or an error envelope.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The text of every `<name>` element the body carries, in document order.
    fn elements(&self, name: &str) -> Vec<String> {
        elements_of(&self.text(), name)
    }

    /// The text of the first `<name>` element the body carries.
    fn element(&self, name: &str) -> Option<String> {
        self.elements(name).first().cloned()
    }
}

/// One request written onto its own connection to `port`, with `target` placed in the request
/// line EXACTLY as given — which is the whole reason this suite dials a socket rather than
/// building a request in process.
fn written(port: u16, method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Served {
    let mut socket = TcpStream::connect(("127.0.0.1", port))
        .unwrap_or_else(|error| panic!("the emulator must accept a connection: {error}"));
    let mut head = format!(
        "{method} {target} HTTP/1.1\r\nhost: {ENDPOINT_HOST}\r\n\
         authorization: {AUTHORIZATION}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    socket
        .write_all(head.as_bytes())
        .expect("the request head must be written");
    socket
        .write_all(body)
        .expect("the request body must be written");
    socket.flush().expect("the request must be flushed");
    let mut answered = Vec::new();
    socket
        .read_to_end(&mut answered)
        .expect("the answer must be read");
    let separator = answered
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or_else(|| panic!("{method} {target} answered no HTTP message"));
    let head = String::from_utf8_lossy(&answered[..separator]).to_string();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("{method} {target} answered no status: {head:?}"));
    Served {
        status,
        body: answered[separator + 4..].to_vec(),
    }
}

/// [`written`] driven off the runtime's workers, so the task serving the connection keeps
/// running while this one blocks on the socket.
async fn served(
    port: u16,
    method: &'static str,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) -> Served {
    tokio::task::spawn_blocking(move || {
        let borrowed: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        written(port, method, &target, &borrowed, &body)
    })
    .await
    .expect("the request must finish")
}

/// One S3 on its own engine, served on a loopback port of its own — the server stack a client
/// of this emulator reaches, rather than a request handed to the router in process. Answers the
/// port it listens on.
async fn serving() -> u16 {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    let (endpoint, _) = emulator_server::serve_on_ephemeral_port(router).await;
    endpoint
        .rsplit(':')
        .next()
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("{endpoint:?} names no port"))
}

/// The bucket this suite's objects live in, created over the same connection form.
async fn bucket(port: u16) {
    let created = served(port, "PUT", format!("/{BUCKET}"), Vec::new(), Vec::new()).await;
    assert_eq!(
        created.status,
        200,
        "the bucket must be created first, got {} with body {:?}",
        created.status,
        created.text()
    );
}

/// The bytes one key's object holds, so a read proves WHICH key it resolved.
fn body_of(key: &str) -> Vec<u8> {
    format!("bytes of {key}").into_bytes()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_targets_relative_segments_are_part_of_the_key_it_names() {
    let port = serving().await;
    bucket(port).await;

    // (the key, the prefix a delimiter rolls it up into — `None` for a key carrying no
    // delimiter at all, which is listed as a key of its own).
    let rows: [(&str, Option<&str>); 4] = [
        ("videos/2014/../../video1.wmv", Some("videos/")),
        ("videos/./clip.wmv", Some("videos/")),
        ("videos//clip.wmv", Some("videos/")),
        ("..", None),
    ];

    for (key, _) in rows {
        let body = body_of(key);
        let stored = served(
            port,
            "PUT",
            format!("/{BUCKET}/{key}"),
            Vec::new(),
            body.clone(),
        )
        .await;
        assert_eq!(
            stored.status,
            200,
            "case {key:?}: the write must be served, got {} with body {:?}",
            stored.status,
            stored.text()
        );

        let read = served(port, "GET", format!("/{BUCKET}/{key}"), Vec::new(), Vec::new()).await;
        assert_eq!(
            read.status,
            200,
            "case {key:?}: the key must read back, got {} with body {:?}",
            read.status,
            read.text()
        );
        assert_eq!(
            read.body,
            body,
            "case {key:?}: expected the bytes written to that key, got {:?}",
            read.text()
        );

        let headed = served(
            port,
            "HEAD",
            format!("/{BUCKET}/{key}"),
            Vec::new(),
            Vec::new(),
        )
        .await;
        assert_eq!(
            headed.status, 200,
            "case {key:?}: the head of that key must be served, got {}",
            headed.status
        );

        // A copy whose SOURCE names the same key resolves to that exact object, and the copy
        // holds its bytes.
        let destination = format!("copies/{}", key.replace('/', "_"));
        let copied = served(
            port,
            "PUT",
            format!("/{BUCKET}/{destination}"),
            vec![("x-amz-copy-source".to_string(), format!("/{BUCKET}/{key}"))],
            Vec::new(),
        )
        .await;
        assert_eq!(
            copied.status,
            200,
            "case {key:?}: a copy from that key must be served, got {} with body {:?}",
            copied.status,
            copied.text()
        );
        let copy_read = served(
            port,
            "GET",
            format!("/{BUCKET}/{destination}"),
            Vec::new(),
            Vec::new(),
        )
        .await;
        assert_eq!(
            copy_read.body,
            body,
            "case {key:?}: the copy must hold the source's bytes, got {:?}",
            copy_read.text()
        );

        // And the key those segments would COLLAPSE to is another key, which holds nothing: it
        // was never written, and no address resolved to it.
        if let Some(collapsed) = collapsed_form(key) {
            let other = served(
                port,
                "GET",
                format!("/{BUCKET}/{collapsed}"),
                Vec::new(),
                Vec::new(),
            )
            .await;
            assert_eq!(
                other.status,
                404,
                "case {key:?}: the collapsed key {collapsed:?} is another key and holds \
                 nothing, got {} with body {:?}",
                other.status,
                other.text()
            );
        }
    }

    // The listing reports every one of those keys verbatim, beside the copy each was copied to.
    let listed = served(
        port,
        "GET",
        format!("/{BUCKET}?list-type=2"),
        Vec::new(),
        Vec::new(),
    )
    .await;
    assert_eq!(
        listed.status,
        200,
        "a listing must answer HTTP 200, got {} with body {:?}",
        listed.status,
        listed.text()
    );
    let keys = listed.elements("Key");
    for (key, _) in rows {
        assert!(
            keys.iter().any(|reported| reported == key),
            "the listing must report {key:?} verbatim, got {keys:?}"
        );
    }
    assert_eq!(
        listed.element("KeyCount").as_deref(),
        Some((rows.len() * 2).to_string().as_str()),
        "the listing must count every key the bucket holds — each written key and its copy — \
         got {:?} for {keys:?}",
        listed.element("KeyCount")
    );

    // And under a delimiter each rolls up into the prefix its own first segment names, exactly
    // as any other key does — a key carrying no delimiter staying a key of its own.
    let rolled = served(
        port,
        "GET",
        format!("/{BUCKET}?list-type=2&delimiter=%2F"),
        Vec::new(),
        Vec::new(),
    )
    .await;
    // The echoed request `<Prefix>` is the document's first one; the rolled-up prefixes are the
    // `<CommonPrefixes><Prefix>` entries after it.
    let prefixes: Vec<String> = rolled.elements("Prefix").into_iter().skip(1).collect();
    let rolled_keys = rolled.elements("Key");
    for (key, prefix) in rows {
        match prefix {
            Some(prefix) => assert!(
                prefixes.iter().any(|reported| reported == prefix),
                "case {key:?}: a delimiter listing must roll it up into {prefix:?}, got \
                 {prefixes:?}"
            ),
            None => assert!(
                rolled_keys.iter().any(|reported| reported == key),
                "case {key:?}: a key holding no delimiter must still be listed, got \
                 {rolled_keys:?}"
            ),
        }
    }
    assert_eq!(
        rolled.element("KeyCount").as_deref(),
        Some((rolled_keys.len() + prefixes.len()).to_string().as_str()),
        "a delimiter listing counts the entries of its page — {} keys and {} prefixes — got \
         {:?}",
        rolled_keys.len(),
        prefixes.len(),
        rolled.element("KeyCount")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn every_address_a_stored_key_is_read_at_takes_its_segments_verbatim() {
    let port = serving().await;
    bucket(port).await;
    let key = "videos/2014/../../video1.wmv";
    let stored = served(
        port,
        "PUT",
        format!("/{BUCKET}/{key}"),
        Vec::new(),
        body_of(key),
    )
    .await;
    assert_eq!(
        stored.status,
        200,
        "the write must be served, got {} with body {:?}",
        stored.status,
        stored.text()
    );

    // (the case, the request's method and target, the element the answer must carry). Every row
    // is another address this service reads a key at: the subresources of the object itself, the
    // three listings, and a listing whose PREFIX carries the same segments the key does.
    let rows: [(&str, &str, String, &str); 7] = [
        (
            "the object's tag set",
            "GET",
            format!("/{BUCKET}/{key}?tagging"),
            "TagSet",
        ),
        (
            "the object's acl",
            "GET",
            format!("/{BUCKET}/{key}?acl"),
            "AccessControlList",
        ),
        (
            "a v2 listing",
            "GET",
            format!("/{BUCKET}?list-type=2"),
            "Key",
        ),
        ("a v1 listing", "GET", format!("/{BUCKET}"), "Key"),
        (
            "a listing under a prefix of the key's own first segment",
            "GET",
            format!("/{BUCKET}?list-type=2&prefix=videos%2F"),
            "Key",
        ),
        (
            "a listing under a prefix carrying the same segments",
            "GET",
            format!("/{BUCKET}?list-type=2&prefix=videos%2F2014%2F..%2F"),
            "Key",
        ),
        (
            "a listing of the bucket's versions",
            "GET",
            format!("/{BUCKET}?versions"),
            "Key",
        ),
    ];

    for (case, method, target, element) in rows {
        let answer = served(port, method, target.clone(), Vec::new(), Vec::new()).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: {method} {target} must be served, got {} with body {:?}",
            answer.status,
            answer.text()
        );
        assert!(
            answer.element(element).is_some(),
            "case {case:?}: the answer must carry a <{element}> for the stored key, got {:?}",
            answer.text()
        );
        if element == "Key" {
            assert_eq!(
                answer.element("Key").as_deref(),
                Some(key),
                "case {case:?}: the key must be reported verbatim, got {:?} in {:?}",
                answer.element("Key"),
                answer.text()
            );
        }
    }

    // A multipart upload initiated at that key echoes the key it was initiated at.
    let initiated = served(
        port,
        "POST",
        format!("/{BUCKET}/{key}?uploads"),
        Vec::new(),
        Vec::new(),
    )
    .await;
    assert_eq!(
        initiated.status,
        200,
        "an initiation at that key must be served, got {} with body {:?}",
        initiated.status,
        initiated.text()
    );
    assert_eq!(
        initiated.element("Key").as_deref(),
        Some(key),
        "the initiation must echo the key it was initiated at, got {:?} in {:?}",
        initiated.element("Key"),
        initiated.text()
    );

    // And a delete that names the key in its request DOCUMENT rather than in the target removes
    // that key, which the listing then reports nothing at.
    let document = format!("<Delete><Object><Key>{key}</Key></Object></Delete>");
    let deleted = served(
        port,
        "POST",
        format!("/{BUCKET}?delete"),
        vec![("content-type".to_string(), "application/xml".to_string())],
        document.into_bytes(),
    )
    .await;
    assert_eq!(
        deleted.status,
        200,
        "the delete must be served, got {} with body {:?}",
        deleted.status,
        deleted.text()
    );
    assert_eq!(
        deleted.element("Key").as_deref(),
        Some(key),
        "the delete must report the key it removed verbatim, got {:?} in {:?}",
        deleted.element("Key"),
        deleted.text()
    );
    let emptied = served(
        port,
        "GET",
        format!("/{BUCKET}?list-type=2"),
        Vec::new(),
        Vec::new(),
    )
    .await;
    assert_eq!(
        emptied.element("KeyCount").as_deref(),
        Some("0"),
        "the deleted key must leave the bucket empty, got {:?}",
        emptied.text()
    );
}
