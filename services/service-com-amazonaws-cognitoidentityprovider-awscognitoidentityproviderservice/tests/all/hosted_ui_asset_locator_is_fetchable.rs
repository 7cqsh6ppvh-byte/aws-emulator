// SPDX-License-Identifier: CC0-1.0

//! The hosted UI (classic) LOGO a `SetUICustomization` uploaded, fetched back
//! through the locator the answer published — driven through the router exactly
//! as an SDK and a browser drive it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`, then an anonymous `GET` of the
//! published URL at the authority it carries).
//!
//! The rule the rows assert, one level above the recorded case (a logo uploaded
//! for one level of one pool, whose locator carried a content-delivery hostname
//! no client of this emulator resolves to it, so the uploaded bytes could never
//! be fetched):
//!
//! > A URL this service publishes for a caller to FETCH LATER carries the
//! > authority of an endpoint this emulator answers on, as that endpoint was
//! > addressed — for `UICustomizationType.ImageUrl`, the `host[:port]` the
//! > request reached when it reached an endpoint of this emulator — and a
//! > request to it answers the stored resource, which for that member is the
//! > uploaded `ImageFile` blob byte for byte, unchanged however often it is
//! > fetched and whichever hostnames the pool's own hosted domains carry.
//!
//! `UICustomizationType.ImageUrl` is "A URL path to the hosted logo image of
//! your UI customization"
//! (`smithy_query(query="shape",shape="UICustomizationType")`), and
//! `SetUICustomization.ImageFile` is "the image that you want to set as your
//! login in the classic hosted UI, as a Base64-formatted binary object"
//! (`smithy_query(query="doc",shape="SetUICustomization",member="ImageFile")`),
//! so what the locator addresses is that blob, and the only authority a client
//! of this emulator resolves to the process holding it is one this emulator is
//! reached at.
//!
//! The rows span what the rule generalises over: WHICH address the branding call
//! reached (the served data port, another local address, the loopback name, a
//! bracketed IPv6 literal), WHICH hosted domains the pool already holds when the
//! asset is published — none, the Amazon Cognito prefix domain, a custom domain,
//! both — so the content-delivery hostnames those domains carry are present and
//! still unpublished, WHICH level the branding is stored at (the pool-level
//! `ALL` default or one app client), and the SIZE and byte content of the blob,
//! from a single byte through every byte value to the largest file the service
//! takes.
//!
//! `hosted_ui_asset_endpoint` holds the same rule for which endpoint a locator
//! names, and `hosted_ui_asset_domain` for the caller that reaches no endpoint
//! of this emulator; this suite is about the uploaded BLOB coming back, byte for
//! byte, through the locator a caller that reached this emulator was handed.

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// A request's SigV4 credential scope is what routes it to this service. The
/// signature is never checked here: the suite turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// A host AWS itself publishes this service at, which is no endpoint of this
/// emulator: the pools and app clients every row needs are created through it,
/// so nothing but the branding call decides the locator under test.
const AWS_ENDPOINT: &str = "cognito-idp.us-east-1.amazonaws.com";

/// The `ClientId` that names a pool's POOL-LEVEL branding: "Set the default
/// configuration for all clients with a ClientId of ALL"
/// (`smithy_query(query="doc",shape="SetUICustomization")`).
const ALL_CLIENTS: &str = "ALL";

/// The DNS zones AWS serves its own endpoints and hosted UI assets in: this
/// service's regional endpoints and a pool's Amazon Cognito domain live under
/// `amazonaws.com` and `amazoncognito.com`
/// (`smithy_query(query="doc",shape="CreateUserPoolDomain",member="Domain")`),
/// and a pool's hosted UI assets are fronted by a distribution of the content
/// delivery network, which `DomainDescriptionType.CloudFrontDistribution`
/// reports. A name in any of them resolves nowhere near this process, so no
/// locator handed to a caller that reached this emulator may carry one.
const ZONES_AWS_SERVES: [&str; 3] = [".amazonaws.com", ".amazoncognito.com", ".cloudfront.net"];

/// The largest logo the SERVICE takes: the classic hosted UI logo is published
/// with a ceiling of 100 KB, inside what `ImageFileType` admits
/// (`smithy_query(query="shape",shape="ImageFileType")`, length 0..131072).
const MAX_UI_IMAGE_FILE: usize = 100 * 1024;

/// One emulator with just this service mounted.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice::EmulatedService::new(engine),
    );
    router.set_request_authentication(false);
    router
}

/// Call `operation` with `body`, addressed to `endpoint`, and answer its status
/// and JSON body.
async fn call_on(
    router: &MultiServiceRouter,
    endpoint: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", endpoint)
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header("authorization", AUTHORIZATION)
        .body(Bytes::from(body.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, payload)
}

/// Call `operation` on `endpoint`, requiring success.
async fn ok_on(
    router: &MultiServiceRouter,
    case: &str,
    endpoint: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, payload) = call_on(router, endpoint, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// Create a pool and answer its minted `UserPoolId`.
async fn pool(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = ok_on(
        router,
        case,
        AWS_ENDPOINT,
        "CreateUserPool",
        &json!({ "PoolName": name }),
    )
    .await;
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted pool id, got {created}"))
        .to_string()
}

/// Create an app client in `user_pool_id` and answer its minted `ClientId`.
async fn client(router: &MultiServiceRouter, case: &str, user_pool_id: &str, name: &str) -> String {
    let created = ok_on(
        router,
        case,
        AWS_ENDPOINT,
        "CreateUserPoolClient",
        &json!({ "UserPoolId": user_pool_id, "ClientName": name }),
    )
    .await;
    created["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted client id, got {created}"))
        .to_string()
}

/// Give `user_pool_id` an Amazon Cognito prefix domain and answer the
/// `CloudFrontDistribution` a read of that domain reports: the hostname that
/// fronts the pool's hosted UI assets on AWS. Read over the wire, so this suite
/// names no value of its own.
async fn prefix_domain_distribution(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    prefix: &str,
) -> String {
    ok_on(
        router,
        case,
        AWS_ENDPOINT,
        "CreateUserPoolDomain",
        &json!({ "UserPoolId": user_pool_id, "Domain": prefix }),
    )
    .await;
    let described = ok_on(
        router,
        case,
        AWS_ENDPOINT,
        "DescribeUserPoolDomain",
        &json!({ "Domain": prefix }),
    )
    .await;
    described["DomainDescription"]["CloudFrontDistribution"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a created domain reports its distribution, got {described}")
        })
        .to_string()
}

/// Give `user_pool_id` a CUSTOM domain and answer the `CloudFrontDomain` the
/// create reports for it: a second hostname of the content delivery network the
/// pool holds, which no locator of this emulator may carry either.
async fn custom_domain_distribution(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    domain: &str,
) -> String {
    let created = ok_on(
        router,
        case,
        AWS_ENDPOINT,
        "CreateUserPoolDomain",
        &json!({
            "UserPoolId": user_pool_id,
            "Domain": domain,
            "CustomDomainConfig": {
                "CertificateArn":
                    "arn:aws:acm:us-east-1:123456789012:certificate/\
                     11111111-2222-3333-4444-555555555555",
            },
        }),
    )
    .await;
    created["CloudFrontDomain"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a custom domain reports its distribution, got {created}")
        })
        .to_string()
}

/// A `SetUICustomization` body; `ImageFile` is a blob, so it travels
/// base64-encoded.
fn set_request(user_pool_id: &str, client_id: Option<&str>, image: &[u8]) -> Value {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    if let Some(client_id) = client_id {
        body.insert("ClientId".to_string(), json!(client_id));
    }
    body.insert(
        "ImageFile".to_string(),
        json!(::aws_smithy_types::base64::encode(image)),
    );
    Value::Object(body)
}

/// The authority of the locator `url`: what the `https://` scheme is followed by,
/// up to the path.
fn authority(case: &str, url: &str) -> String {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .map(ToString::to_string)
        .unwrap_or_else(|| panic!("case {case:?}: {url} must be an https locator"))
}

/// The path of the locator `url`, which is what a browser GETs.
fn path(case: &str, url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url} must be an https locator"));
    let at = rest
        .find('/')
        .unwrap_or_else(|| panic!("case {case:?}: {url} must carry a path"));
    rest[at..].to_string()
}

/// An ANONYMOUS `GET` of `url` at the authority it carries, as the browser that
/// was handed it sends: no credential and no `X-Amz-Target`.
async fn fetch(router: &MultiServiceRouter, case: &str, url: &str) -> (u16, Vec<u8>) {
    let request = http::Request::builder()
        .method("GET")
        .uri(path(case, url))
        .header("host", authority(case, url))
        .body(Bytes::new())
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.body().to_vec())
}

/// One row: the endpoint of this emulator the branding call reached, the hosted
/// domains the pool holds while the asset is published, the level the branding
/// is stored at, and the blob uploaded as the logo.
struct Row {
    case: &'static str,
    /// The `Host` the branding call carries: an address of this emulator.
    endpoint: &'static str,
    /// Whether the pool holds an Amazon Cognito prefix domain by then.
    prefix_domain: bool,
    /// Whether the pool holds a CUSTOM domain by then.
    custom_domain: bool,
    /// Whether the branding is stored at an app client rather than at the
    /// pool-level default.
    client_level: bool,
    /// The bytes uploaded as `ImageFile`.
    logo: Vec<u8>,
}

/// The table. Each row differs from the others in the endpoint form, the hosted
/// domains the pool holds, the level the branding is stored at and the blob
/// uploaded — the axes the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a PNG at the pool-level default of a pool with no hosted domain",
            endpoint: "127.0.0.1:9297",
            prefix_domain: false,
            custom_domain: false,
            client_level: false,
            logo: b"\x89PNG\r\n\x1a\n first logo bytes".to_vec(),
        },
        Row {
            case: "a one-byte blob at an app client of a pool with a prefix domain",
            endpoint: "127.0.0.1",
            prefix_domain: true,
            custom_domain: false,
            client_level: true,
            logo: vec![0x2a],
        },
        Row {
            case: "every byte value at the pool-level default of a pool with a custom domain",
            endpoint: "localhost:14443",
            prefix_domain: false,
            custom_domain: true,
            client_level: false,
            logo: (0u8..=255).collect(),
        },
        Row {
            case: "a JPEG at an app client of a pool holding both kinds of hosted domain",
            endpoint: "[::1]:9297",
            prefix_domain: true,
            custom_domain: true,
            client_level: true,
            logo: b"\xff\xd8\xff\xe0\x00\x10JFIF\x00 jpeg logo bytes".to_vec(),
        },
        Row {
            case: "a blob at the service's own ceiling of 100 KB",
            endpoint: "192.168.5.4:8443",
            prefix_domain: true,
            custom_domain: false,
            client_level: false,
            logo: b"\x89PNG\r\n\x1a\n"
                .iter()
                .copied()
                .chain((8..MAX_UI_IMAGE_FILE).map(|index| (index % 251) as u8))
                .collect(),
        },
    ]
}

/// The locator the answer published is an address of this emulator, and the
/// browser handed it gets the uploaded blob back byte for byte — from the write's
/// own answer, from every later read, and however often it is fetched.
#[tokio::test]
async fn an_uploaded_logo_is_fetched_back_through_the_published_locator() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let router = router();
        let user_pool_id = pool(&router, case, &format!("asset-fetch-{index}")).await;
        let app_client = client(
            &router,
            case,
            &user_pool_id,
            &format!("asset-fetch-client-{index}"),
        )
        .await;

        // The hostnames of the content delivery network this pool holds while
        // the asset is published. They are AWS's own addresses for the hosted UI
        // of a pool, so a caller that reached THIS emulator is handed neither.
        let mut aws_asset_hosts: Vec<String> = Vec::new();
        if row.prefix_domain {
            aws_asset_hosts.push(
                prefix_domain_distribution(
                    &router,
                    case,
                    &user_pool_id,
                    &format!("asset-fetch-{index}"),
                )
                .await,
            );
        }
        if row.custom_domain {
            aws_asset_hosts.push(
                custom_domain_distribution(
                    &router,
                    case,
                    &user_pool_id,
                    &format!("auth.asset-fetch-{index}.example.com"),
                )
                .await,
            );
        }

        let level = if row.client_level {
            app_client.clone()
        } else {
            ALL_CLIENTS.to_string()
        };
        let written = ok_on(
            &router,
            case,
            row.endpoint,
            "SetUICustomization",
            &set_request(
                &user_pool_id,
                row.client_level.then_some(app_client.as_str()),
                &row.logo,
            ),
        )
        .await;

        // Two reads of the same level, so the locator the write published is the
        // one every later reader is handed too.
        let mut answers: Vec<(&str, Value)> = vec![(
            "SetUICustomization",
            written["UICustomization"].clone(),
        )];
        for _ in 0..2 {
            let read = ok_on(
                &router,
                case,
                row.endpoint,
                "GetUICustomization",
                &json!({ "UserPoolId": user_pool_id, "ClientId": level }),
            )
            .await;
            answers.push(("GetUICustomization", read["UICustomization"].clone()));
        }

        let mut published: Vec<String> = Vec::new();
        for (answered_by, rendered) in &answers {
            let url = rendered["ImageUrl"].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: {answered_by} publishes ImageUrl, got {rendered}")
            });
            let carried = authority(case, url);
            assert_eq!(
                carried, row.endpoint,
                "case {case:?}: {answered_by} must publish ImageUrl at the endpoint the \
                 request reached ({:?}), got {url}",
                row.endpoint
            );
            for zone in ZONES_AWS_SERVES {
                assert!(
                    !carried.ends_with(zone),
                    "case {case:?}: {answered_by} must not publish ImageUrl in a zone AWS \
                     serves ({zone}), got {url}"
                );
            }
            for aws_host in &aws_asset_hosts {
                assert_ne!(
                    &carried, aws_host,
                    "case {case:?}: {answered_by} must not publish ImageUrl at the pool's AWS \
                     asset hostname, got {url}"
                );
            }

            // The browser handed the locator fetches it twice: a read of the
            // asset serves the stored bytes and changes nothing about them.
            for attempt in 1..=2 {
                let (status, served) = fetch(&router, case, url).await;
                assert_eq!(
                    (status, served == row.logo),
                    (200, true),
                    "case {case:?}: fetch {attempt} of {answered_by}'s ImageUrl must serve the \
                     {} uploaded bytes, got {status} with {} bytes",
                    row.logo.len(),
                    served.len()
                );
            }
            published.push(url.to_string());
        }

        assert!(
            published.windows(2).all(|pair| pair[0] == pair[1]),
            "case {case:?}: the write and every later read publish one locator, got {published:?}"
        );
    }
}
