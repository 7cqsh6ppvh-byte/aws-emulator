// SPDX-License-Identifier: CC0-1.0

//! The address a `cloudfront-keyvaluestore` client dials for a store's DATA PLANE is built
//! by the client, out of the `KvsARN` the CloudFront control plane handed it, and this suite
//! drives the whole chain that address joins — on the ASSEMBLED emulator, where every service
//! is mounted.
//!
//! **The rule under test.** The modelled endpoint resolution of this data plane
//! (`smithy.rules#endpointBdd` / `smithy.rules#endpointRuleSet` on
//! `com.amazonaws.cloudfrontkeyvaluestore#CloudFrontKeyValueStore`) parses the request's
//! `KvsARN` and resolves, for a client pinned to an endpoint,
//! `{url#scheme}://{parsedArn#accountId}.{url#authority}{url#path}`, and otherwise
//! `https://{parsedArn#accountId}.cloudfront-kvs.global.api.aws` — in both branches the
//! ARN's account id as a LEADING DNS LABEL on the authority the client was pointed at, which
//! real AWS answers under through wildcard DNS. So that label is part of the ADDRESS and
//! never part of the request: every one of the six operations this model binds
//! (`DescribeKeyValueStore`, `GetKey`, `PutKey`, `ListKeys`, `UpdateKeys` and `DeleteKey` —
//! `smithy_query(query="digest")` on the key value store model) is answered, from the one
//! store the `KvsARN` in its path names, at every authority with or without such a label;
//! and the identifier the resolution reads is minted in the form that makes the derived
//! address a host at all — CloudFront's `CreateKeyValueStore` answers
//! `arn:aws:cloudfront::<12-digit account>:key-value-store/<id>`, whose account segment is a
//! DNS label.
//!
//! **Why this suite needs the whole router.** The halves of the chain are three services'
//! worth of surface: the store is created and polled to `READY` through CloudFront's control
//! plane (signing name `cloudfront`), its pairs are written and read through the key value
//! store data plane (signing name `cloudfront-keyvaluestore`), and a `cloudfront-js-2.0`
//! function reads those same pairs at the edge. A request to that data plane carries no
//! readable signal naming a service — it is `restJson1`, so it sends no `X-Amz-Target`; its
//! endpoint rules select `sigv4a`, whose credential scope has no region field; and the `Host`
//! is an address, whose first label here is the account id — so which service claims it is
//! decided by this model's own published path space, and that exactly ONE service claims it
//! can only be seen with every service mounted.
//!
//! The rows differ along what the rule generalises over: the authority the label sits ahead
//! of (the loopback endpoint a run pins a client to, the modelled default endpoint host, the
//! published regional host), whether the label is there at all, which 12-digit label it is
//! (the store's own account and another account's — DNS answers for any label, and the
//! `KvsARN` in the path is what names the store), whether the address travels in an
//! absolute-form request URI as well as in `Host`, and which signature flavour the client
//! signs with (`sigv4a`, which names no service, and plain `sigv4`, which names this one).
//!
//! What is NEW here, beside
//! `services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/tests/all/function_runtime_modules.rs`
//! (which drives the same plane with the two services of the chain mounted alone): the
//! ASSEMBLED emulator, where exactly one of every mounted service may claim each of these
//! addresses; the signature flavours and the absolute-form target a client sends; the control
//! plane's own poll to `READY` ahead of the first data-plane call; and the edge read of a pair
//! written AT the derived address. The published regional host is left to that suite.
//!
//! Assembling the router costs stack (see `boot_serve.rs`), so it is built — and the requests
//! driven — on an explicitly sized thread.

use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::Value as Json;
use smithy_server_runtime::MultiServiceRouter;

// The readers and the encoder this binary already owns, shared rather than copied: the
// percent-encoder every suite that sends an ARN in a path label uses, and the element reader
// and entity decoder the awsQuery/restXml suites read answers with.
use crate::cloudfront_key_value_store_handshake::segment;
use crate::query_wire::{element, opt_element, unescape};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// CloudFront's API version, the first segment of every control-plane route.
const API_VERSION: &str = "2020-05-31";

/// A SigV4 credential scope naming the CloudFront CONTROL plane's signing name, which is
/// what routes a request to it.
const CLOUDFRONT_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cloudfront/aws4_request, \
     SignedHeaders=host, Signature=0123456789abcdef";

/// A credential scope as SigV4A writes it — the flavour this data plane's endpoint rules
/// select (their `properties.authSchemes` names `sigv4a` with the signing name
/// `cloudfront-keyvaluestore` over the region set `*`): the `AWS4-ECDSA-P256-SHA256`
/// algorithm and a scope with NO region field, since one such signature covers the whole
/// region set the request names in `X-Amz-Region-Set`.
const KVS_SIGV4A_AUTHORIZATION: &str = "AWS4-ECDSA-P256-SHA256 \
     Credential=AKIDEXAMPLE/20260101/cloudfront-keyvaluestore/aws4_request, \
     SignedHeaders=host;x-amz-region-set, Signature=0123456789abcdef";

/// The same client signing plain SigV4, whose five-field scope DOES name this service.
const KVS_SIGV4_AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cloudfront-keyvaluestore/aws4_request, \
     SignedHeaders=host, Signature=0123456789abcdef";

/// The status a key value store reaches once CloudFront has provisioned it, and the one a
/// client waits for before its first data-plane call.
const STATUS_READY: &str = "READY";

/// How long the poll for that status may take before the suite gives up. Generous: the loop
/// waits for the CONDITION, so a loaded host only makes it go round more often.
const READY_DEADLINE: Duration = Duration::from_secs(120);

/// How long that poll sleeps between two reads of the control plane.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The front door's own refusals of a request no mounted service claimed, and of one more
/// than one claimed: neither may answer a data-plane call at any of these addresses.
const UNKNOWN_SERVICE: &str = "UnknownService";
const AMBIGUOUS_SERVICE: &str = "AmbiguousService";

/// The loopback authority a run pins a client to, port included.
const ENDPOINT_AUTHORITY: &str = "127.0.0.1:9297";

/// The authority the endpoint rules resolve for a client pinned to no endpoint.
const MODELLED_DEFAULT_AUTHORITY: &str = "cloudfront-kvs.global.api.aws";

/// A 12-digit label that is NOT the account the store's ARN names: DNS answers for whatever
/// label is dialled, and the `KvsARN` the path carries is what names the store.
const ANOTHER_ACCOUNT_LABEL: &str = "210987654321";

/// The key the edge rows read.
const EDGE_KEY: &str = "edge-probe";

/// The request header the stored function reports what it read in, and the one the assertion
/// reads back out of the run's output.
const EDGE_HEADER: &str = "x-kvs-value";

/// One address a client reaches a surface of this emulator at.
struct Address {
    /// The case name every assertion reports.
    case: &'static str,
    /// The `Host` the client sends.
    host: String,
    /// Whether the request target is the absolute URI form as well as the origin form.
    absolute_form: bool,
    /// The credential scope the client signs with.
    authorization: &'static str,
}

/// The address the CloudFront control plane is reached at: the endpoint authority itself,
/// with the scope that names it.
fn control_plane_address() -> Address {
    Address {
        case: "the CloudFront control plane",
        host: ENDPOINT_AUTHORITY.to_string(),
        absolute_form: false,
        authorization: CLOUDFRONT_AUTHORIZATION,
    }
}

/// The data-plane address a client derives for a store whose ARN names `account`.
fn derived_address(case: &'static str, account: &str) -> Address {
    Address {
        case,
        host: format!("{account}.{ENDPOINT_AUTHORITY}"),
        absolute_form: false,
        authorization: KVS_SIGV4A_AUTHORIZATION,
    }
}

/// Every address the modelled resolution builds for a store whose ARN names `account`, plus
/// the bare authority the label sits ahead of.
fn addresses(account: &str) -> Vec<Address> {
    vec![
        Address {
            case: "the endpoint authority itself, with no label at all",
            host: ENDPOINT_AUTHORITY.to_string(),
            absolute_form: false,
            authorization: KVS_SIGV4A_AUTHORIZATION,
        },
        derived_address(
            "the endpoint authority with the ARN's account id as the leading label",
            account,
        ),
        Address {
            case: "that same labelled address in an absolute-form request URI",
            host: format!("{account}.{ENDPOINT_AUTHORITY}"),
            absolute_form: true,
            authorization: KVS_SIGV4A_AUTHORIZATION,
        },
        Address {
            case: "the labelled address reached by a client signing plain SigV4",
            host: format!("{account}.{ENDPOINT_AUTHORITY}"),
            absolute_form: false,
            authorization: KVS_SIGV4_AUTHORIZATION,
        },
        Address {
            case: "the modelled default endpoint host, account-labelled",
            host: format!("{account}.{MODELLED_DEFAULT_AUTHORITY}"),
            absolute_form: false,
            authorization: KVS_SIGV4A_AUTHORIZATION,
        },
        Address {
            case: "a label naming another account, which DNS answers for just the same",
            host: format!("{ANOTHER_ACCOUNT_LABEL}.{ENDPOINT_AUTHORITY}"),
            absolute_form: false,
            authorization: KVS_SIGV4A_AUTHORIZATION,
        },
    ]
}

/// One answer: the status, the `ETag` header, the body as text and, where the body is JSON,
/// as the document it is.
struct Reply {
    status: u16,
    etag: String,
    raw: String,
    body: Json,
}

/// Send one request through the whole router, addressed to `address`.
///
/// A SigV4A client also sends `X-Amz-Region-Set`, the region set its one signature covers.
async fn send(
    router: &MultiServiceRouter,
    address: &Address,
    method: &str,
    path: &str,
    content_type: &str,
    if_match: Option<&str>,
    body: &str,
) -> Reply {
    let target = if address.absolute_form {
        format!("https://{}{path}", address.host)
    } else {
        path.to_string()
    };
    let mut builder = http::Request::builder()
        .method(method)
        .uri(target)
        .header("host", address.host.as_str())
        .header("authorization", address.authorization)
        .header("content-type", content_type);
    if address.authorization.starts_with("AWS4-ECDSA") {
        builder = builder.header("x-amz-region-set", "*");
    }
    if let Some(version) = if_match {
        builder = builder.header("if-match", version);
    }
    let request = builder
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let etag = response
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let raw = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_str(&raw).unwrap_or(Json::Null);
    Reply {
        status,
        etag,
        raw,
        body,
    }
}

/// One CloudFront control-plane call, in the restXml envelope that surface speaks.
async fn control_plane(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
    if_match: Option<&str>,
) -> Reply {
    send(
        router,
        &control_plane_address(),
        method,
        path,
        "application/xml",
        if_match,
        body,
    )
    .await
}

/// One key value store data-plane call, addressed to `address`.
async fn data_plane(
    router: &MultiServiceRouter,
    address: &Address,
    method: &str,
    path: &str,
    if_match: Option<&str>,
    body: &str,
) -> Reply {
    send(
        router,
        address,
        method,
        path,
        "application/json",
        if_match,
        body,
    )
    .await
}

/// The text of an element whose text may be EMPTY — which a serializer may write either as a
/// pair of tags or as one self-closing tag, and [`opt_element`] finds only the first form.
fn text_of(body: &str, name: &str) -> String {
    opt_element(body, name).unwrap_or_default()
}

/// `/key-value-stores/{KvsARN}` — the data plane's read of the store itself.
fn store_path(arn: &str) -> String {
    format!("/key-value-stores/{}", segment(arn))
}

/// `/key-value-stores/{KvsARN}/keys/{Key}` with both labels encoded as an SDK sends them.
fn key_path(arn: &str, key: &str) -> String {
    format!("/key-value-stores/{}/keys/{}", segment(arn), segment(key))
}

/// `/key-value-stores/{KvsARN}/keys` — the collection `ListKeys` reads and `UpdateKeys`
/// writes.
fn keys_path(arn: &str) -> String {
    format!("/key-value-stores/{}/keys", segment(arn))
}

/// The account id field of `arn` — the label the endpoint rules prepend.
fn account_of(arn: &str, case: &str) -> String {
    arn.split(':')
        .nth(4)
        .unwrap_or_else(|| panic!("case {case}: {arn} is no ARN"))
        .to_string()
}

/// Create a key value store through CloudFront's control plane, answer the ARN it minted, and
/// poll that control plane until the store reports [`STATUS_READY`] — which is what a client
/// does before its first data-plane call.
fn create_ready_store(
    runtime: &tokio::runtime::Runtime,
    router: &MultiServiceRouter,
    name: &str,
) -> String {
    let created = runtime.block_on(control_plane(
        router,
        "POST",
        &format!("/{API_VERSION}/key-value-store"),
        &format!(
            "<CreateKeyValueStoreRequest \
             xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
             <Name>{name}</Name></CreateKeyValueStoreRequest>"
        ),
        None,
    ));
    assert_eq!(
        created.status, 201,
        "case {name}: the control plane must create the store, got {} with {}",
        created.status, created.raw
    );
    let arn = element(&created.raw, "ARN");

    // The account id the endpoint rules take out of that ARN and prepend has to be a DNS
    // label for the address they build to be a host at all.
    let account = account_of(&arn, name);
    assert!(
        account.len() == 12 && account.bytes().all(|byte| byte.is_ascii_digit()),
        "case {name}: the minted ARN must carry the 12-digit account id the endpoint rules \
         make a DNS label of, got {account:?} in {arn}"
    );

    // Wait for the CONDITION the client waits for, never for a span of time.
    let deadline = Instant::now() + READY_DEADLINE;
    loop {
        let described = runtime.block_on(control_plane(
            router,
            "GET",
            &format!("/{API_VERSION}/key-value-store/{name}"),
            "",
            None,
        ));
        assert_eq!(
            described.status, 200,
            "case {name}: the control plane must report the store it created, got {} with {}",
            described.status, described.raw
        );
        let status = element(&described.raw, "Status");
        if status == STATUS_READY {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {name}: the store must reach {STATUS_READY}, last reported {status:?}"
        );
        sleep(POLL_INTERVAL);
    }
    arn
}

/// Assert `reply` was answered by the key value store data plane rather than by the front
/// door's own fallbacks, and with the status the operation models.
fn assert_served(case: &str, call: &str, reply: &Reply, expected_status: u16) {
    assert!(
        !reply.raw.contains(UNKNOWN_SERVICE),
        "case {case:?}: {call} reached no service: {} {}",
        reply.status,
        reply.raw
    );
    assert!(
        !reply.raw.contains(AMBIGUOUS_SERVICE),
        "case {case:?}: {call} was claimed by more than one service: {} {}",
        reply.status,
        reply.raw
    );
    assert_eq!(
        reply.status, expected_status,
        "case {case:?}: {call} expected HTTP {expected_status}, got {} {}",
        reply.status, reply.raw
    );
}

/// The `ItemCount` a data-plane answer reports, or a panic naming the case.
fn item_count(case: &str, call: &str, reply: &Reply) -> i64 {
    reply
        .body
        .get("ItemCount")
        .and_then(Json::as_i64)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {call} must report ItemCount, got {}",
                reply.raw
            )
        })
}

/// The keys one `ListKeys` answer enumerates.
fn keys_of(reply: &Reply) -> Vec<String> {
    reply
        .body
        .get("Items")
        .and_then(Json::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("Key").and_then(Json::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Every one of the six operations this data plane binds is answered, from the store its
/// `KvsARN` names, at every address the modelled endpoint resolution builds for that store —
/// the account-id-labelled one included — and all of those addresses reach the ONE store.
#[test]
fn every_data_plane_operation_is_served_at_the_host_derived_from_the_store_arn() {
    std::thread::Builder::new()
        .name("cloudfront-kvs-derived-host".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            let arn = create_ready_store(&runtime, &router, "derived_host_store");
            let account = account_of(&arn, "the created store");

            // What the store holds, as the rows write it: every row writes one pair of its
            // own, so each row reads over the pairs every earlier address wrote. The count
            // stays below the page bound `ListKeys` applies when a request names none.
            let mut held: Vec<(String, String)> = Vec::new();

            for (index, address) in addresses(&account).into_iter().enumerate() {
                let case = address.case;

                // DescribeKeyValueStore: the store's own metadata, and the version every
                // mutating call of this plane spends.
                let described = runtime.block_on(data_plane(
                    &router,
                    &address,
                    "GET",
                    &store_path(&arn),
                    None,
                    "",
                ));
                assert_served(case, "DescribeKeyValueStore", &described, 200);
                assert_eq!(
                    described.body.get("KvsARN").and_then(Json::as_str),
                    Some(arn.as_str()),
                    "case {case:?}: the answer must be about the store the path names, got {}",
                    described.raw
                );
                assert_eq!(
                    item_count(case, "DescribeKeyValueStore", &described),
                    held.len() as i64,
                    "case {case:?}: the store holds what every earlier address wrote, got {}",
                    described.raw
                );
                assert!(
                    !described.etag.is_empty(),
                    "case {case:?}: DescribeKeyValueStore must report an ETag, got {}",
                    described.raw
                );

                // PutKey: one pair of this address's own, written under that version.
                let key = format!("pair-{index}");
                let value = format!("written at {}", address.host);
                let put = runtime.block_on(data_plane(
                    &router,
                    &address,
                    "PUT",
                    &key_path(&arn, &key),
                    Some(&described.etag),
                    &serde_json::json!({ "Value": value }).to_string(),
                ));
                assert_served(case, "PutKey", &put, 200);
                assert_eq!(
                    item_count(case, "PutKey", &put),
                    held.len() as i64 + 1,
                    "case {case:?}: PutKey must report the pairs now held, got {}",
                    put.raw
                );
                assert_ne!(
                    put.etag, described.etag,
                    "case {case:?}: PutKey must advance the store's version, got {}",
                    put.raw
                );

                // GetKey: the value that write stored.
                let read = runtime.block_on(data_plane(
                    &router,
                    &address,
                    "GET",
                    &key_path(&arn, &key),
                    None,
                    "",
                ));
                assert_served(case, "GetKey", &read, 200);
                assert_eq!(
                    read.body.get("Value").and_then(Json::as_str),
                    Some(value.as_str()),
                    "case {case:?}: GetKey must answer the stored value, got {}",
                    read.raw
                );

                // ListKeys: every pair the store holds, whichever address wrote it.
                let listed = runtime.block_on(data_plane(
                    &router,
                    &address,
                    "GET",
                    &keys_path(&arn),
                    None,
                    "",
                ));
                assert_served(case, "ListKeys", &listed, 200);
                let enumerated = keys_of(&listed);
                let mut expected: Vec<String> =
                    held.iter().map(|(written, _)| written.clone()).collect();
                expected.push(key.clone());
                for written in &expected {
                    assert!(
                        enumerated.contains(written),
                        "case {case:?}: ListKeys must enumerate {written:?}, got {enumerated:?}"
                    );
                }

                // UpdateKeys: one batch, answered at the same address.
                let batched = format!("batch-{index}");
                let updated = runtime.block_on(data_plane(
                    &router,
                    &address,
                    "POST",
                    &keys_path(&arn),
                    Some(&put.etag),
                    &serde_json::json!({ "Puts": [{ "Key": batched, "Value": "batched" }] })
                        .to_string(),
                ));
                assert_served(case, "UpdateKeys", &updated, 200);
                assert_eq!(
                    item_count(case, "UpdateKeys", &updated),
                    held.len() as i64 + 2,
                    "case {case:?}: UpdateKeys must report the pairs the batch left, got {}",
                    updated.raw
                );

                // DeleteKey: the pair that batch wrote, so the next address starts where this
                // one did plus this one's own pair.
                let deleted = runtime.block_on(data_plane(
                    &router,
                    &address,
                    "DELETE",
                    &key_path(&arn, &batched),
                    Some(&updated.etag),
                    "",
                ));
                assert_served(case, "DeleteKey", &deleted, 200);
                assert_eq!(
                    item_count(case, "DeleteKey", &deleted),
                    held.len() as i64 + 1,
                    "case {case:?}: DeleteKey must report the pairs left, got {}",
                    deleted.raw
                );

                held.push((key, value));
            }

            // ONE store behind every one of those addresses: read from the bare authority it
            // holds exactly the pairs the labelled addresses wrote, with their values.
            let bare = Address {
                case: "the bare endpoint authority, after every labelled address wrote",
                host: ENDPOINT_AUTHORITY.to_string(),
                absolute_form: false,
                authorization: KVS_SIGV4A_AUTHORIZATION,
            };
            let listed =
                runtime.block_on(data_plane(&router, &bare, "GET", &keys_path(&arn), None, ""));
            assert_served(bare.case, "ListKeys", &listed, 200);
            let enumerated = keys_of(&listed);
            assert_eq!(
                enumerated.len(),
                held.len(),
                "case {:?}: the store holds one pair per address that wrote, got {enumerated:?}",
                bare.case
            );
            for (key, value) in &held {
                let read = runtime.block_on(data_plane(
                    &router,
                    &bare,
                    "GET",
                    &key_path(&arn, key),
                    None,
                    "",
                ));
                assert_served(bare.case, "GetKey", &read, 200);
                assert_eq!(
                    read.body.get("Value").and_then(Json::as_str),
                    Some(value.as_str()),
                    "case {:?}: {key:?} must still hold what was written at its address, got {}",
                    bare.case,
                    read.raw
                );
            }
        })
        .expect("spawn the derived-host thread")
        .join()
        .expect("every data-plane operation must be served at the derived host");
}

/// The pair a client writes at the account-labelled data-plane address is the pair a
/// `cloudfront-js-2.0` function reads at the edge through the store it associates.
///
/// This is the whole chain that address joins: CloudFront mints the store and the ARN, the
/// client derives the data-plane host from that ARN and writes a pair there, a function
/// configuration binds the same ARN as its one `KeyValueStoreAssociation`, and `TestFunction`
/// reports what the handler read through `cf.kvs()`.
#[test]
fn a_pair_written_at_the_derived_host_is_what_the_function_reads_at_the_edge() {
    std::thread::Builder::new()
        .name("cloudfront-kvs-edge-read".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            // The function runtime the edge rows drive uses timers, so this runtime is built
            // with them enabled.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            // The rows differ in the value the edge reads back: a plain word, one carrying
            // characters outside ASCII, and one that is itself a document.
            let rows: [(&'static str, &str, &str); 3] = [
                ("a plain value", "edge_store_plain", "visible-at-the-edge"),
                (
                    "a value outside ASCII",
                    "edge_store_wide",
                    "caf\u{e9}-\u{20ac}",
                ),
                (
                    "a value that is a document",
                    "edge_store_document",
                    "{\"flag\":true}",
                ),
            ];

            for (case, name, value) in rows {
                let arn = create_ready_store(&runtime, &router, name);
                let account = account_of(&arn, case);
                let derived = derived_address(case, &account);

                // The client's first data-plane call: the store's metadata, and the version
                // its write spends.
                let described = runtime.block_on(data_plane(
                    &router,
                    &derived,
                    "GET",
                    &store_path(&arn),
                    None,
                    "",
                ));
                assert_served(case, "DescribeKeyValueStore", &described, 200);
                assert_eq!(
                    item_count(case, "DescribeKeyValueStore", &described),
                    0,
                    "case {case:?}: a store nothing has written holds no pairs, got {}",
                    described.raw
                );

                let put = runtime.block_on(data_plane(
                    &router,
                    &derived,
                    "PUT",
                    &key_path(&arn, EDGE_KEY),
                    Some(&described.etag),
                    &serde_json::json!({ "Value": value }).to_string(),
                ));
                assert_served(case, "PutKey", &put, 200);
                assert_eq!(
                    item_count(case, "PutKey", &put),
                    1,
                    "case {case:?}: PutKey must report the pair it wrote, got {}",
                    put.raw
                );

                // A function whose one association names that store, under the runtime that
                // provides the built-in module.
                let function = format!("{name}_reader");
                let created = runtime.block_on(control_plane(
                    &router,
                    "POST",
                    &format!("/{API_VERSION}/function"),
                    &format!(
                        "<CreateFunctionRequest \
                         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
                         <Name>{function}</Name><FunctionConfig><Comment>reads the store\
                         </Comment><Runtime>cloudfront-js-2.0</Runtime>\
                         <KeyValueStoreAssociations><Quantity>1</Quantity><Items>\
                         <KeyValueStoreAssociation><KeyValueStoreARN>{arn}\
                         </KeyValueStoreARN></KeyValueStoreAssociation></Items>\
                         </KeyValueStoreAssociations></FunctionConfig>\
                         <FunctionCode>{}</FunctionCode></CreateFunctionRequest>",
                        aws_smithy_types::base64::encode(edge_code().as_bytes())
                    ),
                    None,
                ));
                assert_eq!(
                    created.status, 201,
                    "case {case:?}: the function must be created, got {} with {}",
                    created.status, created.raw
                );
                assert!(
                    !created.etag.is_empty(),
                    "case {case:?}: the create must report the version a test is checked \
                     against, got {}",
                    created.raw
                );

                // The run: what the handler read through `cf.kvs()` is what the client wrote
                // at the derived address.
                let tested = runtime.block_on(control_plane(
                    &router,
                    "POST",
                    &format!("/{API_VERSION}/function/{function}/test"),
                    &format!(
                        "<TestFunctionRequest \
                         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
                         <EventObject>{}</EventObject></TestFunctionRequest>",
                        aws_smithy_types::base64::encode(VIEWER_REQUEST_EVENT)
                    ),
                    Some(&created.etag),
                ));
                assert_eq!(
                    tested.status, 200,
                    "case {case:?}: the test must run, got {} with {}",
                    tested.status, tested.raw
                );
                assert_eq!(
                    text_of(&tested.raw, "FunctionErrorMessage"),
                    "",
                    "case {case:?}: the run must report no error, got {}",
                    tested.raw
                );
                let output = unescape(&element(&tested.raw, "FunctionOutput"));
                let document: Json = serde_json::from_str(&output).unwrap_or_else(|error| {
                    panic!("case {case:?}: FunctionOutput must be a document ({error}): {output}")
                });
                assert_eq!(
                    document
                        .pointer(&format!("/request/headers/{EDGE_HEADER}/value"))
                        .and_then(Json::as_str),
                    Some(value),
                    "case {case:?}: the edge must read the value written at the derived \
                     address, got {output}"
                );
            }
        })
        .expect("spawn the edge-read thread")
        .join()
        .expect("the pair written at the derived host must be the one the edge reads");
}

/// The function the edge rows store: it opens with the import of the built-in module the
/// `cloudfront-js-2.0` runtime provides, binds the handle its `kvs()` answers to the
/// function's one association, and reports what that store holds under [`EDGE_KEY`] — built
/// from that constant, so the key the code reads is the key the data-plane write puts.
fn edge_code() -> String {
    format!(
        "import cf from 'cloudfront';\n\
         const kvs = cf.kvs();\n\
         async function handler(event) {{\n\
         \x20   const request = event.request;\n\
         \x20   request.headers['{EDGE_HEADER}'] = {{ value: await kvs.get('{EDGE_KEY}') }};\n\
         \x20   return request;\n\
         }}\n"
    )
}

/// A viewer-request event object, in the shape CloudFront documents for one.
const VIEWER_REQUEST_EVENT: &[u8] = br#"{"version":"1.0",
     "context":{"distributionDomainName":"d111111abcdef8.cloudfront.net",
     "distributionId":"EDFDVBD6EXAMPLE","eventType":"viewer-request","requestId":"r-1"},
     "viewer":{"ip":"198.51.100.11"},
     "request":{"method":"GET","uri":"/index.html","querystring":{},
     "headers":{"host":{"value":"example.com"}},"cookies":{}}}"#;
