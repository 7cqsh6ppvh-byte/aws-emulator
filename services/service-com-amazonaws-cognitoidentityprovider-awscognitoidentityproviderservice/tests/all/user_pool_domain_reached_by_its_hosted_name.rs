// SPDX-License-Identifier: CC0-1.0

//! The NAMES a report of a user pool domain resolves, driven through the router
//! exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test: a read of a user pool domain resolves a name the domain
//! is REACHED under, and reports the stored record under the name it was created
//! with. An Amazon Cognito PREFIX domain is reached under two names — the prefix
//! itself and the fully-qualified name that prefix yields, since "a prefix value
//! of myprefix for a user pool in the us-east-1 Region results in a domain of
//! myprefix.auth.us-east-1.amazoncognito.com"
//! (`CreateUserPoolDomain.Domain` in this service's model) — and both name the
//! one configuration, so the two reads answer the identical description, whose
//! `Domain` is "the prefix alone" either way
//! (`DomainDescriptionType.Domain`). A CUSTOM domain's stored name already IS
//! its fully-qualified name, so it is reached under that one name and under no
//! Amazon Cognito host built from it. A name that is neither is reported as the
//! 200 with an empty `DomainDescription` this reporting operation answers for a
//! domain no pool holds.
//!
//! Each table row names the case it asserts and every assertion reports the
//! value it actually saw.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// A request's SigV4 credential scope is what routes it to this service, and the
/// Region in that scope is the Region the pools these cases create live in. The
/// signature is never checked here: the suite turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The Region that scope names, which is the Region a created pool is in and so
/// the Region its Amazon Cognito hosted name carries.
const REGION: &str = "us-east-1";

/// An ACM certificate ARN, which is what makes a create request a CUSTOM domain
/// (`CreateUserPoolDomain.CustomDomainConfig`).
const CERTIFICATE: &str =
    "arn:aws:acm:us-east-1:000000000000:certificate/11111111-2222-3333-4444-555555555555";

/// The fully-qualified name the Amazon Cognito prefix domain `prefix` of a pool
/// in `region` is reached under, as `CreateUserPoolDomain.Domain` states it.
fn hosted_name(prefix: &str, region: &str) -> String {
    format!("{prefix}.auth.{region}.amazoncognito.com")
}

/// One emulator with just this service mounted.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(engine));
    router.set_request_authentication(false);
    router
}

/// Call `operation` with `body` and return its status and JSON response body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "cognito-idp.us-east-1.amazonaws.com")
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

/// Call `operation`, requiring the 200 it answers, and return its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// Create a pool named `name` and return its minted `UserPoolId`.
async fn pool(router: &MultiServiceRouter, name: &str) -> String {
    let created = ok(router, "CreateUserPool", &json!({ "PoolName": name })).await;
    created["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string()
}

/// `DescribeUserPoolDomain(Domain=name)`, requiring the 200 this reporting
/// operation always answers, and returning the `DomainDescription` it bound.
async fn describe(router: &MultiServiceRouter, name: &str) -> Value {
    ok(
        router,
        "DescribeUserPoolDomain",
        &json!({ "Domain": name }),
    )
    .await["DomainDescription"]
        .clone()
}

/// One row of the table. The rows differ along what the rule generalises over:
/// the length of the created name (one character, a typical prefix, and the
/// longest prefix whose hosted name still fits `DomainType`'s modelled length of
/// 63), the characters it is built from (letters, digits, hyphens), the KIND of
/// domain it is, and — for a prefix domain — the `ManagedLoginVersion` it was
/// created with.
struct ReachCase {
    case: &'static str,
    /// The name the create asks for, which is the name the record is stored and
    /// reported under.
    created: String,
    /// The `CustomDomainConfig` the create carries; `None` asks for an Amazon
    /// Cognito prefix domain.
    custom_domain_config: Option<Value>,
    /// The branding version the create asks for, or `None` to leave it unset.
    managed_login_version: Option<i64>,
    /// The names that must resolve to this record, beside the created one.
    also_reached_as: Vec<String>,
    /// The names that must resolve to NO record.
    not_reached_as: Vec<String>,
}

/// The table.
///
/// The longest prefix row is `30` characters: the hosted name adds
/// `.auth.us-east-1.amazoncognito.com`, and `DomainType`'s modelled length
/// maximum is 63 characters
/// (`smithy_query(query="shape",shape="DomainType")`), which is the longest name
/// a request may carry at all.
fn reach_cases() -> Vec<ReachCase> {
    let longest_prefix = format!("a{}z", "b".repeat(28));
    vec![
        ReachCase {
            case: "a prefix domain of letters",
            created: "dashboards".to_string(),
            custom_domain_config: None,
            managed_login_version: None,
            also_reached_as: vec![hosted_name("dashboards", REGION)],
            not_reached_as: vec![
                // The hosted name of ANOTHER Region names no domain of this
                // emulator: the name a prefix yields carries the Region the pool
                // is in.
                hosted_name("dashboards", "eu-west-1"),
                // A name under another host is not the one the prefix yields.
                "dashboards.auth.us-east-1.example.com".to_string(),
                // A label of the hosted name on its own is not the prefix.
                "auth".to_string(),
            ],
        },
        ReachCase {
            case: "a one-character prefix domain, the shortest name there is",
            created: "q".to_string(),
            custom_domain_config: None,
            managed_login_version: Some(1),
            also_reached_as: vec![hosted_name("q", REGION)],
            not_reached_as: vec![hosted_name("qq", REGION)],
        },
        ReachCase {
            case: "a prefix domain of digits and hyphens",
            created: "9-osc-dash-0".to_string(),
            custom_domain_config: None,
            managed_login_version: Some(1),
            also_reached_as: vec![hosted_name("9-osc-dash-0", REGION)],
            not_reached_as: vec![hosted_name("9-osc-dash", REGION)],
        },
        ReachCase {
            case: "the longest prefix whose hosted name stays inside the modelled length",
            created: longest_prefix.clone(),
            custom_domain_config: None,
            managed_login_version: None,
            also_reached_as: vec![hosted_name(&longest_prefix, REGION)],
            not_reached_as: Vec::new(),
        },
        ReachCase {
            case: "a custom domain, whose stored name already is its fully-qualified name",
            created: "auth.example.com".to_string(),
            custom_domain_config: Some(json!({ "CertificateArn": CERTIFICATE })),
            managed_login_version: None,
            also_reached_as: Vec::new(),
            not_reached_as: vec![
                // A custom domain is reached under its own name alone: no Amazon
                // Cognito host is built from it.
                hosted_name("auth.example.com", REGION),
                // Nor is one of its labels a name of its own.
                "auth".to_string(),
                "example.com".to_string(),
            ],
        },
    ]
}

/// RULE: a report of a user pool domain resolves every name the domain is
/// reached under — for an Amazon Cognito prefix domain, the prefix and the
/// fully-qualified name it yields in the pool's Region — and answers the
/// identical description, under the name the domain was created with. Every
/// other name resolves to the empty description.
#[tokio::test]
async fn a_domain_is_reported_under_every_name_it_is_reached_under() {
    let router = router();

    for (index, row) in reach_cases().into_iter().enumerate() {
        let case = row.case;
        let created_name = row.created.as_str();
        let user_pool_id = pool(&router, &format!("reach-{index}-pool")).await;

        // Before the create, no name resolves: the reporting operation answers
        // the 200 with no member bound.
        for name in std::iter::once(created_name.to_string())
            .chain(row.also_reached_as.iter().cloned())
            .chain(row.not_reached_as.iter().cloned())
        {
            let before = describe(&router, &name).await;
            assert_eq!(
                before,
                json!({}),
                "case {case:?}: {name:?} names no domain before the create, got {before}"
            );
        }

        let mut create = json!({ "UserPoolId": user_pool_id, "Domain": created_name });
        if let Some(configuration) = &row.custom_domain_config {
            create["CustomDomainConfig"] = configuration.clone();
        }
        if let Some(version) = row.managed_login_version {
            create["ManagedLoginVersion"] = json!(version);
        }
        ok(&router, "CreateUserPoolDomain", &create).await;

        // The record as the store holds it: reported under the name the create
        // asked for, naming the pool it was created against.
        let stored = describe(&router, created_name).await;
        assert_eq!(
            stored["Domain"],
            json!(created_name),
            "case {case:?}: the description reports the created name, got {stored}"
        );
        assert_eq!(
            stored["UserPoolId"],
            json!(user_pool_id),
            "case {case:?}: the description names the pool it was created against, got {stored}"
        );
        for member in ["AWSAccountId", "S3Bucket", "CloudFrontDistribution", "Version"] {
            assert!(
                stored[member].is_string(),
                "case {case:?}: the description reports {member}, got {stored}"
            );
        }
        assert_eq!(
            stored["ManagedLoginVersion"],
            json!(row.managed_login_version.unwrap_or(1)),
            "case {case:?}: the description reports the branding version in force, got {stored}"
        );

        // Every other name the domain is reached under answers the IDENTICAL
        // description — same record, same stored name — and a read changes
        // nothing a later read sees.
        for name in &row.also_reached_as {
            let reached = describe(&router, name).await;
            assert_eq!(
                reached, stored,
                "case {case:?}: {name:?} reaches the same domain, got {reached}"
            );
            let again = describe(&router, name).await;
            assert_eq!(
                again, stored,
                "case {case:?}: a second read of {name:?} answers the same, got {again}"
            );
        }

        // A name the domain is NOT reached under still names nothing.
        for name in &row.not_reached_as {
            let absent = describe(&router, name).await;
            assert_eq!(
                absent,
                json!({}),
                "case {case:?}: {name:?} names no domain, got {absent}"
            );
        }

        // Giving the domain up takes every name it answered to with it.
        ok(
            &router,
            "DeleteUserPoolDomain",
            &json!({ "UserPoolId": user_pool_id, "Domain": created_name }),
        )
        .await;
        for name in std::iter::once(created_name.to_string()).chain(row.also_reached_as.clone()) {
            let after = describe(&router, &name).await;
            assert_eq!(
                after,
                json!({}),
                "case {case:?}: {name:?} names no domain once it is deleted, got {after}"
            );
        }
    }
}

/// RULE: one name resolves at most one domain, so the hosted name of a pool's
/// prefix domain reports THAT pool's record and never another pool's, however
/// many pools hold a domain.
#[tokio::test]
async fn the_hosted_name_of_a_prefix_reports_the_pool_that_holds_it() {
    let router = router();
    let first_pool = pool(&router, "reach-first-pool").await;
    let second_pool = pool(&router, "reach-second-pool").await;

    for (user_pool_id, prefix) in [(&first_pool, "reach-first"), (&second_pool, "reach-second")] {
        ok(
            &router,
            "CreateUserPoolDomain",
            &json!({ "UserPoolId": user_pool_id, "Domain": prefix }),
        )
        .await;
    }

    for (user_pool_id, prefix) in [(&first_pool, "reach-first"), (&second_pool, "reach-second")] {
        let by_prefix = describe(&router, prefix).await;
        let by_hosted_name = describe(&router, &hosted_name(prefix, REGION)).await;
        assert_eq!(
            by_hosted_name, by_prefix,
            "prefix {prefix:?}: its hosted name reports the same record as the prefix, got \
             {by_hosted_name}"
        );
        assert_eq!(
            by_hosted_name["UserPoolId"],
            json!(user_pool_id),
            "prefix {prefix:?}: its hosted name reports the pool that holds it, got \
             {by_hosted_name}"
        );
    }
}
