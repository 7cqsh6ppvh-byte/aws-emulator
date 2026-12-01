// SPDX-License-Identifier: CC0-1.0

//! WHICH ENDPOINT a hosted UI asset locator leads back to, driven through the
//! router exactly as an SDK and a browser drive it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`, then an anonymous `GET` of the
//! published URL at the authority it carries).
//!
//! The rule under test: a URL this emulator publishes for a caller to FETCH
//! LATER — `UICustomizationType.ImageUrl` and the `CSSUrl` beside it — is rooted
//! at an endpoint this emulator answers on, so the browser that follows it
//! reaches the process that holds the bytes. That endpoint is the one the
//! request itself reached when the request reached one of this emulator's own
//! addresses; a caller that addressed a host AWS publishes this service at
//! reaches no endpoint of this emulator and is published the CloudFront
//! distribution that fronts the pool's hosted UI assets, which is the authority
//! AWS itself reports there.
//!
//! The rows differ along what the rule generalises over: the FORM of the
//! endpoint the request reached (loopback by address and by name, with and
//! without a port, an IPv6 literal), which member carries the locator, which
//! operation answered it, and the level the branding is stored at.
//!
//! Each assertion names the case it is about and reports the value it saw.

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
/// emulator: the caller that resolves AWS's own hostnames.
const AWS_ENDPOINT: &str = "cognito-idp.us-east-1.amazonaws.com";

/// The `ClientId` that names a pool's POOL-LEVEL branding: "Set the default
/// configuration for all clients with a ClientId of ALL"
/// (`smithy_query(query="doc",shape="SetUICustomization")`).
const ALL_CLIENTS: &str = "ALL";

/// The two members a rendered UI customization publishes a locator in.
const LOCATOR_MEMBERS: [&str; 2] = ["ImageUrl", "CSSUrl"];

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
/// `CloudFrontDistribution` a read of that domain reports — the authority a
/// caller that resolves AWS's own hostnames is published. Read over the wire, so
/// this suite names no value of its own.
async fn asset_domain(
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
        .unwrap_or_else(|| panic!("case {case:?}: a created domain reports its distribution, got {described}"))
        .to_string()
}

/// A `SetUICustomization` body; `ImageFile` is a blob, so it travels
/// base64-encoded.
fn set_request(user_pool_id: &str, client_id: Option<&str>, css: &str, image: &[u8]) -> Value {
    let mut body = Map::new();
    body.insert("UserPoolId".to_string(), json!(user_pool_id));
    if let Some(client_id) = client_id {
        body.insert("ClientId".to_string(), json!(client_id));
    }
    body.insert("CSS".to_string(), json!(css));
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

/// One row: the endpoint the branding call is addressed to, and whether the
/// locator it publishes must name that endpoint.
struct Row {
    case: &'static str,
    /// The `Host` the branding call carries.
    endpoint: &'static str,
    /// Whether that host is one of this emulator's own addresses, which is what
    /// decides the authority the locator carries.
    own_endpoint: bool,
    /// Whether the branding is stored at an app client rather than at the
    /// pool-level default.
    client_level: bool,
}

/// The table. The endpoint forms span the shapes this emulator's own listener is
/// addressed by — loopback by address with and without a port, loopback by the
/// name RFC 6761 reserves for it, an IPv6 literal — beside the host AWS
/// publishes this service at.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a loopback address and port",
            endpoint: "127.0.0.1:9297",
            own_endpoint: true,
            client_level: false,
        },
        Row {
            case: "a loopback address with no port",
            endpoint: "127.0.0.1",
            own_endpoint: true,
            client_level: true,
        },
        Row {
            case: "the loopback name and a port",
            endpoint: "localhost:14443",
            own_endpoint: true,
            client_level: true,
        },
        Row {
            case: "an IPv6 loopback literal and a port",
            endpoint: "[::1]:9297",
            own_endpoint: true,
            client_level: false,
        },
        Row {
            case: "a host AWS publishes this service at",
            endpoint: AWS_ENDPOINT,
            own_endpoint: false,
            client_level: false,
        },
    ]
}

/// Both locators of both answers name an endpoint that serves the asset, and the
/// browser handed one really gets the stored bytes from it.
#[tokio::test]
async fn a_published_asset_locator_leads_back_to_an_endpoint_that_serves_it() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let router = router();
        let user_pool_id = pool(&router, case, &format!("asset-endpoint-{index}")).await;
        let app_client = client(
            &router,
            case,
            &user_pool_id,
            &format!("asset-endpoint-client-{index}"),
        )
        .await;
        let distribution =
            asset_domain(&router, case, &user_pool_id, &format!("asset-endpoint-{index}")).await;
        let expected_authority = if row.own_endpoint {
            row.endpoint.to_string()
        } else {
            distribution.clone()
        };

        let level = if row.client_level {
            app_client.clone()
        } else {
            ALL_CLIENTS.to_string()
        };
        let css = format!(".case-{index} {{ color: #0088ff; }}");
        // A PNG signature, so the served bytes are a real image, then bytes of
        // this row's own.
        let logo: Vec<u8> = b"\x89PNG\r\n\x1a\n"
            .iter()
            .copied()
            .chain(format!("logo {index}").into_bytes())
            .collect();

        let written = ok_on(
            &router,
            case,
            row.endpoint,
            "SetUICustomization",
            &set_request(
                &user_pool_id,
                row.client_level.then_some(app_client.as_str()),
                &css,
                &logo,
            ),
        )
        .await;
        let read = ok_on(
            &router,
            case,
            row.endpoint,
            "GetUICustomization",
            &json!({ "UserPoolId": user_pool_id, "ClientId": level }),
        )
        .await;

        for (answered_by, rendered) in [
            ("SetUICustomization", &written["UICustomization"]),
            ("GetUICustomization", &read["UICustomization"]),
        ] {
            let version = rendered["CSSVersion"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {answered_by} reports the CSS version, got {rendered}")
                })
                .to_string();
            for member in LOCATOR_MEMBERS {
                let url = rendered[member].as_str().unwrap_or_else(|| {
                    panic!("case {case:?}: {answered_by} publishes {member}, got {rendered}")
                });
                assert_eq!(
                    authority(case, url),
                    expected_authority,
                    "case {case:?}: {answered_by} must publish {member} at \
                     {expected_authority:?}, got {url}"
                );
                let expected_bytes = if member == "CSSUrl" {
                    css.clone().into_bytes()
                } else {
                    logo.clone()
                };
                // A style sheet locator a WRITE publishes is a template: a
                // client follows it with the version in force substituted in.
                let followed = url.replace("{{css_version}}", &version);
                let (status, served) = fetch(&router, case, &followed).await;
                assert_eq!(
                    (status, served == expected_bytes),
                    (200, true),
                    "case {case:?}: {answered_by}'s {member} must serve the stored asset, got \
                     {status} with {} bytes",
                    served.len()
                );
            }
        }
    }
}

/// The authority follows the ENDPOINT, not the pool: one pool read at two
/// endpoints publishes the locator each caller can reach, and the path — the
/// pool, the level and the stored document's version — is the same in both.
#[tokio::test]
async fn one_pool_publishes_each_caller_the_endpoint_it_reached() {
    let case = "two endpoints, one pool";
    let router = router();
    let user_pool_id = pool(&router, case, "asset-endpoint-shared").await;
    let distribution = asset_domain(&router, case, &user_pool_id, "asset-endpoint-shared").await;
    let own_endpoint = "127.0.0.1:9297";

    ok_on(
        &router,
        case,
        AWS_ENDPOINT,
        "SetUICustomization",
        &set_request(&user_pool_id, None, ".shared { color: red; }", b"\x89PNG\r\n\x1a\nshared"),
    )
    .await;

    let mut paths: Vec<(String, String)> = Vec::new();
    for (endpoint, expected_authority) in [
        (AWS_ENDPOINT, distribution.as_str()),
        (own_endpoint, own_endpoint),
    ] {
        let read = ok_on(
            &router,
            case,
            endpoint,
            "GetUICustomization",
            &json!({ "UserPoolId": user_pool_id }),
        )
        .await;
        let rendered = &read["UICustomization"];
        let mut row: Vec<String> = Vec::new();
        for member in LOCATOR_MEMBERS {
            let url = rendered[member].as_str().unwrap_or_else(|| {
                panic!("case {case:?}: the read at {endpoint} publishes {member}, got {rendered}")
            });
            assert_eq!(
                authority(case, url),
                expected_authority,
                "case {case:?}: the read at {endpoint} must publish {member} at \
                 {expected_authority:?}, got {url}"
            );
            row.push(path(case, url));
        }
        paths.push((row[0].clone(), row[1].clone()));
    }

    assert_eq!(
        paths[0], paths[1],
        "case {case:?}: the endpoint decides the authority alone, so both callers are \
         published one path per asset, got {paths:?}"
    );
}
