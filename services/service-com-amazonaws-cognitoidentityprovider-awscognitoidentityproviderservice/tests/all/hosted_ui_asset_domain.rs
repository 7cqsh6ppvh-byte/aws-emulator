// SPDX-License-Identifier: CC0-1.0

//! WHERE the classic hosted UI of a user pool publishes the assets a
//! `SetUICustomization` stored: the authority the `ImageUrl` and the `CSSUrl` of
//! a rendered UI customization carry — driven through the router exactly as an
//! SDK and a browser drive them (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`, and an anonymous `GET` of the
//! published path).
//!
//! The rule under test: a hosted UI asset locator
//! (`UICustomizationType.ImageUrl`, and the `CSSUrl` beside it) is a URL a
//! BROWSER fetches, so it is rooted at an endpoint that serves the asset: the
//! endpoint of THIS emulator the request reached, for the caller that reached
//! one, and otherwise — a caller that resolves AWS's own hostnames reaches no
//! endpoint of this emulator — the CloudFront distribution that fronts THAT
//! POOL's hosted UI assets, held in service state, which is the same asset
//! domain a read of the pool's Amazon Cognito domain reports as
//! `DomainDescriptionType.CloudFrontDistribution`. For that caller the
//! authority is therefore a property of the pool: the same for the write's own
//! answer and every later read, the pool's own rather than another pool's, and
//! never a host of some other pool's custom domain.
//!
//! Each table row names the case it asserts and every assertion reports the
//! value it actually saw.

use bytes::Bytes;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// A request's SigV4 credential scope is what routes it to this service. The
/// signature is never checked here: the suite turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The endpoint the requests of this suite arrive at: a host AWS itself
/// publishes this service at, which is no endpoint of this emulator, so a
/// locator answered to it names the pool's hosted UI asset domain
/// ([`asset_domain`]) — while the path it publishes is served to a browser that
/// reaches this emulator.
const ENDPOINT: &str = "cognito-idp.us-east-1.amazonaws.com";

/// A second endpoint the same emulator answers on — an address and port, the
/// shape this emulator's own listener carries — so a row can show that a
/// request reaching the emulator's own endpoint is published that endpoint.
const OTHER_ENDPOINT: &str = "127.0.0.1:9297";

/// The `ClientId` that names a pool's POOL-LEVEL branding: "Set the default
/// configuration for all clients with a ClientId of ALL"
/// (`smithy_query(query="doc",shape="SetUICustomization")`).
pub(crate) const ALL_CLIENTS: &str = "ALL";

/// The literal token the `CSSUrl` a WRITE publishes carries where the version
/// of the document to fetch goes, which a client substitutes the `CSSVersion` it
/// holds into.
pub(crate) const VERSION_PLACEHOLDER: &str = "{{css_version}}";

/// The suffix every CloudFront distribution domain carries, which is the form
/// `DomainDescriptionType.CloudFrontDistribution` reports ("The Amazon
/// CloudFront endpoint that hosts your custom domain",
/// `smithy_query(query="shape",shape="DomainDescriptionType")`).
const CLOUDFRONT_SUFFIX: &str = ".cloudfront.net";

/// One emulator with just this service mounted.
pub(crate) fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice::EmulatedService::new(engine),
    );
    router.set_request_authentication(false);
    router
}

/// Call `operation` with `body`, addressed to `endpoint`, and return its status
/// and JSON response body.
pub(crate) async fn call_on(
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

/// Call `operation` on [`ENDPOINT`], requiring success, and return its response
/// body.
pub(crate) async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = call_on(router, ENDPOINT, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// Create a pool and return its minted `UserPoolId`.
pub(crate) async fn pool(router: &MultiServiceRouter, name: &str) -> String {
    let created = ok(router, "CreateUserPool", &json!({ "PoolName": name })).await;
    created["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string()
}

/// Create an app client in `user_pool_id` and return its minted `ClientId`.
pub(crate) async fn client(router: &MultiServiceRouter, user_pool_id: &str, name: &str) -> String {
    let created = ok(
        router,
        "CreateUserPoolClient",
        &json!({ "UserPoolId": user_pool_id, "ClientName": name }),
    )
    .await;
    created["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted client id")
        .to_string()
}

/// A `SetUICustomization` request body; a member left `None` is left out of the
/// request entirely. `ImageFile` is a blob, so it travels base64-encoded.
pub(crate) fn set_request(
    user_pool_id: &str,
    client_id: Option<&str>,
    css: Option<&str>,
    image_file: Option<&[u8]>,
) -> Value {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    if let Some(client_id) = client_id {
        body.insert("ClientId".to_string(), json!(client_id));
    }
    if let Some(css) = css {
        body.insert("CSS".to_string(), json!(css));
    }
    if let Some(image_file) = image_file {
        body.insert(
            "ImageFile".to_string(),
            json!(::aws_smithy_types::base64::encode(image_file)),
        );
    }
    Value::Object(body)
}

/// Give `user_pool_id` an Amazon Cognito prefix domain named `prefix` and answer
/// the `CloudFrontDistribution` a read of that domain reports: the asset domain
/// the pool's hosted UI is served through, read over the wire so this suite
/// names no value of its own.
pub(crate) async fn hosted_domain_distribution(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    prefix: &str,
) -> String {
    ok(
        router,
        "CreateUserPoolDomain",
        &json!({ "UserPoolId": user_pool_id, "Domain": prefix }),
    )
    .await;
    let described = ok(
        router,
        "DescribeUserPoolDomain",
        &json!({ "Domain": prefix }),
    )
    .await;
    described["DomainDescription"]["CloudFrontDistribution"]
        .as_str()
        .unwrap_or_else(|| panic!("a created domain reports its distribution, got {described}"))
        .to_string()
}

/// Give `user_pool_id` a CUSTOM domain, which provisions a CloudFront
/// distribution of its own, and answer the `CloudFrontDomain` the create
/// reports for it.
async fn custom_domain(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    domain: &str,
    certificate: &str,
) -> String {
    let created = ok(
        router,
        "CreateUserPoolDomain",
        &json!({
            "UserPoolId": user_pool_id,
            "Domain": domain,
            "CustomDomainConfig": { "CertificateArn": certificate },
        }),
    )
    .await;
    created["CloudFrontDomain"]
        .as_str()
        .unwrap_or_else(|| panic!("a custom domain reports its distribution, got {created}"))
        .to_string()
}

/// The authority of the locator `url`, with the `https://` scheme and the path
/// taken off.
pub(crate) fn authority(case: &str, url: &str) -> String {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .map(ToString::to_string)
        .unwrap_or_else(|| panic!("case {case:?}: {url} must be an https locator"))
}

/// The path of the locator `url`, which is what a browser GETs.
pub(crate) fn path(case: &str, url: &str) -> String {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url} must be an https locator"));
    let at = rest
        .find('/')
        .unwrap_or_else(|| panic!("case {case:?}: {url} must carry a path"));
    rest[at..].to_string()
}

/// An ANONYMOUS `GET` of `url`, as a browser rendering the hosted UI fetches an
/// asset: no credential and no `X-Amz-Target`, only the authority and the path
/// this service published. Answers the status and the body.
pub(crate) async fn fetch(router: &MultiServiceRouter, case: &str, url: &str) -> (u16, Vec<u8>) {
    let request = http::Request::builder()
        .method("GET")
        .uri(path(case, url))
        .header("host", authority(case, url))
        .body(Bytes::new())
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.body().to_vec())
}

/// One row of the table: a user pool, the hosted domains it holds when the
/// customization is written, and the level the customization is stored at.
struct AssetCase {
    case: &'static str,
    /// Whether the pool holds an Amazon Cognito prefix domain before the write.
    prefix_domain_first: bool,
    /// Whether the pool holds a CUSTOM domain before the write.
    custom_domain_first: bool,
    /// Whether the customization is stored at an app client rather than at the
    /// pool-level default.
    client_level: bool,
}

/// The table. The rows differ along what the rule generalises over: which hosted
/// domains the pool holds when the asset is published — none, the Amazon Cognito
/// prefix domain, a custom domain with a CloudFront distribution of its own, and
/// both — and the level the customization is stored at.
fn asset_cases() -> Vec<AssetCase> {
    vec![
        AssetCase {
            case: "the pool-level default of a pool with no hosted domain yet",
            prefix_domain_first: false,
            custom_domain_first: false,
            client_level: false,
        },
        AssetCase {
            case: "an app client of a pool with an Amazon Cognito prefix domain",
            prefix_domain_first: true,
            custom_domain_first: false,
            client_level: true,
        },
        AssetCase {
            case: "the pool-level default of a pool with a custom domain of its own",
            prefix_domain_first: false,
            custom_domain_first: true,
            client_level: false,
        },
        AssetCase {
            case: "an app client of a pool holding both kinds of hosted domain",
            prefix_domain_first: true,
            custom_domain_first: true,
            client_level: true,
        },
    ]
}

#[tokio::test]
async fn every_published_asset_is_rooted_at_the_pools_own_asset_domain() {
    let router = router();
    let mut published: Vec<(&str, String)> = Vec::new();

    for (index, row) in asset_cases().into_iter().enumerate() {
        let case = row.case;
        let user_pool_id = pool(&router, &format!("asset-domain-{index}")).await;
        let app_client = client(&router, &user_pool_id, &format!("asset-client-{index}")).await;
        let prefix = format!("asset-domain-{index}");
        let level = if row.client_level {
            app_client.clone()
        } else {
            ALL_CLIENTS.to_string()
        };
        // The distribution a read of the pool's Amazon Cognito domain reports,
        // which is the asset domain the locators owe. A row that holds no prefix
        // domain while the asset is published creates it afterwards instead: the
        // asset domain belongs to the POOL, so when the domain is created
        // changes nothing about it.
        let mut asset_domain = if row.prefix_domain_first {
            Some(hosted_domain_distribution(&router, &user_pool_id, &prefix).await)
        } else {
            None
        };
        let own_distribution = if row.custom_domain_first {
            Some(
                custom_domain(
                    &router,
                    &user_pool_id,
                    &format!("auth.asset-{index}.example.com"),
                    "arn:aws:acm:us-east-1:123456789012:certificate/11111111-2222-3333-4444-555555555555",
                )
                .await,
            )
        } else {
            None
        };

        let css = format!(".case-{index} {{ color: #112233; }}");
        // A PNG signature, so the served asset announces the media type the
        // stored bytes carry, then bytes of this row's own.
        let logo: Vec<u8> = b"\x89PNG\r\n\x1a\n"
            .iter()
            .copied()
            .chain(format!("logo {index}").into_bytes())
            .collect();
        let written = ok(
            &router,
            "SetUICustomization",
            &set_request(
                &user_pool_id,
                row.client_level.then_some(app_client.as_str()),
                Some(&css),
                Some(&logo),
            ),
        )
        .await;
        let written = &written["UICustomization"];
        let read = ok(
            &router,
            "GetUICustomization",
            &json!({ "UserPoolId": user_pool_id, "ClientId": level }),
        )
        .await;
        let read = &read["UICustomization"];

        if asset_domain.is_none() {
            asset_domain = Some(hosted_domain_distribution(&router, &user_pool_id, &prefix).await);
        }
        let asset_domain = asset_domain.expect("the pool's asset domain");
        assert!(
            asset_domain.ends_with(CLOUDFRONT_SUFFIX),
            "case {case:?}: the pool's asset domain is a CloudFront distribution, got \
             {asset_domain:?}"
        );

        // Every locator either answer carries is rooted at THAT asset domain,
        // these requests having reached a host AWS publishes this service at
        // rather than an endpoint of this emulator.
        for (member, rendered) in [
            ("ImageUrl", written),
            ("CSSUrl", written),
            ("ImageUrl", read),
            ("CSSUrl", read),
        ] {
            let url = rendered[member].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: a stored asset publishes {member}, got {rendered}")
            });
            assert_eq!(
                authority(case, url),
                asset_domain,
                "case {case:?}: {member} must be rooted at the pool's asset domain, got {url}"
            );
        }

        // The write's answer and the read's answer are rooted at ONE authority
        // and address ONE level's assets, so a client that compares them, or
        // stores one and reads the other, sees the same asset. The logo locator
        // is one URL; the style sheet's is the write's TEMPLATE and the read's
        // substituted revision of it.
        assert_eq!(
            written["ImageUrl"], read["ImageUrl"],
            "case {case:?}: the read must publish the write's ImageUrl, got {read}"
        );
        let version = written["CSSVersion"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a stored style sheet reports its version"));
        let template = written["CSSUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the write publishes a CSS locator"));
        let substituted = template.replace(VERSION_PLACEHOLDER, version);
        assert_eq!(
            read["CSSUrl"],
            json!(substituted),
            "case {case:?}: the read must publish the write's template at the version in \
             force, got {read}"
        );

        // The published paths are the pool's, the level's and — for the style
        // sheet — the version segment each answer carries.
        assert_eq!(
            (
                path(case, written["ImageUrl"].as_str().expect("a logo locator")),
                path(case, template),
            ),
            (
                format!("/{user_pool_id}/{level}/assets/login_logo.png"),
                format!("/{user_pool_id}/{level}/{VERSION_PLACEHOLDER}/assets/CSS/custom-css.css"),
            ),
            "case {case:?}: the published paths name the level's stored assets, got {written}"
        );

        // A custom domain's own distribution is the caller's to point an alias
        // record at and is not where the pool's assets are published.
        if let Some(own) = &own_distribution {
            assert_ne!(
                own, &asset_domain,
                "case {case:?}: a custom domain provisions a distribution of its own, got \
                 {own:?} for both"
            );
        }

        // The locators really serve the stored bytes: the logo at the URL the
        // write published, the style sheet at the version-substituted one a
        // client follows.
        for (member, url, expected) in [
            (
                "ImageUrl",
                written["ImageUrl"].as_str().expect("a logo locator").to_string(),
                logo.clone(),
            ),
            ("CSSUrl", substituted.clone(), css.clone().into_bytes()),
        ] {
            let (status, served) = fetch(&router, case, &url).await;
            assert_eq!(
                (status, served == expected),
                (200, true),
                "case {case:?}: {member} must serve the stored asset, got {status} with {} bytes",
                served.len()
            );
        }

        published.push((case, asset_domain));
    }

    // One asset domain per POOL: no two pools publish their assets under the
    // same distribution.
    for (left_index, (left_case, left)) in published.iter().enumerate() {
        for (right_case, right) in &published[left_index + 1..] {
            assert_ne!(
                left, right,
                "cases {left_case:?} and {right_case:?} are different pools, so their asset \
                 domains differ, got {left:?} for both"
            );
        }
    }
}

#[tokio::test]
async fn a_locator_names_the_emulator_endpoint_the_request_reached_or_the_pools_distribution() {
    let router = router();
    let user_pool_id = pool(&router, "asset-endpoint-pool").await;
    let asset_domain = hosted_domain_distribution(&router, &user_pool_id, "asset-endpoint").await;

    // The rows differ along the endpoint the request is addressed to: a host AWS
    // publishes this service at, which is no endpoint of this emulator and is
    // answered the pool's asset domain, and a bare address and port — the shape
    // this emulator's own listener carries — which is answered that address, so
    // the browser that fetches the asset reaches the process that serves it.
    for (case, endpoint, expected) in [
        ("the service endpoint", ENDPOINT, asset_domain.as_str()),
        ("an address and port", OTHER_ENDPOINT, OTHER_ENDPOINT),
    ] {
        for operation in ["SetUICustomization", "GetUICustomization"] {
            let body = if operation == "SetUICustomization" {
                set_request(&user_pool_id, None, Some(".a { color: red; }"), Some(b"logo"))
            } else {
                json!({ "UserPoolId": user_pool_id })
            };
            let (status, payload) = call_on(&router, endpoint, operation, &body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {operation} must succeed, got {status} with {payload}"
            );
            let rendered = &payload["UICustomization"];
            let version = rendered["CSSVersion"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: {operation} reports the CSS version"))
                .to_string();
            for member in ["ImageUrl", "CSSUrl"] {
                let url = rendered[member].as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: {operation} publishes {member}, got {rendered}")
                });
                assert_eq!(
                    authority(case, url),
                    expected,
                    "case {case:?}: {operation} must publish {member} at {expected}, got {url}"
                );
                // The locator leads back to something that serves the asset,
                // whichever of the two authorities it names. A templated style
                // sheet locator is followed with the version in force
                // substituted, as a client follows it.
                let followed = url.replace(VERSION_PLACEHOLDER, &version);
                let (status, served) = fetch(&router, case, &followed).await;
                assert_eq!(
                    (status, served.is_empty()),
                    (200, false),
                    "case {case:?}: {operation}'s {member} must serve the stored asset, got \
                     {status} with {} bytes",
                    served.len()
                );
            }
        }
    }
}

#[tokio::test]
async fn a_rewritten_asset_keeps_the_pools_asset_domain() {
    let router = router();
    let user_pool_id = pool(&router, "asset-rewrite-pool").await;
    let app_client = client(&router, &user_pool_id, "asset-rewrite-client").await;
    let asset_domain = hosted_domain_distribution(&router, &user_pool_id, "asset-rewrite").await;

    // One row of the rewrite: what the write carries at the same level.
    struct Rewrite {
        case: &'static str,
        css: Option<&'static str>,
        logo: Option<&'static [u8]>,
    }

    // The rows differ along the asset each successive write of the same level
    // stores: a new style sheet, a new logo, and a write that carries one and so
    // keeps the other.
    let rows = [
        Rewrite {
            case: "the first assets",
            css: Some(".first {}"),
            logo: Some(b"first logo"),
        },
        Rewrite {
            case: "a rewritten style sheet",
            css: Some(".second {}"),
            logo: None,
        },
        Rewrite {
            case: "a rewritten logo",
            css: None,
            logo: Some(b"second logo"),
        },
    ];

    let mut versions: Vec<String> = Vec::new();
    for Rewrite { case, css, logo } in rows {
        let written = ok(
            &router,
            "SetUICustomization",
            &set_request(&user_pool_id, Some(&app_client), css, logo),
        )
        .await;
        let written = &written["UICustomization"];
        for member in ["ImageUrl", "CSSUrl"] {
            let url = written[member]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: {member} is published, got {written}"));
            assert_eq!(
                authority(case, url),
                asset_domain,
                "case {case:?}: a rewrite keeps the pool's asset domain, got {url}"
            );
        }
        versions.push(
            written["CSSVersion"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a stored style sheet reports a version"))
                .to_string(),
        );
    }

    // The asset domain is the pool's, so it outlives the versions the writes
    // minted: the version segment of the locator is what a rewrite moves.
    let read = ok(
        &router,
        "GetUICustomization",
        &json!({ "UserPoolId": user_pool_id, "ClientId": app_client }),
    )
    .await;
    let url = read["UICustomization"]["CSSUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("the read publishes the document in force, got {read}"));
    let last = versions.last().expect("a version per write");
    assert_eq!(
        (authority("the read-back", url), path("the read-back", url)),
        (
            asset_domain.clone(),
            format!("/{user_pool_id}/{app_client}/{last}/assets/CSS/custom-css.css"),
        ),
        "the read must publish the document in force under the pool's asset domain, got {url}"
    );
}
