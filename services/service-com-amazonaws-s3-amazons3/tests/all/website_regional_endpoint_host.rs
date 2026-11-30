// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the REGION's own S3 WEBSITE ENDPOINT: the surface a request reaches
//! when a record for a customer's domain points at `s3-website-<Region>.amazonaws.com` (or
//! `s3-website.<Region>.amazonaws.com`) rather than at a bucket's own website host.
//!
//! RULE: at that endpoint the bucket served is the one whose NAME is the request's `Host`, and
//! nothing else about the request says which bucket it is for — "the bucket name must be the
//! same as the domain name" (Amazon S3 User Guide, *Configuring a static website using a custom
//! domain*). What that bucket's website configuration describes is then served exactly as it is
//! at the bucket's own website host: the index document of a directory, the bytes of a public
//! key, the error document with the status a failed read earned, and `405` for any method but a
//! read. A `Host` naming NO bucket is answered `404` with Code `NoSuchBucket`, and one naming a
//! bucket with no website configuration `404 NoSuchWebsiteConfiguration` — the two answers that
//! say the selection really was made by the `Host`.
//!
//! Every request here is ANONYMOUS and goes over the wire through the router, exactly as a
//! browser addressing a published site makes it, so what is pinned is the HTTP behaviour
//! (status, body, media type) rather than any handler's internals. The table's rows differ along
//! what the rule generalises over: WHICH site the host selects (two sites, in two domains), the
//! path within that site, the method, the case and the spelling (root dot, port) the host is
//! written in, and whether the host names a site, a bucket that publishes none, or no bucket at
//! all. A request that carries a CREDENTIAL names the service it is for in that credential's own
//! scope, so it stays on the REST API even on the site's own host — the last two assertions.

use super::bucket_lifecycle::{router, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, put_object, text};
use smithy_server_runtime::MultiServiceRouter;

/// The media type the documents below are stored under, and the one a served document is
/// answered with.
const HTML: &str = "text/html";

/// The two sites this suite publishes, each a bucket NAMED for the domain its site is served
/// at, and in a domain of its own — so a host selects one of them and not the other.
const SITE_ONE: &str = "www.regional-site-one.example.test";
/// See [`SITE_ONE`].
const SITE_TWO: &str = "assets.regional-site-two.example.test";

/// A bucket in the FIRST site's domain that publishes no site at all, and a name in that same
/// domain no bucket is held under: the two hosts whose answers say the bucket was selected by
/// the `Host`.
const PLAIN_BUCKET: &str = "plain.regional-site-one.example.test";
/// See [`PLAIN_BUCKET`].
const ABSENT_BUCKET: &str = "absent.regional-site-one.example.test";

/// A host in a domain this account publishes no site in: no surface of this service is reached
/// there, so the request is left to the front door, which places it nowhere.
const ANOTHER_DOMAIN: &str = "shop.regional-site-elsewhere.example.test";

/// The documents each site serves.
const INDEX_ONE: &str = "<html>site one index</html>";
/// See [`INDEX_ONE`].
const ERROR_ONE: &str = "<html>site one error</html>";
/// See [`INDEX_ONE`].
const PAGE_ONE: &str = "<html>site one page</html>";
/// See [`INDEX_ONE`].
const INDEX_TWO: &str = "<html>site two index</html>";
/// See [`INDEX_ONE`].
const PAGE_TWO: &str = "<html>site two page</html>";

/// What a row expects of the answer.
enum Expected {
    /// The answer carries exactly these bytes.
    Body(&'static str),
    /// The answer is the website endpoint's own HTML error page, carrying this code.
    Document(&'static str),
    /// No surface of this service is addressed at all, so the front door places the request
    /// nowhere and reports that rather than an S3 answer.
    Unplaced,
}

/// One row: the host the request carries, what it addresses, and what the endpoint must answer.
struct Row {
    case: &'static str,
    host: String,
    method: &'static str,
    path: &'static str,
    status: u16,
    expected: Expected,
}

/// One ANONYMOUS request to `host`: no `Authorization` header at all, which is what a browser
/// addressing a published site sends.
async fn anonymous(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
) -> Answer {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://{host}{path}"))
        .header("host", host)
        .body(bytes::Bytes::new())
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// `PUT /<bucket>?publicAccessBlock` with every setting off, then a policy granting
/// `s3:GetObject` on every object to every principal: the two steps that PUBLISH a site.
async fn publish(router: &MultiServiceRouter, name: &str) {
    let unblocked = send_bytes(
        router,
        "PUT",
        &format!("/{name}?publicAccessBlock"),
        &[("content-type", "application/xml")],
        b"<PublicAccessBlockConfiguration>\
          <BlockPublicAcls>false</BlockPublicAcls>\
          <IgnorePublicAcls>false</IgnorePublicAcls>\
          <BlockPublicPolicy>false</BlockPublicPolicy>\
          <RestrictPublicBuckets>false</RestrictPublicBuckets>\
          </PublicAccessBlockConfiguration>",
    )
    .await;
    assert_eq!(
        unblocked.status, 200,
        "case {name:?}: the public access block must be accepted, got {} with {:?}",
        unblocked.status,
        text(&unblocked)
    );
    let policy = send_bytes(
        router,
        "PUT",
        &format!("/{name}?policy"),
        &[("content-type", "application/json")],
        format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[\
             {{\"Sid\":\"PublicRead\",\"Effect\":\"Allow\",\"Principal\":\"*\",\
             \"Action\":\"s3:GetObject\",\"Resource\":\"arn:aws:s3:::{name}/*\"}}]}}"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(
        policy.status, 204,
        "case {name:?}: the bucket policy must be accepted, got {} with {:?}",
        policy.status,
        text(&policy)
    );
}

/// Stand up one site: the bucket named for its domain, its documents, the settings that publish
/// it, and its website configuration.
async fn site(router: &MultiServiceRouter, name: &str, index: &str, error: &str, page: &str) {
    bucket(router, name).await;
    for (key, body) in [
        ("index.html", index),
        ("error.html", error),
        ("page.html", page),
    ] {
        let written = put_object(
            router,
            name,
            key,
            body.as_bytes(),
            &[("content-type", HTML)],
        )
        .await;
        assert_eq!(
            written.status, 200,
            "case {name:?}: {key:?} must be written first, got {} with {:?}",
            written.status,
            text(&written)
        );
    }
    publish(router, name).await;
    let configured = send_bytes(
        router,
        "PUT",
        &format!("/{name}?website"),
        &[("content-type", "application/xml")],
        b"<WebsiteConfiguration>\
          <IndexDocument><Suffix>index.html</Suffix></IndexDocument>\
          <ErrorDocument><Key>error.html</Key></ErrorDocument>\
          </WebsiteConfiguration>",
    )
    .await;
    assert_eq!(
        configured.status, 200,
        "case {name:?}: the website configuration must be accepted, got {} with {:?}",
        configured.status,
        text(&configured)
    );
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the first site's root, which addresses its index document",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/",
            status: 200,
            expected: Expected::Body(INDEX_ONE),
        },
        Row {
            case: "the same host in capitals, since a name is the same name in any case",
            host: SITE_ONE.to_ascii_uppercase(),
            method: "GET",
            path: "/",
            status: 200,
            expected: Expected::Body(INDEX_ONE),
        },
        Row {
            case: "the same host spelling the root label and carrying the port it was dialled on",
            host: format!("{SITE_ONE}.:80"),
            method: "GET",
            path: "/",
            status: 200,
            expected: Expected::Body(INDEX_ONE),
        },
        Row {
            case: "a key of the first site",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/page.html",
            status: 200,
            expected: Expected::Body(PAGE_ONE),
        },
        Row {
            case: "a HEAD of that key, which carries no body",
            host: SITE_ONE.to_string(),
            method: "HEAD",
            path: "/page.html",
            status: 200,
            expected: Expected::Body(""),
        },
        Row {
            case: "a key of the first site that is not there, which is its error document",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/missing.html",
            status: 404,
            expected: Expected::Body(ERROR_ONE),
        },
        Row {
            case: "a write, which a website endpoint does not serve",
            host: SITE_ONE.to_string(),
            method: "PUT",
            path: "/page.html",
            status: 405,
            expected: Expected::Document("MethodNotAllowed"),
        },
        Row {
            case: "the SECOND site's root on the same address, which selects the other bucket",
            host: SITE_TWO.to_string(),
            method: "GET",
            path: "/",
            status: 200,
            expected: Expected::Body(INDEX_TWO),
        },
        Row {
            case: "a key of the second site",
            host: SITE_TWO.to_string(),
            method: "GET",
            path: "/page.html",
            status: 200,
            expected: Expected::Body(PAGE_TWO),
        },
        Row {
            case: "a host naming a bucket that publishes no site",
            host: PLAIN_BUCKET.to_string(),
            method: "GET",
            path: "/",
            status: 404,
            expected: Expected::Document("NoSuchWebsiteConfiguration"),
        },
        Row {
            case: "a host in a published site's domain that names no bucket",
            host: ABSENT_BUCKET.to_string(),
            method: "GET",
            path: "/",
            status: 404,
            expected: Expected::Document("NoSuchBucket"),
        },
        Row {
            case: "a host in a domain this account publishes no site in",
            host: ANOTHER_DOMAIN.to_string(),
            method: "GET",
            path: "/",
            status: 404,
            expected: Expected::Unplaced,
        },
    ]
}

#[tokio::test]
async fn the_regional_website_endpoint_serves_the_bucket_its_host_names() {
    let router = router();
    site(&router, SITE_ONE, INDEX_ONE, ERROR_ONE, PAGE_ONE).await;
    site(&router, SITE_TWO, INDEX_TWO, ERROR_ONE, PAGE_TWO).await;
    // A bucket in the first site's domain that was never configured for website hosting, and
    // never published: what the endpoint answers for it is about the CONFIGURATION, which is
    // the answer that says its host selected this bucket.
    bucket(&router, PLAIN_BUCKET).await;

    for row in rows() {
        let answered = anonymous(&router, row.method, &row.host, row.path).await;
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {} for {} {:?} on {:?}, got {} with {:?}",
            row.case,
            row.status,
            row.method,
            row.path,
            row.host,
            answered.status,
            text(&answered)
        );
        match row.expected {
            Expected::Body(body) => {
                assert_eq!(
                    text(&answered),
                    body,
                    "case {:?}: expected the stored document on {:?}, got {:?}",
                    row.case,
                    row.host,
                    text(&answered)
                );
                assert_eq!(
                    answered.header("content-type").as_deref(),
                    Some(HTML),
                    "case {:?}: expected the media type the object is stored under, got {:?}",
                    row.case,
                    answered.header("content-type")
                );
            }
            Expected::Document(code) => {
                let body = text(&answered);
                assert!(
                    body.contains(&format!("Code: {code}")),
                    "case {:?}: expected the endpoint's own error page to carry Code {code} on \
                     {:?}, got {body:?}",
                    row.case,
                    row.host
                );
                assert_eq!(
                    answered.header("content-type").as_deref(),
                    Some(HTML),
                    "case {:?}: expected an HTML error page, got {:?}",
                    row.case,
                    answered.header("content-type")
                );
            }
            Expected::Unplaced => {
                assert_eq!(
                    answered.header("x-amzn-errortype").as_deref(),
                    Some("UnknownService"),
                    "case {:?}: expected the front door to place {:?} nowhere, got {:?}",
                    row.case,
                    row.host,
                    text(&answered)
                );
                assert!(
                    !text(&answered).contains("NoSuchBucket"),
                    "case {:?}: expected no S3 answer for {:?}, got {:?}",
                    row.case,
                    row.host,
                    text(&answered)
                );
            }
        }
    }
}

#[tokio::test]
async fn a_credentialed_request_on_a_sites_own_host_stays_on_the_rest_api() {
    let router = router();
    site(&router, SITE_ONE, INDEX_ONE, ERROR_ONE, PAGE_ONE).await;

    // The REST API addressed on the site's OWN host, path-style and SIGNED: the request names
    // the service it is for in its credential scope, so it is served the object's own bytes
    // rather than the site's index document.
    let read = super::bucket_lifecycle::send_bytes_to_host(
        &router,
        "GET",
        SITE_ONE,
        &format!("/{SITE_ONE}/page.html"),
        &[],
        b"",
    )
    .await;
    assert_eq!(
        (read.status, text(&read).as_str()),
        (200, PAGE_ONE),
        "case \"a signed read on the site's own host\": expected the object's bytes, got {} \
         with {:?}",
        read.status,
        text(&read)
    );

    // And a key that is not there is still `NoSuchKey` on the REST API, not the site's error
    // document: the website endpoint's rules are its own.
    let missing = super::bucket_lifecycle::send_bytes_to_host(
        &router,
        "GET",
        SITE_ONE,
        &format!("/{SITE_ONE}/missing.html"),
        &[],
        b"",
    )
    .await;
    assert_eq!(
        (missing.status, missing.error_code().as_str()),
        (404, "NoSuchKey"),
        "case \"a signed read of a missing key\": expected NoSuchKey from the REST API, got {} \
         with {:?}",
        missing.status,
        text(&missing)
    );
}
