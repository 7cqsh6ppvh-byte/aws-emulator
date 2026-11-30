// SPDX-License-Identifier: CC0-1.0

//! A DEPLOYED distribution over an API GATEWAY REST STAGE, reached the way a viewer reaches
//! one: by DIALLING the address its published `DomainName` names, on a real socket, carrying no
//! credential of any kind — across the two services on one engine.
//!
//! RULE: a distribution a create accepted and the clock has deployed publishes, as its
//! `DomainName`, an address this emulator ACCEPTS A CONNECTION on and answers viewer HTTP
//! requests at, served by the cache behaviour its configuration names and by the origin that
//! behaviour targets — whatever kind of endpoint that origin is, and however the origin admits
//! the request. `Distribution$DomainName` is "the domain name that corresponds to the
//! distribution … such as `d111111abcdef8.cloudfront.net`", and the only thing a viewer does
//! with it is open a connection to it and send HTTP, so a published value nothing listens on
//! leaves every edge decision — the cache key, the miss and the hit, the origin's own answer —
//! unobservable to the one client that was handed it, and leaves that client with a transport
//! error in place of any HTTP condition it could classify.
//!
//! Two suites drive that rule, and only a cross-service suite can state either: the published
//! address, the cache behaviour and the origin fetch are CloudFront's records, while the thing
//! that answers the origin fetch is API Gateway's deployed stage.
//!
//! * the dialled address answers EVERY viewer request, out of a cache keyed on exactly the
//!   query string the behaviour's cache policy names: the rows differ along what that
//!   generalises over — a repeat of one request, another value for the named parameter, a
//!   parameter the policy names nowhere added beside it, how many parameters the request
//!   carries and the position the named one was sent in — and each row opens a connection of
//!   its OWN to the published address, so every row states that the address is dialable as well
//!   as what it answered;
//! * the origin admits the request only when the key it requires reaches it, and what carries
//!   that key is the origin's own `CustomHeaders` entry: the same object through a distribution
//!   that injects none is answered the origin's own refusal, and a direct request at the stage
//!   is admitted only when it carries the key itself.
//!
//! The origin is a stage whose one method requires an API key a usage plan associates with it
//! and whose `MOCK` integration REFLECTS the query string that reached it, so what a row reads
//! off the answer is what the origin was really asked for.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::cloudfront_apigateway_origin_edge::{
    apigw, cloudfront, dispatch, emulator_with_engine, member, wait_until_deployed, API_VERSION,
    REGION, STAGE,
};
use super::cloudfront_dialled_edge_address_over_a_private_s3_origin::dial;
use super::cloudfront_oac_s3_origin_edge::{edge_listener_authority, is_published_edge_address};

/// The resource path the origin's one method serves.
const OBJECT_PATH: &str = "count";

/// The query-string parameter the behaviour's cache policy KEYS on, and one it names nowhere.
const KEYED: &str = "v";
const UNKEYED: &str = "nonce";

/// `X-Cache` for an answer the origin produced for this request, and for one the edge cache
/// held.
const MISS: &str = "Miss from cloudfront";
const HIT: &str = "Hit from cloudfront";

/// Every TTL of the behaviour's cache policy, in seconds: long enough that a second request of
/// a row is inside the window on any host, so what a row reads off `X-Cache` is the cache key
/// rather than the clock.
const CACHE_TTL: u64 = 3_600;

/// The header an API Gateway stage reads an API key from, which is `ApiKeySourceType`'s
/// `HEADER` — the source a rest api carries unless it names another.
const API_KEY_HEADER: &str = "x-api-key";

/// `UsagePlanKey$keyType` for an API key, the one type a plan associates.
const API_KEY_TYPE: &str = "API_KEY";

/// What the reflecting integration states it ran, which is how a case tells the origin's own
/// answer from one the edge produced by itself.
const SERVED_MARKER: &str = "the stage ran";

/// The message API Gateway refuses a request its api key gate does not admit with.
const FORBIDDEN: &str = "Forbidden";

/// An API key value of the 40 characters AWS mints one with; `n` keeps two keys of one run
/// apart, a value being unique per account.
fn api_key_value(n: u8) -> String {
    format!("{}{n:02}", "k".repeat(38))
}

/// The `name` member of a served JSON document, or the empty string when the body is not that
/// document.
fn served_member(body: &str, name: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}

/// The origin every distribution below fronts: a deployed REST api stage whose one method is
/// gated on an API key, and the key value a usage plan over that stage associates.
struct GatedOrigin {
    api: String,
    key: String,
}

impl GatedOrigin {
    /// The host the stage is reached at, which is also the origin's `DomainName`.
    fn host(&self) -> String {
        format!("{}.execute-api.{REGION}.amazonaws.com", self.api)
    }
}

/// Stand the origin up: a `GET /{OBJECT_PATH}` method requiring an API key, behind a `MOCK`
/// integration whose response template reflects the METHOD REQUEST's own query string, deployed
/// to [`STAGE`], with an enabled key a usage plan associates with that api stage.
async fn gated_api(router: &MultiServiceRouter, case: &str) -> GatedOrigin {
    let created = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({
            "name": "cloudfront-api-origin-gate",
            "endpointConfiguration": { "types": ["REGIONAL"] },
        })),
        201,
    )
    .await;
    let api = member(case, &created, "id");
    let root = member(case, &created, "rootResourceId");
    let resource = apigw(
        router,
        "CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": OBJECT_PATH })),
        201,
    )
    .await;
    let resource = member(case, &resource, "id");
    let method = format!("/restapis/{api}/resources/{resource}/methods/GET");
    apigw(
        router,
        "PutMethod",
        "PUT",
        &method,
        Some(json!({ "authorizationType": "NONE", "apiKeyRequired": true })),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegration",
        "PUT",
        &format!("{method}/integration"),
        Some(json!({
            "type": "MOCK",
            "requestTemplates": { "application/json": r#"{"statusCode":200}"# },
        })),
        201,
    )
    .await;
    apigw(
        router,
        "PutMethodResponse",
        "PUT",
        &format!("{method}/responses/200"),
        Some(json!({})),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegrationResponse",
        "PUT",
        &format!("{method}/integration/responses/200"),
        Some(json!({
            "statusCode": "200",
            "responseTemplates": {
                "application/json": format!(
                    r#"{{"served":"{SERVED_MARKER}","query":"$input.params('{KEYED}')"}}"#
                ),
            },
        })),
        201,
    )
    .await;
    apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;

    let key = api_key_value(1);
    let created_key = apigw(
        router,
        "CreateApiKey",
        "POST",
        "/apikeys",
        Some(json!({ "name": "cloudfront-origin-key", "value": key, "enabled": true })),
        201,
    )
    .await;
    let key_id = member(case, &created_key, "id");
    let plan = apigw(
        router,
        "CreateUsagePlan",
        "POST",
        "/usageplans",
        Some(json!({
            "name": "cloudfront-origin-plan",
            "apiStages": [{ "apiId": api, "stage": STAGE }],
        })),
        201,
    )
    .await;
    let plan = member(case, &plan, "id");
    apigw(
        router,
        "CreateUsagePlanKey",
        "POST",
        &format!("/usageplans/{plan}/keys"),
        Some(json!({ "keyId": key_id, "keyType": API_KEY_TYPE })),
        201,
    )
    .await;
    GatedOrigin {
        api,
        key,
    }
}

/// Create the cache policy the behaviour names: the key holds [`KEYED`] alone, no header and no
/// cookie, with every TTL at [`CACHE_TTL`] — the members
/// `smithy_query(query="shape",shape="CachePolicyConfig")` declares, in its order.
async fn cache_policy(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let body = format!(
        "<CachePolicyConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <Name>{name}</Name><DefaultTTL>{CACHE_TTL}</DefaultTTL><MaxTTL>{CACHE_TTL}</MaxTTL>\
         <MinTTL>{CACHE_TTL}</MinTTL>\
         <ParametersInCacheKeyAndForwardedToOrigin>\
         <EnableAcceptEncodingGzip>false</EnableAcceptEncodingGzip>\
         <HeadersConfig><HeaderBehavior>none</HeaderBehavior></HeadersConfig>\
         <CookiesConfig><CookieBehavior>none</CookieBehavior></CookiesConfig>\
         <QueryStringsConfig><QueryStringBehavior>whitelist</QueryStringBehavior>\
         <QueryStrings><Quantity>1</Quantity><Items><Name>{KEYED}</Name></Items></QueryStrings>\
         </QueryStringsConfig>\
         </ParametersInCacheKeyAndForwardedToOrigin>\
         </CachePolicyConfig>"
    );
    let created = cloudfront(
        router,
        "POST",
        &format!("/{API_VERSION}/cache-policy"),
        Bytes::from(body),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: CreateCachePolicy({name:?}) must be accepted with 201, got {} with {:?}",
        created.status,
        created.text()
    );
    let id = created.element("Id");
    assert!(
        !id.is_empty(),
        "case {case:?}: the created cache policy reports no Id: {:?}",
        created.text()
    );
    id
}

/// Where a viewer reaches one distribution: the name it publishes, which is also the host a
/// viewer states, and its id.
struct Edge {
    id: String,
    domain: String,
}

/// Create a distribution over `origin`'s stage as a custom origin and wait until CloudFront
/// reports it `Deployed`, answering where a viewer reaches it.
///
/// `injected_key` is the API key the origin's own `CustomHeaders` entry carries, if any: an
/// origin custom header is what a client fronting a key-gated stage sends the key in, the viewer
/// carrying none.
///
/// The published name is held to being an address this emulator answers on, and to being the
/// RECORD's own — `GetDistribution` reports the same one, and it is the authority of the
/// listener the create opened for this distribution.
async fn deployed_distribution(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    caller_reference: &str,
    origin: &GatedOrigin,
    cache_policy_id: &str,
    injected_key: Option<&str>,
) -> Edge {
    let custom_headers = match injected_key {
        Some(key) => format!(
            "<CustomHeaders><Quantity>1</Quantity><Items><OriginCustomHeader>\
             <HeaderName>{API_KEY_HEADER}</HeaderName><HeaderValue>{key}</HeaderValue>\
             </OriginCustomHeader></Items></CustomHeaders>"
        ),
        None => "<CustomHeaders><Quantity>0</Quantity></CustomHeaders>".to_string(),
    };
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>api-origin</Id><DomainName>{host}</DomainName><OriginPath>/{STAGE}</OriginPath>\
         {custom_headers}\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>api-origin</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <AllowedMethods><Quantity>2</Quantity>\
         <Items><Method>GET</Method><Method>HEAD</Method></Items></AllowedMethods>\
         <CachePolicyId>{cache_policy_id}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>an api gateway stage behind an api key, fronted by cloudfront</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        host = origin.host(),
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
        "case {case:?}: CreateDistribution must be accepted with 201, got {} with {:?}",
        created.status,
        created.text()
    );
    let id = created.element("Id");
    let domain = created.element("DomainName");
    assert!(
        is_published_edge_address(&domain),
        "case {case:?}: expected a published DomainName this emulator answers on (a host \
         carrying the port it answers on), got {domain:?}"
    );
    let read = cloudfront(
        router,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}"),
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.element("DomainName"),
        domain,
        "case {case:?}: expected the record's own name to be the one the create published \
         ({domain:?}), got {:?}",
        read.element("DomainName")
    );
    assert_eq!(
        edge_listener_authority(engine, &id).as_deref(),
        Some(domain.as_str()),
        "case {case:?}: expected the published name to be the address of the listener opened \
         for this distribution, got {:?}",
        edge_listener_authority(engine, &id)
    );
    // The configuration has to have reached the edge locations before a viewer is served: the
    // wait is on the CONDITION the record reports, never on the clock.
    wait_until_deployed(router, case, &id).await;
    Edge {
        id,
        domain,
    }
}

/// One direct request at the stage, carrying `key` in the header the api reads a key from when
/// the case presents one — the control leg, which goes nowhere near the distribution.
async fn at_the_stage(
    router: &MultiServiceRouter,
    origin: &GatedOrigin,
    path_and_query: &str,
    key: Option<&str>,
) -> (u16, String) {
    let host = origin.host();
    let headers: Vec<(&str, &str)> = key
        .map(|value| vec![(API_KEY_HEADER, value)])
        .unwrap_or_default();
    let answered = dispatch(
        router,
        "GET",
        &host,
        &format!("https://{host}/{STAGE}{path_and_query}"),
        &headers,
        Bytes::new(),
    )
    .await;
    (answered.status, answered.text())
}

// ---------------------------------------------------------------------------
// What the dialled address answers
// ---------------------------------------------------------------------------

/// One row of the viewer table: the request a viewer dials the published address with, the
/// `X-Cache` the edge must report for it, and the value of the keyed query string the answer it
/// draws was produced for.
struct ViewerRow {
    case: &'static str,
    /// What the viewer asks for, under the distribution's root.
    request: String,
    /// What the edge must report in `X-Cache` for this answer.
    x_cache: &'static str,
    /// The keyed query string's value the ORIGIN was asked for, which is what the object this
    /// row is served carries.
    keyed: &'static str,
}

#[tokio::test]
async fn the_published_address_of_a_deployed_api_gateway_origin_answers_each_viewer() {
    let case = "an api gateway stage as the origin";
    let (router, engine) = emulator_with_engine();
    let origin = gated_api(&router, case).await;
    let policy = cache_policy(&router, case, "api-origin-keyed-on-the-query-string").await;
    let edge = deployed_distribution(
        &router,
        &engine,
        case,
        "ref-api-origin-dialled-address",
        &origin,
        &policy,
        Some(&origin.key),
    )
    .await;

    // The rows differ along what the cache key generalises over: a repeat of one request,
    // another value for the parameter the policy names, a parameter it names nowhere added
    // beside it, how many parameters travel and which position the named one is in. Each row
    // opens a connection of its own to the published address, so each states that the address
    // accepts a connection as well as what it answered.
    let rows: Vec<ViewerRow> = vec![
        ViewerRow {
            case: "the first request for a value of the keyed parameter",
            request: format!("/{OBJECT_PATH}?{KEYED}=alpha"),
            x_cache: MISS,
            keyed: "alpha",
        },
        ViewerRow {
            case: "the same request again",
            request: format!("/{OBJECT_PATH}?{KEYED}=alpha"),
            x_cache: HIT,
            keyed: "alpha",
        },
        ViewerRow {
            case: "a parameter the policy names nowhere, beside the keyed one",
            request: format!("/{OBJECT_PATH}?{KEYED}=alpha&{UNKEYED}=1"),
            x_cache: HIT,
            keyed: "alpha",
        },
        ViewerRow {
            case: "another value of the keyed parameter",
            request: format!("/{OBJECT_PATH}?{KEYED}=beta"),
            x_cache: MISS,
            keyed: "beta",
        },
        ViewerRow {
            case: "the same request again under the other value",
            request: format!("/{OBJECT_PATH}?{KEYED}=beta"),
            x_cache: HIT,
            keyed: "beta",
        },
        ViewerRow {
            case: "the keyed parameter sent after an unkeyed one",
            request: format!("/{OBJECT_PATH}?{UNKEYED}=2&{KEYED}=gamma"),
            x_cache: MISS,
            keyed: "gamma",
        },
        ViewerRow {
            case: "the same pair sent the other way round",
            request: format!("/{OBJECT_PATH}?{KEYED}=gamma&{UNKEYED}=2"),
            x_cache: HIT,
            keyed: "gamma",
        },
    ];

    for row in &rows {
        let case = row.case;
        let served = dial(case, &edge.domain, &edge.domain, &row.request).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected the published address {:?} to serve the origin's answer \
             with 200, got {} with {:?}",
            edge.domain, served.status, served.raw
        );
        assert_eq!(
            served.header("x-cache"),
            row.x_cache,
            "case {case:?}: expected X-Cache {:?}, got {:?}",
            row.x_cache,
            served.header("x-cache")
        );
        assert_eq!(
            served_member(&served.body, "served"),
            SERVED_MARKER,
            "case {case:?}: expected the origin's own reflected document, got {:?}",
            served.body
        );
        assert_eq!(
            served_member(&served.body, "query"),
            row.keyed,
            "case {case:?}: expected the object the origin produced for {:?}, got {:?}",
            row.keyed,
            served.body
        );
    }

    // The distribution that served all of this is the one the create minted: the published name
    // is its own, and the record still reports it.
    let read = cloudfront(
        &router,
        "GET",
        &format!("/{API_VERSION}/distribution/{}", edge.id),
        Bytes::new(),
    )
    .await;
    assert_eq!(
        read.element("Status"),
        "Deployed",
        "case {case:?}: expected the distribution that served the viewers to still read \
         Deployed, got {:?}",
        read.element("Status")
    );
}

// ---------------------------------------------------------------------------
// What admits the origin request
// ---------------------------------------------------------------------------

/// One row of the origin-admission table: whether the distribution injects the key the origin
/// requires, and the status a viewer at its published address is answered.
struct AdmissionRow {
    case: &'static str,
    reference: &'static str,
    /// Whether the origin's own `CustomHeaders` carries the API key the stage requires.
    injects_the_key: bool,
    status: u16,
    /// Whether the answer has to carry the origin's own reflected document.
    from_origin: bool,
}

#[tokio::test]
async fn the_origin_is_admitted_by_the_key_its_custom_header_carries() {
    let setup = "the key-gated api gateway stage";
    let (router, engine) = emulator_with_engine();
    let origin = gated_api(&router, setup).await;
    let policy = cache_policy(&router, setup, "api-origin-admission-policy").await;

    // The controls, direct at the stage and nowhere near the distribution: the gate is the key,
    // so the same request is refused without one and admitted with it.
    let unkeyed = at_the_stage(&router, &origin, &format!("/{OBJECT_PATH}?{KEYED}=direct"), None)
        .await;
    assert_eq!(
        unkeyed.0, 403,
        "case the direct request carrying no key: expected the stage's own 403, got {} with {:?}",
        unkeyed.0, unkeyed.1
    );
    assert_eq!(
        served_member(&unkeyed.1, "message"),
        FORBIDDEN,
        "case the direct request carrying no key: expected the stage's {FORBIDDEN:?} envelope, \
         got {:?}",
        unkeyed.1
    );
    let keyed = at_the_stage(
        &router,
        &origin,
        &format!("/{OBJECT_PATH}?{KEYED}=direct"),
        Some(&origin.key),
    )
    .await;
    assert_eq!(
        keyed.0, 200,
        "case the direct request carrying the key: expected the stage to serve it, got {} with \
         {:?}",
        keyed.0, keyed.1
    );
    assert_eq!(
        served_member(&keyed.1, "served"),
        SERVED_MARKER,
        "case the direct request carrying the key: expected the stage's own document, got {:?}",
        keyed.1
    );

    // The rows differ along the one thing that decides it at the edge: whether the origin's own
    // custom header carries that key. Each row's distribution publishes an address of its own,
    // and each of those addresses is dialled.
    let rows: &[AdmissionRow] = &[
        AdmissionRow {
            case: "the key injected as an origin custom header",
            reference: "ref-api-origin-injects-the-key",
            injects_the_key: true,
            status: 200,
            from_origin: true,
        },
        AdmissionRow {
            case: "no key injected at all",
            reference: "ref-api-origin-injects-nothing",
            injects_the_key: false,
            status: 403,
            from_origin: false,
        },
    ];

    for row in rows {
        let case = row.case;
        let edge = deployed_distribution(
            &router,
            &engine,
            case,
            row.reference,
            &origin,
            &policy,
            row.injects_the_key.then_some(origin.key.as_str()),
        )
        .await;
        let served = dial(
            case,
            &edge.domain,
            &edge.domain,
            &format!("/{OBJECT_PATH}?{KEYED}=edge"),
        )
        .await;
        assert_eq!(
            served.status, row.status,
            "case {case:?}: expected the published address {:?} to answer {}, got {} with {:?}",
            edge.domain, row.status, served.status, served.raw
        );
        let document = served_member(&served.body, "served");
        if row.from_origin {
            assert_eq!(
                document, SERVED_MARKER,
                "case {case:?}: expected the origin's own reflected document, got {:?}",
                served.body
            );
        } else {
            assert_ne!(
                document, SERVED_MARKER,
                "case {case:?}: expected none of the origin's served document in an answer its \
                 gate refused, got {:?}",
                served.body
            );
        }
    }
}
