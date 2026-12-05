// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for a site PUBLISHED at the Region's own S3 website endpoint whose public
//! read is narrowed by a CONDITION: the pattern a record for a customer domain in front of a
//! website bucket is built out of.
//!
//! RULE: at the Region's own website endpoint the bucket served is the one whose NAME is the
//! whole request `Host` — "the bucket name must be the same as the domain name" (Amazon S3 User
//! Guide, *Configuring a static website using a custom domain*) — and the read that selection
//! makes is the ANONYMOUS principal's, so it is served only what that bucket grants to everyone,
//! each grant judged with its own conditions against the request, `aws:Referer` among them ("use
//! this key to compare who referred the request in the client browser with the referer specified
//! in the policy", IAM User Guide, *Global condition keys*). A `Host` in a published site's
//! domain that names no bucket is `404` with Code `NoSuchBucket`.
//!
//! The sibling suite [`super::website_regional_endpoint_host`] pins the SELECTION over an
//! unconditioned public read; this one varies what the rule generalises over on the
//! AUTHORIZATION half of the same answer, which is what a published site is actually configured
//! with: WHICH site the host selects (two sites, in two domains, each with a referer of its own),
//! the `Referer` the request states (the value the site's grant names, another site's value, and
//! none at all), the path within the site, the method, the spelling of the host, and a host in
//! the site's domain holding no bucket.
//!
//! Every request goes over the wire through the router with no `Authorization` header at all,
//! exactly as a browser addressing a published site makes it, so what is pinned is the HTTP
//! behaviour (status, body, media type, error code and sentence).

use super::bucket_lifecycle::{router, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, put_object, text};
use smithy_server_runtime::MultiServiceRouter;

/// The media type the documents below are stored under, and the one a served document is
/// answered with — the type a site's HTML is uploaded with.
const HTML: &str = "text/html; charset=utf-8";

/// The two sites this suite publishes, each a bucket NAMED for the domain its site is served at,
/// in a domain of its own.
const SITE_ONE: &str = "www.referer-site-one.example.test";
/// See [`SITE_ONE`].
const SITE_TWO: &str = "assets.referer-site-two.example.test";

/// The `Referer` each site's grant names, which is the value a request of that site has to state
/// to be served it.
const REFERER_ONE: &str = "https://referer-site-one.example.test/";
/// See [`REFERER_ONE`].
const REFERER_TWO: &str = "https://referer-site-two.example.test/";

/// A name in the FIRST site's domain that no bucket is held under: the host whose answer says the
/// bucket really was selected by the `Host`.
const ABSENT_BUCKET: &str = "absent.referer-site-one.example.test";

/// The documents each site serves.
const INDEX_ONE: &str = "<html>referer site one index</html>";
/// See [`INDEX_ONE`].
const PAGE_ONE: &str = "<html>referer site one page</html>";
/// See [`INDEX_ONE`].
const INDEX_TWO: &str = "<html>referer site two index</html>";

/// The code and the sentence S3 answers a read the public may not make with, as its own error
/// page carries them.
const ACCESS_DENIED: (&str, &str) = ("AccessDenied", "Access Denied");
/// The code and the sentence for a `Host` naming no bucket.
const NO_SUCH_BUCKET: (&str, &str) = ("NoSuchBucket", "The specified bucket does not exist");
/// The code and the sentence for a key the public may read that is not there.
const NO_SUCH_KEY: (&str, &str) = ("NoSuchKey", "The specified key does not exist.");

/// What a row expects of the answer.
enum Expected {
    /// The answer carries exactly these bytes, served as [`HTML`].
    Body(&'static str),
    /// The answer is the website endpoint's own HTML error page, carrying this code and this
    /// sentence.
    Document((&'static str, &'static str)),
}

/// One row: how the request is addressed and what it states, and what the endpoint must answer.
struct Row {
    case: &'static str,
    host: String,
    method: &'static str,
    path: &'static str,
    referer: Option<&'static str>,
    status: u16,
    expected: Expected,
}

/// One ANONYMOUS request to `host`, stating `referer` when it states one: no `Authorization`
/// header at all, which is what a browser addressing a published site sends.
async fn anonymous(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    referer: Option<&str>,
) -> Answer {
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("http://{host}{path}"))
        .header("host", host);
    if let Some(referer) = referer {
        request = request.header("referer", referer);
    }
    let request = request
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

/// Stand up one site the way a client publishes one: the bucket named for its domain, its
/// documents, every Block Public Access setting off, a public `s3:GetObject` grant CONDITIONED on
/// the `Referer` the site is linked from, and the website configuration naming its index
/// document.
async fn site(router: &MultiServiceRouter, name: &str, referer: &str, index: &str, page: &str) {
    bucket(router, name).await;
    for (key, body) in [("index.html", index), ("page.html", page)] {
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
             {{\"Sid\":\"PublicReadFromTheSite\",\"Effect\":\"Allow\",\"Principal\":\"*\",\
             \"Action\":\"s3:GetObject\",\"Resource\":\"arn:aws:s3:::{name}/*\",\
             \"Condition\":{{\"StringEquals\":{{\"aws:Referer\":\"{referer}\"}}}}}}]}}"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(
        policy.status, 204,
        "case {name:?}: the referer-conditioned policy must be accepted, got {} with {:?}",
        policy.status,
        text(&policy)
    );
    let configured = send_bytes(
        router,
        "PUT",
        &format!("/{name}?website"),
        &[("content-type", "application/xml")],
        b"<WebsiteConfiguration>\
          <IndexDocument><Suffix>index.html</Suffix></IndexDocument>\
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
            case: "the first site's root, stating the referer its grant names",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/",
            referer: Some(REFERER_ONE),
            status: 200,
            expected: Expected::Body(INDEX_ONE),
        },
        Row {
            case: "the same host in capitals, with the root label spelled and the port dialled",
            host: format!("{}.:80", SITE_ONE.to_ascii_uppercase()),
            method: "GET",
            path: "/",
            referer: Some(REFERER_ONE),
            status: 200,
            expected: Expected::Body(INDEX_ONE),
        },
        Row {
            case: "a key of the first site",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/page.html",
            referer: Some(REFERER_ONE),
            status: 200,
            expected: Expected::Body(PAGE_ONE),
        },
        Row {
            case: "a HEAD of that key, which carries no body",
            host: SITE_ONE.to_string(),
            method: "HEAD",
            path: "/page.html",
            referer: Some(REFERER_ONE),
            status: 200,
            expected: Expected::Body(""),
        },
        Row {
            case: "the first site's root stating no referer at all",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/",
            referer: None,
            status: 403,
            expected: Expected::Document(ACCESS_DENIED),
        },
        Row {
            case: "the first site's root stating the OTHER site's referer",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/",
            referer: Some(REFERER_TWO),
            status: 403,
            expected: Expected::Document(ACCESS_DENIED),
        },
        Row {
            case: "a key of the first site the request may read that is not there",
            host: SITE_ONE.to_string(),
            method: "GET",
            path: "/missing.html",
            referer: Some(REFERER_ONE),
            status: 404,
            expected: Expected::Document(NO_SUCH_KEY),
        },
        Row {
            case: "the SECOND site's root on the same address, which selects the other bucket",
            host: SITE_TWO.to_string(),
            method: "GET",
            path: "/",
            referer: Some(REFERER_TWO),
            status: 200,
            expected: Expected::Body(INDEX_TWO),
        },
        Row {
            case: "the second site's root stating the FIRST site's referer",
            host: SITE_TWO.to_string(),
            method: "GET",
            path: "/",
            referer: Some(REFERER_ONE),
            status: 403,
            expected: Expected::Document(ACCESS_DENIED),
        },
        Row {
            case: "a host in the first site's domain that names no bucket",
            host: ABSENT_BUCKET.to_string(),
            method: "GET",
            path: "/",
            referer: Some(REFERER_ONE),
            status: 404,
            expected: Expected::Document(NO_SUCH_BUCKET),
        },
        Row {
            case: "a write to the first site, which a website endpoint does not serve",
            host: SITE_ONE.to_string(),
            method: "PUT",
            path: "/page.html",
            referer: Some(REFERER_ONE),
            status: 405,
            expected: Expected::Document((
                "MethodNotAllowed",
                "The specified method is not allowed against this resource.",
            )),
        },
    ]
}

#[tokio::test]
async fn a_conditioned_public_read_is_served_by_the_host_the_request_names() {
    let router = router();
    site(&router, SITE_ONE, REFERER_ONE, INDEX_ONE, PAGE_ONE).await;
    site(&router, SITE_TWO, REFERER_TWO, INDEX_TWO, PAGE_ONE).await;

    for row in rows() {
        let answered = anonymous(&router, row.method, &row.host, row.path, row.referer).await;
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {} for {} {:?} on {:?} stating {:?}, got {} with {:?}",
            row.case,
            row.status,
            row.method,
            row.path,
            row.host,
            row.referer,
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
            Expected::Document((code, message)) => {
                let body = text(&answered);
                assert!(
                    body.contains(&format!("Code: {code}")),
                    "case {:?}: expected the endpoint's own error page to carry Code {code} on \
                     {:?}, got {body:?}",
                    row.case,
                    row.host
                );
                assert!(
                    body.contains(&format!("Message: {message}")),
                    "case {:?}: expected that page to carry the sentence {message:?} on {:?}, \
                     got {body:?}",
                    row.case,
                    row.host
                );
            }
        }
    }
}

#[tokio::test]
async fn the_conditioned_grant_decides_the_same_read_on_every_address_of_the_site() {
    let router = router();
    site(&router, SITE_ONE, REFERER_ONE, INDEX_ONE, PAGE_ONE).await;

    // The SAME site on its own VIRTUAL-HOSTED website host: the other address AWS serves a site
    // at, where the grant's condition decides the read exactly as it does at the Region's
    // endpoint — the condition travels with the request, not with the address.
    for (case, host) in [
        (
            "the bucket's own website host, dotted spelling",
            format!("{SITE_ONE}.s3-website.us-east-1.amazonaws.com"),
        ),
        (
            "the bucket's own website host, hyphenated spelling",
            format!("{SITE_ONE}.s3-website-us-east-1.amazonaws.com"),
        ),
    ] {
        let served = anonymous(&router, "GET", &host, "/", Some(REFERER_ONE)).await;
        assert_eq!(
            (served.status, text(&served).as_str()),
            (200, INDEX_ONE),
            "case {case:?}: expected the index document on {host:?}, got {} with {:?}",
            served.status,
            text(&served)
        );
        let refused = anonymous(&router, "GET", &host, "/", None).await;
        assert_eq!(
            refused.status, 403,
            "case {case:?}: expected the conditioned grant to refuse a request stating no \
             referer on {host:?}, got {} with {:?}",
            refused.status,
            text(&refused)
        );
    }
}
