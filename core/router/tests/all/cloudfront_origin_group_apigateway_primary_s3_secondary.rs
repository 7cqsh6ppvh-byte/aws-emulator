// SPDX-License-Identifier: CC0-1.0

//! ORIGIN GROUP FAILOVER across three services: a distribution whose behaviour targets a group
//! whose PRIMARY is an API Gateway REST stage and whose SECONDARY is an Amazon S3 bucket.
//!
//! RULE: a distribution a client created is brought to `Status` `Deployed` by the clock alone,
//! and from then on a viewer request to the address it published is served by the origin its
//! matched behaviour's `TargetOriginId` names — which may be an origin GROUP, "two origins (a
//! primary origin and a secondary origin to failover to) and a failover criteria that you
//! specify". The group's primary answers first, and only an answer carrying a status the
//! group's `FailoverCriteria$StatusCodes` names ("the status codes that, when returned from the
//! primary origin, will trigger CloudFront to failover to the second origin") re-drives the
//! IDENTICAL request to the secondary, whose own answer — bytes or refusal — is then what the
//! viewer receives. A status those criteria do not name, and a behaviour that targets a single
//! origin, are served exactly as the origin that was asked answered.
//!
//! Only a cross-service suite can state it: the lifecycle and the group are CloudFront's
//! records, the primary's status is produced by API Gateway's deployed stage (a `MOCK`
//! integration whose request template names the status it maps to), and the secondary's bytes
//! are Amazon S3's object — so what a row asserts is the answer one service produced reaching
//! the viewer through another. The cloudfront crate's own `edge_origin_group_failover` drives
//! the same rule with both members in one object store; here the primary is a different
//! service, and the primary's status is what the owner of the API changes.
//!
//! The rows span what the rule generalises over: the status the primary answers (one the
//! criteria name and one they do not, for two different criteria lists), whether the target is
//! a group or a single origin, whether the SECONDARY can serve the request at all, and — in the
//! second test — the same viewer request before and after the primary starts failing, which is
//! the sequence a client cutting traffic over performs.
//!
//! The harness is the siblings' own, reused rather than copied:
//! [`crate::cloudfront_apigateway_origin_edge`] owns the API Gateway and CloudFront
//! control-plane calls, the viewer dial and the deployment poll, and
//! [`crate::cloudfront_oac_s3_origin_edge`] owns the Amazon S3 setup calls and the host an
//! origin bucket is addressed at.

use std::sync::Arc;

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_apigateway_origin_edge::{
    apigw, authorization, cloudfront, dispatch, member, view, wait_until_deployed, Answer,
    API_VERSION, REGION, STAGE,
};
use crate::cloudfront_oac_s3_origin_edge::{
    create_bucket, origin_domain, put_bucket_policy, put_object, regional_endpoint,
};

/// The bucket the SECONDARY origin reads, which holds an object for every path a row asks for
/// but one.
const SECONDARY_BUCKET: &str = "router-origin-group-secondary";

/// The origin ids the configurations give the two origins, and the group over them.
const PRIMARY_ID: &str = "apigateway-primary";
const SECONDARY_ID: &str = "s3-secondary";
const GROUP_ID: &str = "failover-group";

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero, so every
/// viewer request below reaches an origin rather than another request's cached answer.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// A member of the document the PRIMARY renders, so a row can say the answer it received is the
/// API Gateway stage's own and not the object's bytes.
const PRIMARY_MARKER: &str = "api-gateway-primary";

/// A member Amazon S3's error document carries, so a row can say the answer it received is that
/// origin's own refusal.
const ORIGIN_ERROR_ENVELOPE: &str = "<Code>";

/// The gateway statuses `FailoverCriteria` is documented over ("CloudFront … failover … 500,
/// 502, 503, or 504"), as one criteria list.
const GATEWAY_STATUSES: [u16; 4] = [500, 502, 503, 504];

/// The client-error statuses a group may also fall back on
/// (`smithy_query(query="shape",shape="StatusCodeList")` bounds the list, not its values; AWS
/// documents 400, 403, 404, 414, 416, 500, 502, 503 and 504 as the ones that may be named), as
/// a second criteria list that names neither gateway status a row's primary answers.
const CLIENT_STATUSES: [u16; 2] = [403, 404];

/// One path a viewer asks for: the api resource whose `MOCK` answers `status`, and the object
/// the secondary bucket holds under the same name — or none, for the path whose fallback the
/// secondary cannot serve either.
struct Path {
    name: &'static str,
    status: u16,
    stored: bool,
}

/// The paths every row is driven over: the primary serves one, answers a gateway status for
/// another, answers a client status for a third, and answers a gateway status for a fourth the
/// SECONDARY holds nothing for.
const PATHS: [Path; 4] = [
    Path {
        name: "served",
        status: 200,
        stored: true,
    },
    Path {
        name: "gateway-error",
        status: 502,
        stored: true,
    },
    Path {
        name: "client-error",
        status: 404,
        stored: true,
    },
    Path {
        name: "orphan",
        status: 502,
        stored: false,
    },
];

/// The bytes the secondary holds for `name`: an answer no other origin here can produce.
fn secondary_body(name: &str) -> String {
    format!("the s3 secondary's own bytes for {name}")
}

/// CloudFront, API Gateway and Amazon S3 over ONE engine. Request authentication is off: a
/// setup call carries a credential scope (which is what routes it and names its Region) without
/// a computed signature, and a VIEWER carries no credential at all, as a client of a
/// distribution sends none.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudfront_cloudfront2020_05_31::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// One Amazon S3 call over the path-style regional endpoint.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: Bytes) -> Answer {
    let host = regional_endpoint();
    dispatch(
        router,
        method,
        &host,
        path,
        &[
            ("content-type", "application/xml"),
            ("authorization", &authorization("s3")),
        ],
        body,
    )
    .await
}

/// The bucket the secondary origin reads, published to every principal — the edge's fetch for
/// an origin carrying no origin access control is unsigned, so what admits it is the bucket's
/// own policy — holding one object per path the rows ask for except the orphan.
async fn staged_secondary(router: &MultiServiceRouter) {
    create_bucket(router, "setup", SECONDARY_BUCKET).await;
    let unblocked = s3(
        router,
        "PUT",
        &format!("/{SECONDARY_BUCKET}?publicAccessBlock"),
        Bytes::from_static(
            b"<PublicAccessBlockConfiguration>\
              <BlockPublicAcls>false</BlockPublicAcls>\
              <IgnorePublicAcls>false</IgnorePublicAcls>\
              <BlockPublicPolicy>false</BlockPublicPolicy>\
              <RestrictPublicBuckets>false</RestrictPublicBuckets>\
              </PublicAccessBlockConfiguration>",
        ),
    )
    .await;
    assert_eq!(
        unblocked.status,
        200,
        "setup: PutPublicAccessBlock on {SECONDARY_BUCKET} must succeed, got {} with {:?}",
        unblocked.status,
        unblocked.text()
    );
    put_bucket_policy(
        router,
        "setup",
        SECONDARY_BUCKET,
        &format!(
            "{{\"Version\":\"2012-10-17\",\"Statement\":[\
             {{\"Sid\":\"PublicRead\",\"Effect\":\"Allow\",\"Principal\":\"*\",\
             \"Action\":\"s3:GetObject\",\"Resource\":\"arn:aws:s3:::{SECONDARY_BUCKET}/*\"}}]}}"
        ),
    )
    .await;
    for path in PATHS.iter().filter(|path| path.stored) {
        put_object(
            router,
            "setup",
            SECONDARY_BUCKET,
            path.name,
            &secondary_body(path.name),
            &[("content-type", "text/plain")],
        )
        .await;
    }
}

/// A REST api with one `GET` method per [`PATHS`] entry, each a `MOCK` integration that answers
/// that entry's status, deployed to [`STAGE`]. Answers the api's id.
async fn deployed_primary_api(router: &MultiServiceRouter) -> String {
    let created = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(::serde_json::json!({ "name": "origin-group-primary" })),
        201,
    )
    .await;
    let api = member("CreateRestApi", &created, "id");
    let root = member("CreateRestApi", &created, "rootResourceId");
    for path in &PATHS {
        let resource = apigw(
            router,
            "CreateResource",
            "POST",
            &format!("/restapis/{api}/resources/{root}"),
            Some(::serde_json::json!({ "pathPart": path.name })),
            201,
        )
        .await;
        let resource = member("CreateResource", &resource, "id");
        apigw(
            router,
            "PutMethod",
            "PUT",
            &format!("/restapis/{api}/resources/{resource}/methods/GET"),
            Some(::serde_json::json!({ "authorizationType": "NONE" })),
            201,
        )
        .await;
        answering_status(router, &api, &resource, path.status).await;
    }
    apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(::serde_json::json!({ "stageName": STAGE })),
        201,
    )
    .await;
    api
}

/// Make the `GET` method of `resource` answer `status`: a `MOCK` integration whose request
/// template names that status (which is what the integration responses are selected against)
/// and the one method and integration response it maps to, whose template renders a document
/// carrying [`PRIMARY_MARKER`].
async fn answering_status(
    router: &MultiServiceRouter,
    api: &str,
    resource: &str,
    status: u16,
) {
    apigw(
        router,
        "PutIntegration",
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/GET/integration"),
        Some(::serde_json::json!({
            "type": "MOCK",
            "requestTemplates": { "application/json": format!("{{\"statusCode\":{status}}}") },
        })),
        201,
    )
    .await;
    apigw(
        router,
        "PutMethodResponse",
        "PUT",
        &format!("/restapis/{api}/resources/{resource}/methods/GET/responses/{status}"),
        Some(::serde_json::json!({})),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegrationResponse",
        "PUT",
        &format!(
            "/restapis/{api}/resources/{resource}/methods/GET/integration/responses/{status}"
        ),
        Some(::serde_json::json!({
            "statusCode": status.to_string(),
            "responseTemplates": {
                "application/json": format!("{{\"origin\":\"{PRIMARY_MARKER}\"}}"),
            },
        })),
        201,
    )
    .await;
}

/// The `OriginGroups` element: one group over the primary and the secondary, in that order,
/// falling back for the statuses `statuses` names — or the empty string for a configuration
/// that carries no group at all.
fn origin_groups(statuses: &[u16]) -> String {
    let codes: String = statuses
        .iter()
        .map(|status| format!("<StatusCode>{status}</StatusCode>"))
        .collect();
    let members: String = [PRIMARY_ID, SECONDARY_ID]
        .iter()
        .map(|id| format!("<OriginGroupMember><OriginId>{id}</OriginId></OriginGroupMember>"))
        .collect();
    format!(
        "<OriginGroups><Quantity>1</Quantity><Items><OriginGroup>\
         <Id>{GROUP_ID}</Id>\
         <FailoverCriteria><StatusCodes><Quantity>{}</Quantity><Items>{codes}</Items>\
         </StatusCodes></FailoverCriteria>\
         <Members><Quantity>2</Quantity><Items>{members}</Items></Members>\
         </OriginGroup></Items></OriginGroups>",
        statuses.len(),
    )
}

/// Create one distribution over the api stage and the bucket, wait for the clock to deploy it,
/// and answer the `DomainName` it published — the one address the viewers below are given.
///
/// `groups` is the `OriginGroups` element the row carries and `target` the behaviour's
/// `TargetOriginId`, so a row targets either the group or the primary origin alone.
async fn deployed_distribution(
    router: &MultiServiceRouter,
    case: &str,
    caller_reference: &str,
    api: &str,
    groups: &str,
    target: &str,
) -> String {
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>\
         <Origins><Quantity>2</Quantity><Items>\
         <Origin><Id>{PRIMARY_ID}</Id>\
         <DomainName>{api}.execute-api.{REGION}.amazonaws.com</DomainName>\
         <OriginPath>/{STAGE}</OriginPath>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy>\
         </CustomOriginConfig></Origin>\
         <Origin><Id>{SECONDARY_ID}</Id><DomainName>{}</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         </Origin>\
         </Items></Origins>\
         {groups}\
         <DefaultCacheBehavior><TargetOriginId>{target}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>{caller_reference}</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        origin_domain(SECONDARY_BUCKET),
    );
    let created = cloudfront(
        router,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        Bytes::from(body),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: CreateDistribution must succeed, got {} with {:?}",
        created.status,
        created.text()
    );
    let id = created.element("Id");
    let domain = created.element("DomainName");
    assert!(
        !id.is_empty() && !domain.is_empty(),
        "case {case:?}: expected the created distribution to report an Id and a DomainName, got \
         {:?}",
        created.text()
    );
    // The lifecycle half of the rule: the create answers `InProgress` and the CLOCK alone owes
    // the distribution `Deployed`, which is the state a viewer request is served in. A
    // distribution that never settles fails here rather than at the viewer.
    wait_until_deployed(router, case, &id).await;
    domain
}

/// One row of the failover table: the criteria the group names, the path the viewer asks for,
/// and which origin has to answer it.
struct Row {
    case: &'static str,
    /// The group's `StatusCodes`, or `None` for a behaviour that targets the PRIMARY origin
    /// alone and so has nothing to fall back to.
    criteria: Option<&'static [u16]>,
    path: &'static str,
    answered_by: By,
}

/// Which origin a row's answer has to come from.
#[derive(Debug, PartialEq, Eq)]
enum By {
    /// The API Gateway stage, with the status its `MOCK` answered.
    Primary,
    /// The Amazon S3 object, served `200` with its own bytes.
    Secondary,
    /// The Amazon S3 origin's own refusal of a key it does not hold, whichever status that
    /// origin gives it — read off a direct call rather than fixed here.
    SecondaryRefusal,
}

#[tokio::test]
async fn an_origin_group_fails_over_from_its_api_gateway_primary_to_its_s3_secondary() {
    let router = emulator();
    staged_secondary(&router).await;
    let api = deployed_primary_api(&router).await;

    // What the SECONDARY origin itself answers a read of the key it does not hold, read off a
    // CONTROL distribution over that origin alone — the same fetch the fallback makes — so the
    // row that falls back onto it is held against an answer this emulator produced rather than
    // against a status written here.
    let control = deployed_distribution(
        &router,
        "the secondary alone",
        "origin-group-secondary-control",
        &api,
        "",
        SECONDARY_ID,
    )
    .await;
    let direct = view(&router, "https", &control, "/orphan", &[]).await;
    assert!(
        (400..500).contains(&direct.status),
        "setup: the secondary must refuse a read of the key it does not hold, got {} with {:?}",
        direct.status,
        direct.text()
    );

    // Rows differ along what the rule generalises over: the criteria list, the status the
    // primary answered, whether that status is in the list, whether the target is a group at
    // all, and whether the secondary can serve the fallback.
    let rows: &[Row] = &[
        Row {
            case: "the primary serves the request, so no criteria are consulted",
            criteria: Some(&GATEWAY_STATUSES),
            path: "served",
            answered_by: By::Primary,
        },
        Row {
            case: "the primary's gateway status is one the criteria name",
            criteria: Some(&GATEWAY_STATUSES),
            path: "gateway-error",
            answered_by: By::Secondary,
        },
        Row {
            case: "the primary's client status is not one the gateway criteria name",
            criteria: Some(&GATEWAY_STATUSES),
            path: "client-error",
            answered_by: By::Primary,
        },
        Row {
            case: "the primary's client status is one the client criteria name",
            criteria: Some(&CLIENT_STATUSES),
            path: "client-error",
            answered_by: By::Secondary,
        },
        Row {
            case: "the primary's gateway status is not one the client criteria name",
            criteria: Some(&CLIENT_STATUSES),
            path: "gateway-error",
            answered_by: By::Primary,
        },
        Row {
            case: "a behaviour targeting the primary alone has nothing to fall back to",
            criteria: None,
            path: "gateway-error",
            answered_by: By::Primary,
        },
        Row {
            case: "the secondary's own refusal is what the fallback serves",
            criteria: Some(&GATEWAY_STATUSES),
            path: "orphan",
            answered_by: By::SecondaryRefusal,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (groups, target) = match row.criteria {
            Some(statuses) => (origin_groups(statuses), GROUP_ID),
            None => (String::new(), PRIMARY_ID),
        };
        let domain = deployed_distribution(
            &router,
            case,
            &format!("origin-group-failover-{index}"),
            &api,
            &groups,
            target,
        )
        .await;

        let answer = view(&router, "https", &domain, &format!("/{}", row.path), &[]).await;
        let served = answer.text();
        let primary_status = PATHS
            .iter()
            .find(|path| path.name == row.path)
            .map_or(0, |path| path.status);
        match row.answered_by {
            By::Primary => {
                assert_eq!(
                    answer.status, primary_status,
                    "case {case:?}: expected the primary's own HTTP {primary_status}, got {} \
                     with {served:?}",
                    answer.status
                );
                assert!(
                    served.contains(PRIMARY_MARKER),
                    "case {case:?}: expected the API Gateway primary's own document, got \
                     {served:?}"
                );
            }
            By::Secondary => {
                assert_eq!(
                    answer.status,
                    200,
                    "case {case:?}: expected the secondary's own HTTP 200, got {} with {served:?}",
                    answer.status
                );
                assert_eq!(
                    served,
                    secondary_body(row.path),
                    "case {case:?}: expected the S3 secondary's bytes {:?}, got {served:?}",
                    secondary_body(row.path)
                );
            }
            By::SecondaryRefusal => {
                assert_eq!(
                    answer.status, direct.status,
                    "case {case:?}: expected the status the secondary itself gives this read \
                     ({}), got {} with {served:?}",
                    direct.status, answer.status
                );
                assert!(
                    served.contains(ORIGIN_ERROR_ENVELOPE) && !served.contains(PRIMARY_MARKER),
                    "case {case:?}: expected the secondary origin's own refusal document, got \
                     {served:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_same_viewer_request_moves_to_the_secondary_once_the_primary_starts_failing() {
    let router = emulator();
    staged_secondary(&router).await;
    let api = deployed_primary_api(&router).await;
    let case = "the identical GET before and after the primary starts failing";
    let domain = deployed_distribution(
        &router,
        case,
        "origin-group-cutover",
        &api,
        &origin_groups(&GATEWAY_STATUSES),
        GROUP_ID,
    )
    .await;

    // The request that is repeated, unchanged, on both sides of the primary's reconfiguration.
    let path = "/served";
    let first = view(&router, "https", &domain, path, &[]).await;
    assert_eq!(
        first.status,
        200,
        "case {case:?}: expected the primary to serve the first GET, got {} with {:?}",
        first.status,
        first.text()
    );
    assert!(
        first.text().contains(PRIMARY_MARKER),
        "case {case:?}: expected the API Gateway primary's own document on the first GET, got \
         {:?}",
        first.text()
    );

    // The owner of the api makes the primary answer a status the group's criteria name, and
    // redeploys — "a Deployment resource is a snapshot of your REST API configuration", so the
    // stage serves the edit once it is deployed again.
    let resources = apigw(
        &router,
        "GetResources",
        "GET",
        &format!("/restapis/{api}/resources"),
        None,
        200,
    )
    .await;
    let resource = resources
        .get("item")
        .and_then(::serde_json::Value::as_array)
        .and_then(|items| {
            items.iter().find(|item| {
                item.get("path").and_then(::serde_json::Value::as_str) == Some(path)
            })
        })
        .map(|item| member("GetResources", item, "id"))
        .unwrap_or_else(|| panic!("case {case:?}: no resource for {path} in {resources}"));
    answering_status(&router, &api, &resource, GATEWAY_STATUSES[1]).await;
    apigw(
        &router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(::serde_json::json!({ "stageName": STAGE })),
        201,
    )
    .await;

    let second = view(&router, "https", &domain, path, &[]).await;
    assert_eq!(
        second.status,
        200,
        "case {case:?}: expected the S3 secondary to serve the repeated GET, got {} with {:?}",
        second.status,
        second.text()
    );
    assert_eq!(
        second.text(),
        secondary_body("served"),
        "case {case:?}: expected the S3 secondary's bytes {:?} on the repeated GET, got {:?}",
        secondary_body("served"),
        second.text()
    );
}
