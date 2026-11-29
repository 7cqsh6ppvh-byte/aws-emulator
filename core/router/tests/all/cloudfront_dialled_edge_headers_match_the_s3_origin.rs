// SPDX-License-Identifier: CC0-1.0

//! What a viewer DIALLING the address a distribution published is served from its private
//! Amazon S3 origin — the object under the ORIGIN's own response headers, beside the headers
//! CloudFront states about the hop it just served.
//!
//! RULE: the value a distribution publishes as `Distribution$DomainName` ("the distribution's
//! CloudFront domain name. For example: `d111111abcdef8.cloudfront.net`") is an address THIS
//! emulator accepts viewer connections on — the `host:port` of the listener it opened for that
//! distribution, and never a name in the zone CloudFront assigns its own resources in, which
//! resolves nowhere near the machine this process runs on — and every answer a viewer that
//! dials it receives is that distribution's edge answering over its origin: the stored object
//! byte for byte, carrying the response headers the origin's own read of that object carries
//! (its media type, its validator, when it last changed, the user metadata the write stored),
//! a repeat of the same request answered out of the edge cache with those same bytes and
//! headers, and a refusal — the origin's own, or CloudFront's for a request the behaviour does
//! not serve — where there is no object to serve; each answer naming the exchange it was
//! served over in `X-Cache`, `X-Amz-Cf-Id` and a `Via` of CloudFront's documented form.
//!
//! Only a suite over both services can state this: the published address, the cache and the
//! generated headers are CloudFront's, the object and the headers that describe it are Amazon
//! S3's, and the subject is that a client holding nothing but the published value — no AWS
//! credential, no router — opens a socket to it and is handed the private object as the object
//! store itself describes it. `all/cloudfront_dialled_edge_address_over_a_private_s3_origin`
//! dials the same address to decide the ORIGIN AUTHORIZATION (which grant serves and which is
//! refused) and `all/cloudfront_dialled_edge_scheme_publishes_its_series` dials it on either
//! scheme to reconcile the metric series; neither says what the ANSWER carries. The CloudFront
//! crate's own `edge_viewer_message_rules` suite holds the same `Via` form for requests handed
//! to the router over an origin that needs no credential. The harness — the two planes over one
//! engine, the bucket, the origin access control and the create — is
//! `all/cloudfront_oac_s3_origin_edge`'s and the viewer's socket
//! `all/cloudfront_dialled_edge_address_over_a_private_s3_origin`'s, reused rather than copied.
//!
//! The rows span what the rule generalises over: the key's form (a bare name, a nested prefix,
//! a document under a prefix), the media type and the user metadata the object was written
//! with, who produced the answer (the origin, the edge cache, the origin's own refusal,
//! CloudFront itself), and whether the viewer's request carries content a `GET` defines no
//! meaning for. Every expected value is READ BACK from the origin's own `GetObject` answer
//! for the key the row names, so no row states a byte, a validator or a timestamp of its own.

use std::sync::Arc;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_dialled_edge_address_over_a_private_s3_origin::{dial_with, is_dialable};
use crate::cloudfront_dialled_edge_scheme_publishes_its_series::{
    CACHE_ERROR, CACHE_HIT, CACHE_MISS, CACHING_OPTIMIZED,
};
use crate::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, call, create_bucket, create_distribution, create_origin_access_control,
    edge_listener_authority, emulator, is_published_edge_address, policy, put_bucket_policy,
    put_object, regional_endpoint, Answer, API_VERSION, CLOUDFRONT_HOST, CLOUDFRONT_PRINCIPAL,
};

/// The one private bucket the distribution below fronts: what differs between rows is the
/// object asked for and the request made for it, never the origin.
const ORIGIN_BUCKET: &str = "dialled-edge-origin-headers";

/// The zone CloudFront assigns its own resources names in, which nothing resolves to this
/// process — so a published value under it is an address no viewer here can dial — and which is
/// also the zone a `Via` element's pseudonym is a label under.
const CLOUDFRONT_ZONE: &str = ".cloudfront.net";

/// The fixed comment a CloudFront `Via` element ends with: the documented form is
/// `<protocol> <pseudonym>.cloudfront.net (CloudFront)`.
const VIA_COMMENT: &str = " (CloudFront)";

/// The user-metadata header one object is written with. `GetObjectOutput$Metadata` is bound as
/// `httpPrefixHeaders: "x-amz-meta-"`
/// (`smithy_query(query="operation",operation="GetObject")`), so the origin's own read reports
/// the write's metadata under this name.
const STAMP_HEADER: &str = "x-amz-meta-origin-stamp";

/// The response headers the origin's own read of an object carries and the edge serves on to
/// the viewer: the entity's media type, its validator, when it last changed, and the user
/// metadata the write stored — `GetObjectOutput`'s `ContentType`, `ETag`, `LastModified` and
/// `Metadata` (`smithy_query(query="operation",operation="GetObject")`).
const ORIGIN_HEADERS: &[&str] = &["content-type", "etag", "last-modified", STAMP_HEADER];

/// The three of those every read of an object answers, whatever the write stated: a row's
/// comparison is held to being a comparison of real values rather than of two empty ones.
const ALWAYS_STATED: &[&str] = &["content-type", "etag", "last-modified"];

/// The code Amazon S3 refuses a read nothing granted with (Amazon S3 "Error responses") — what
/// the ORIGIN answers for a key it does not hold under a grant of `s3:GetObject` alone.
const ACCESS_DENIED: &str = "<Code>AccessDenied</Code>";

// ---------------------------------------------------------------------------
// What the bucket holds
// ---------------------------------------------------------------------------

/// One object the origin bucket holds, and how it was written.
struct StoredObject {
    key: &'static str,
    body: &'static str,
    /// The `Content-Type` the write states, which the origin's read then reports.
    content_type: &'static str,
    /// The value the write stores under [`STAMP_HEADER`], or the empty string for an object
    /// written with no user metadata at all.
    stamp: &'static str,
}

const STORED: &[StoredObject] = &[
    StoredObject {
        key: "asset.txt",
        body: "the private object the dialled edge serves\n",
        content_type: "text/plain",
        stamp: "",
    },
    StoredObject {
        key: "static/app/main.js",
        body: "export const served = true;\n",
        content_type: "application/javascript",
        stamp: "",
    },
    StoredObject {
        key: "data/catalog.json",
        body: "{\"served\":true}",
        content_type: "application/json",
        stamp: "written-by-the-origin",
    },
];

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// What a row expects the dialled address to answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The object stored under this key, exactly as the ORIGIN's own read of it answers, with
    /// the cache outcome CloudFront reports for this exchange.
    Object {
        key: &'static str,
        x_cache: &'static str,
    },
    /// The ORIGIN's own refusal: it was asked, and the grant covers no read of a key the
    /// bucket does not hold.
    OriginRefusal,
    /// CloudFront's OWN refusal, produced before the origin was asked.
    EdgeRefusal,
}

/// One viewer exchange on the dialled address.
struct Row {
    case: &'static str,
    /// The path the viewer asks the dialled address for.
    path: &'static str,
    /// The content the viewer's request carries; a viewer asking for an object carries none.
    content: &'static str,
    expected: Expected,
}

const ROWS: &[Row] = &[
    Row {
        case: "a bare key, asked for the first time",
        path: "/asset.txt",
        content: "",
        expected: Expected::Object {
            key: "asset.txt",
            x_cache: CACHE_MISS,
        },
    },
    Row {
        case: "the same bare key asked again",
        path: "/asset.txt",
        content: "",
        expected: Expected::Object {
            key: "asset.txt",
            x_cache: CACHE_HIT,
        },
    },
    Row {
        case: "a key under a nested prefix",
        path: "/static/app/main.js",
        content: "",
        expected: Expected::Object {
            key: "static/app/main.js",
            x_cache: CACHE_MISS,
        },
    },
    Row {
        case: "the nested key asked again",
        path: "/static/app/main.js",
        content: "",
        expected: Expected::Object {
            key: "static/app/main.js",
            x_cache: CACHE_HIT,
        },
    },
    Row {
        case: "a document written with user metadata",
        path: "/data/catalog.json",
        content: "",
        expected: Expected::Object {
            key: "data/catalog.json",
            x_cache: CACHE_MISS,
        },
    },
    Row {
        case: "that document asked again",
        path: "/data/catalog.json",
        content: "",
        expected: Expected::Object {
            key: "data/catalog.json",
            x_cache: CACHE_HIT,
        },
    },
    Row {
        case: "a key the bucket does not hold",
        path: "/never-written.txt",
        content: "",
        expected: Expected::OriginRefusal,
    },
    Row {
        case: "a GET carrying content, for a key the bucket holds",
        path: "/asset.txt",
        content: "{\"forged\": true}",
        expected: Expected::EdgeRefusal,
    },
];

// ---------------------------------------------------------------------------
// The origin's own read, which is where every expected value comes from
// ---------------------------------------------------------------------------

/// `s3:GetObject` on the origin bucket through the setup plane: the ORIGIN's own answer for
/// `key`, whose bytes and headers are what each object row expects the edge to have served.
async fn origin_read(router: &MultiServiceRouter, case: &str, key: &str) -> Answer {
    let read = call(
        router,
        "s3",
        &regional_endpoint(),
        "GET",
        &format!("/{ORIGIN_BUCKET}/{key}"),
        &[],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "case {case:?}: the origin's own read of {key:?} must succeed, got {} with {:?}",
        read.status,
        read.text()
    );
    read
}

/// The pseudonym of a `Via` element of CloudFront's documented form, or `None` for a value that
/// is not of that form.
///
/// The form is checked rather than spelled per case: the fixed parts are the trailing
/// [`VIA_COMMENT`] and the [`CLOUDFRONT_ZONE`] the pseudonym is a label under, the protocol is
/// a dotted version number and the label itself is alphanumeric.
fn via_pseudonym(value: &str) -> Option<&str> {
    let element = value.strip_suffix(VIA_COMMENT)?;
    let (protocol, received_by) = element.split_once(' ')?;
    if protocol.is_empty()
        || !protocol
            .chars()
            .all(|part| part.is_ascii_digit() || part == '.')
    {
        return None;
    }
    let label = received_by.strip_suffix(CLOUDFRONT_ZONE)?;
    (!label.is_empty() && label.chars().all(|part| part.is_ascii_alphanumeric())).then_some(label)
}

/// Whether `body` carries any of the bytes the origin bucket holds — what an answer CloudFront
/// produced itself, or the origin refused, must not carry.
fn carries_stored_bytes(body: &str) -> bool {
    STORED.iter().any(|object| body.contains(object.body.trim()))
}

// ---------------------------------------------------------------------------
// The suite
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_dialled_published_address_serves_the_s3_origin_under_its_own_headers() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    // The setup plane: authentication off, so each call carries a credential scope — which is
    // what routes it and what names the Region — without a computed signature. The create goes
    // through it, so the listener the distribution's edge is served on hands the requests it
    // accepts back to this same emulator.
    let setup = emulator(&engine, false);

    create_bucket(&setup, "the origin bucket", ORIGIN_BUCKET).await;
    for object in STORED {
        let mut written: Vec<(&str, &str)> = vec![("content-type", object.content_type)];
        if !object.stamp.is_empty() {
            written.push((STAMP_HEADER, object.stamp));
        }
        put_object(
            &setup,
            object.key,
            ORIGIN_BUCKET,
            object.key,
            object.body,
            &written,
        )
        .await;
    }

    let control = create_origin_access_control(
        &setup,
        "the origin access control",
        "dialled-edge-origin-headers",
        "always",
    )
    .await;
    let (id, domain, arn) = create_distribution(
        &setup,
        "the distribution",
        "ref-dialled-edge-origin-headers",
        ORIGIN_BUCKET,
        &control,
        CACHING_OPTIMIZED,
    )
    .await;

    // The published value is the one thing a client is given to reach the edge with, so it has
    // to be an address this emulator answers on — and not a name in CloudFront's own zone,
    // which resolves nowhere near this process.
    assert!(
        is_published_edge_address(&domain),
        "expected the published DomainName to be an address this emulator answers on \
         (host:port), got {domain:?}"
    );
    assert!(
        !domain.to_ascii_lowercase().ends_with(CLOUDFRONT_ZONE),
        "expected the published DomainName to name no host in the zone CloudFront assigns its \
         own resources in, got {domain:?}"
    );
    let address = edge_listener_authority(&engine, &id)
        .unwrap_or_else(|| panic!("this emulator opened no address for the distribution {id}"));
    assert!(
        is_dialable(&address),
        "expected a host:port a client on this machine can dial, got {address:?}"
    );
    assert_eq!(
        domain, address,
        "expected the published DomainName to be the address this emulator opened for the \
         distribution ({address:?}), got {domain:?}"
    );

    // The grant is written after the distribution exists, because it is bound to that
    // distribution's own ARN — the order a client has to follow. `s3:GetObject` and nothing
    // else, so a key the bucket does not hold is refused by the ORIGIN rather than reported
    // not-found.
    put_bucket_policy(
        &setup,
        "the origin grant",
        ORIGIN_BUCKET,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{ORIGIN_BUCKET}/*"),
            Some(&format!(
                "{{\"StringEquals\":{{\"AWS:SourceArn\":\"{arn}\"}}}}"
            )),
        ),
    )
    .await;
    awaited_deployment(&setup, "the distribution", &id).await;

    // A client that read the record back dials the same address.
    let read = call(
        &setup,
        "cloudfront",
        CLOUDFRONT_HOST,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}"),
        &[],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.element("DomainName"),
        domain,
        "expected GetDistribution to report the published address {domain:?}, got {:?}",
        read.element("DomainName")
    );

    // Every exchange the edge serves names itself, so no two answers can be read as one.
    let mut identifiers: Vec<String> = Vec::new();
    for row in ROWS {
        let case = row.case;
        let served = dial_with(case, &address, &domain, "GET", row.path, row.content).await;

        // Whatever the answer is, it is the EDGE's: CloudFront identifies the exchange it just
        // served, which is what says the dialled address is a distribution's data plane and
        // not some other listener that happened to accept the connection.
        let cf_id = served.header("x-amz-cf-id");
        assert!(
            !cf_id.is_empty(),
            "case {case:?}: expected the edge to identify the request it served, got {:?}",
            served.raw
        );
        let via = served.header("via");
        let pseudonym = via_pseudonym(&via).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a Via of the form \
                 \"<protocol> <pseudonym>{CLOUDFRONT_ZONE}{VIA_COMMENT}\", got {via:?}"
            )
        });
        assert_eq!(
            pseudonym, cf_id,
            "case {case:?}: expected the Via to name the exchange the edge served ({cf_id:?}), \
             got {via:?}"
        );
        assert!(
            !identifiers.contains(&cf_id),
            "case {case:?}: expected each exchange to be named apart, got {cf_id:?} again"
        );
        identifiers.push(cf_id);

        match row.expected {
            Expected::Object { key, x_cache } => {
                let origin = origin_read(&setup, case, key).await;
                assert_eq!(
                    served.status, 200,
                    "case {case:?}: expected the dialled address to serve {key:?}, got {} with \
                     {:?}",
                    served.status, served.body
                );
                assert_eq!(
                    served.body,
                    origin.text(),
                    "case {case:?}: expected the bytes the origin holds under {key:?}, got {:?}",
                    served.body
                );
                assert_eq!(
                    served.header("x-cache"),
                    x_cache,
                    "case {case:?}: expected the edge to report {x_cache:?}, got {:?}",
                    served.header("x-cache")
                );
                // The origin DESCRIBES the object it answered; the edge carries that
                // description to the viewer, from its own cache as much as from the origin.
                for name in ALWAYS_STATED {
                    assert!(
                        !origin.header(name).is_empty(),
                        "case {case:?}: the origin's own read of {key:?} states no {name}, so \
                         there is nothing for the edge to carry over: {:?}",
                        origin.headers
                    );
                }
                for name in ORIGIN_HEADERS {
                    let stated = origin.header(name);
                    assert_eq!(
                        served.header(name),
                        stated,
                        "case {case:?}: expected the {name} the origin's own read of {key:?} \
                         carries ({stated:?}), got {:?}",
                        served.header(name)
                    );
                }
                // The answer is framed from the bytes it carries, so a viewer reads the object
                // and stops.
                assert_eq!(
                    served.header("content-length").parse::<usize>().ok(),
                    Some(served.body.len()),
                    "case {case:?}: expected the answer to be framed from the {} bytes it \
                     carries, got Content-Length {:?}",
                    served.body.len(),
                    served.header("content-length")
                );
            }
            Expected::OriginRefusal => {
                assert_eq!(
                    served.status, 403,
                    "case {case:?}: expected the origin's own refusal, got {} with {:?}",
                    served.status, served.body
                );
                assert!(
                    served.body.contains(ACCESS_DENIED),
                    "case {case:?}: expected the origin's own {ACCESS_DENIED} document, got {:?}",
                    served.body
                );
                assert!(
                    !carries_stored_bytes(&served.body),
                    "case {case:?}: expected none of the bucket's bytes in a refusal, got {:?}",
                    served.body
                );
            }
            Expected::EdgeRefusal => {
                assert_eq!(
                    (served.status, served.header("x-cache").as_str()),
                    (403, CACHE_ERROR),
                    "case {case:?}: expected CloudFront's own refusal reported {CACHE_ERROR:?}, \
                     got {} with {:?} and body {:?}",
                    served.status,
                    served.header("x-cache"),
                    served.body
                );
                // CloudFront produced this answer itself, so the object never left the bucket.
                assert!(
                    !carries_stored_bytes(&served.body),
                    "case {case:?}: expected none of the bucket's bytes in an answer CloudFront \
                     produced itself, got {:?}",
                    served.body
                );
            }
        }
    }
}
