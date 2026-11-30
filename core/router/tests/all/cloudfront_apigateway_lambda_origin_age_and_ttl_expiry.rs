// SPDX-License-Identifier: CC0-1.0

//! A DEPLOYED distribution over an API GATEWAY REST STAGE whose method is RUN by a Lambda
//! function, reached the way a viewer reaches one: by DIALLING the address its published
//! `DomainName` names, on a real socket, carrying no credential of any kind.
//!
//! RULE: a distribution the clock has deployed publishes, as its `DomainName`, an address this
//! emulator ACCEPTS A CONNECTION on and answers viewer HTTP requests at — the same value every
//! read of the record reports — and what it answers there is the matched cache behaviour's own
//! doing: a request whose cache key the behaviour's cache policy has no entry for is fetched
//! from the origin and reported `X-Cache: Miss from cloudfront` with no `Age` of this cache's
//! own, a request falling under an entry that is still within its TTL is answered from that
//! entry (`Hit from cloudfront`) with the bytes the origin produced and an `Age` of the whole
//! seconds that entry has been resident (RFC 9111 §4.2.3, §5.1), and an entry whose TTL has run
//! out is not served at all: the request goes to the origin again and is a miss once more.
//! `Distribution$DomainName` is "the domain name that corresponds to the distribution … such as
//! `d111111abcdef8.cloudfront.net`", and the only thing a viewer does with it is open a
//! connection to it and send HTTP, so a published value nothing listens on leaves every one of
//! those edge decisions unobservable to the client that was handed it.
//!
//! Only a cross-service suite can state that over this topology: the published address, the
//! cache behaviour, the cache and the origin fetch are CloudFront's records, the thing that
//! answers the origin fetch is API Gateway's deployed stage, and the answer that stage relays is
//! produced by a Lambda function that IDENTIFIES EVERY RUN of itself (its own
//! `aws_request_id`) — so a hit that silently re-fetched the origin, and a miss that never
//! reached it, both fail here.
//!
//! Two tests drive the rule, each over an estate of its own:
//!
//! * the dialled address answers every viewer request out of a cache keyed on exactly the query
//!   string the behaviour's cache policy names, and a hit carries an `Age` while a miss carries
//!   none. The rows differ along what that generalises over: a repeat of one request, another
//!   value for the named parameter, a parameter the policy names nowhere added beside it, the
//!   position the named one was sent in, and a request that carries the named parameter not at
//!   all;
//! * the `Age` a hit reports is the span the entry has been resident, and an entry past its TTL
//!   is fetched from the origin again under a NEW run of the function. The span the entry has
//!   been held and the moment it runs out are stated as PARAMETERS in the store the edge reads
//!   the entry from, so nothing here waits a span out and no case turns on how fast the host
//!   runs.
//!
//! What the sibling suites pin and this one does not repeat:
//! [`super::cloudfront_apigateway_origin_dialled_published_address`] pins the dialled address
//! over a `MOCK`-integration stage and the key its origin requires, and
//! [`super::cloudfront_lambda_url_origin_cache_key`] pins the cache key over a function URL
//! origin reached through the router. The wire harness is
//! [`super::cloudfront_apigateway_origin_edge`]'s, the viewer dial
//! [`super::cloudfront_dialled_edge_address_over_a_private_s3_origin`]'s, the published-address
//! reading [`super::cloudfront_oac_s3_origin_edge`]'s and the stack settle
//! [`super::cloudformation_firehose_stream_stabilisation`]'s — each reused rather than copied.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::ComAmazonawsCloudfrontCloudfront20200531State;
use smithy_server_runtime::MultiServiceRouter;

use super::cloudfront_apigateway_origin_edge::{
    apigw, authorization, cloudfront, dispatch, member, wait_until_deployed, Answer, API_VERSION,
    REGION, STAGE,
};
use super::cloudfront_dialled_edge_address_over_a_private_s3_origin::{dial, Served};
use super::cloudfront_oac_s3_origin_edge::{edge_listener_authority, is_published_edge_address};
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::form_encode;

/// The API version CloudFormation's awsQuery wire carries.
const CFN_VERSION: &str = "2010-05-15";

/// The `StackStatus` the staging waits for.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The resource path the origin's one method serves, under the stage.
const OBJECT_PATH: &str = "count";

/// The query-string parameter the behaviour's cache policy KEYS on, and one it names nowhere.
const KEYED: &str = "v";
const UNKEYED: &str = "nonce";

/// `X-Cache` for an answer the origin produced for this request, and for one the edge cache
/// held.
const MISS: &str = "Miss from cloudfront";
const HIT: &str = "Hit from cloudfront";

/// The response header a cache states the age of what it served in.
const AGE: &str = "age";

/// The marker every answer of the function's own carries, so an answer that carries it came from
/// the origin — or from the cache holding the origin's bytes — rather than from CloudFront.
const MARKER: &str = "APIGW-LAMBDA-ORIGIN-OK";

/// How long one invocation is given, as the function's own `Timeout`: well past what a run needs
/// on any host, because nothing here asserts how fast an interpreter gets through the handler.
const FUNCTION_TIMEOUT: u64 = 120;

/// The TTL a cache policy that HOLDS an answer publishes, in seconds: long enough that no entry
/// can run out while a test is driving it, so what decides a hit is the cache key rather than
/// the clock, and nothing waits for this span.
const HELD_TTL: u64 = 3_600;

/// How often to look while waiting for work a service owes — a function reaching `Active` — and
/// how many looks to take. The span is that service's own, so no fixed sleep names the instant
/// it ends, and the deadline is generous enough that a loaded host cannot decide an outcome.
const LOOK: Duration = Duration::from_millis(100);
const LOOKS: usize = 1_200;

/// Half a second, added to the span a case holds an entry for so the whole-second age the edge
/// reports lands in the middle of a second rather than on its boundary.
const HALF_SECOND: Duration = Duration::from_millis(500);

/// How much larger than the span a case holds an entry for its reported age may be: the request
/// still has to be served, and a loaded host may cross a second doing it. Only the lower bound
/// is the rule; this keeps the upper one off the host's speed.
const AGE_SLACK_SECONDS: u64 = 3;

/// The handler behind the stage's one method: it answers the proxy envelope API Gateway relays,
/// reporting the run it is serving under (`aws_request_id`, a fresh value per invocation), the
/// path it was asked for and the KEYED query parameter that reached it — which is what says
/// whether the origin ran for a request at all, and what it was asked.
const PROXY_HANDLER: &str = r#"
import json


def lambda_handler(event, context):
    stated = event.get("queryStringParameters") or {}
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps(
            {
                "marker": "__MARKER__",
                "run": context.aws_request_id,
                "path": event.get("path", ""),
                "keyed": stated.get("__KEYED__", ""),
            }
        ),
    }
"#;

/// The WHOLE emulator as it is assembled, on one engine, with the shared engine handed back
/// beside it: CloudFormation archives the inline handler, IAM holds the execution role, Lambda
/// runs it, API Gateway resolves the stage and CloudFront holds the distribution whose published
/// address is dialled — and the engine is what the published address is held to being the
/// listener of.
fn assembled() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // The signature is never checked here, as in the sibling suites; the credential scope is
    // what routes a request, and a VIEWER carries no credential at all.
    router.set_request_authentication(false);
    (router, engine)
}

/// One CloudFormation awsQuery call, answered with the status and the XML body.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> Answer {
    let mut body = format!("Action={action}&Version={CFN_VERSION}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let host = format!("cloudformation.{REGION}.amazonaws.com");
    dispatch(
        router,
        "POST",
        &host,
        &format!("https://{host}/"),
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("authorization", &authorization("cloudformation")),
        ],
        Bytes::from(body),
    )
    .await
}

/// One AWS Lambda `restJson1` call that has to be accepted with `expected`.
async fn lambda(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answered = dispatch(
        router,
        method,
        &host,
        &format!("https://{host}{path}"),
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("lambda")),
        ],
        Bytes::from(payload),
    )
    .await;
    assert_eq!(
        answered.status, expected,
        "setup {case:?}: expected HTTP {expected} from {method} {path}, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()
}

/// The names one estate's resources are declared under, so two estates on two engines read as
/// two estates in a failure message.
struct Estate {
    stack: String,
    role: String,
    function: String,
}

impl Estate {
    /// The estate `suffix` names.
    fn named(suffix: &str) -> Self {
        Self {
            stack: format!("cf-apigw-lambda-origin-{suffix}-stack"),
            role: format!("cf-apigw-lambda-origin-{suffix}-role"),
            function: format!("cf-apigw-lambda-origin-{suffix}"),
        }
    }
}

/// Deploy the function behind the stage: a stack declaring its execution role and the function
/// itself, whose inline source CloudFormation archives into a deployment package. Answers the
/// ARN Lambda reports once it reports the function `Active`, with the grant that admits an
/// invocation from API Gateway in force.
async fn staged_function(router: &MultiServiceRouter, estate: &Estate) -> String {
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "OriginRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": estate.role,
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            "Origin": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": estate.function,
                    "Runtime": "python3.12",
                    "Handler": "index.lambda_handler",
                    "Role": {"Fn::GetAtt": ["OriginRole", "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "Code": {"ZipFile": PROXY_HANDLER
                        .replace("__MARKER__", MARKER)
                        .replace("__KEYED__", KEYED)},
                },
            },
        },
    })
    .to_string();
    let created = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", &estate.stack),
            ("TemplateBody", &template),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "setup {:?}: CreateStack must be accepted, got {} with {:?}",
        estate.stack,
        created.status,
        created.text()
    );
    let (reached, described) = wait_for_stack_status(router, &estate.stack, CREATE_COMPLETE).await;
    assert_eq!(
        reached, CREATE_COMPLETE,
        "setup {:?}: the origin's stack must reach {CREATE_COMPLETE}, last described {described}",
        estate.stack
    );

    // The invoke the integration makes needs the function RUNNABLE, which is a transition its
    // own service owes: look until it reports it rather than sleeping a span on its behalf.
    let mut configuration = Value::Null;
    for _ in 0..LOOKS {
        configuration = lambda(
            router,
            "the origin function's configuration",
            "GET",
            &format!("/2015-03-31/functions/{}/configuration", estate.function),
            None,
            200,
        )
        .await;
        if configuration.get("State").and_then(Value::as_str) == Some("Active") {
            break;
        }
        ::tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        configuration.get("State").and_then(Value::as_str),
        Some("Active"),
        "setup {:?}: Lambda must report the origin function Active, got {configuration}",
        estate.function
    );
    lambda(
        router,
        "the grant that admits an invocation from API Gateway",
        "POST",
        &format!("/2015-03-31/functions/{}/policy", estate.function),
        Some(json!({
            "StatementId": "apigateway-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
        })),
        201,
    )
    .await;
    member(
        "GetFunctionConfiguration",
        &configuration,
        "FunctionArn",
    )
}

/// Stand the origin up: a REST api with one open `GET /{OBJECT_PATH}` method behind an
/// `AWS_PROXY` integration on `function_arn`, deployed to [`STAGE`]. Answers the api's id, which
/// is what its `execute-api` host is named by.
async fn deployed_api(router: &MultiServiceRouter, case: &str, function_arn: &str) -> String {
    let created = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({
            "name": "cloudfront-apigw-lambda-origin",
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
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegration",
        "PUT",
        &format!("{method}/integration"),
        Some(json!({
            "type": "AWS_PROXY",
            // The verb the integration is performed with travels under its `jsonName`, which
            // `smithy_query(query="operation",operation="PutIntegration")` reports as
            // `httpMethod`; a proxy integration's own is always `POST`.
            "httpMethod": "POST",
            "uri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{function_arn}/\
                 invocations"
            ),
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
    api
}

/// The host the api's deployed stage is reached at, which is also the origin's `DomainName`.
fn origin_host(api: &str) -> String {
    format!("{api}.execute-api.{REGION}.amazonaws.com")
}

/// Create the cache policy a behaviour names: the key holds [`KEYED`] alone, no header and no
/// cookie, `MinTTL` zero and `DefaultTTL`/`MaxTTL` at `ttl` — the members
/// `smithy_query(query="shape",shape="CachePolicyConfig")` declares, in its order.
async fn cache_policy(router: &MultiServiceRouter, case: &str, name: &str, ttl: u64) -> String {
    let body = format!(
        "<CachePolicyConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <Name>{name}</Name><DefaultTTL>{ttl}</DefaultTTL><MaxTTL>{ttl}</MaxTTL>\
         <MinTTL>0</MinTTL>\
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
        "setup {case:?}: CreateCachePolicy({name:?}) must be accepted with 201, got {} with {:?}",
        created.status,
        created.text()
    );
    let id = created.element("Id");
    assert!(
        !id.is_empty(),
        "setup {case:?}: the created cache policy reports no Id: {:?}",
        created.text()
    );
    id
}

/// Where a viewer reaches one distribution: its id and the address it published.
struct Edge {
    id: String,
    domain: String,
}

/// Create a distribution over the api's deployed stage as a custom origin and wait until
/// CloudFront reports it `Deployed`, answering where a viewer reaches it.
///
/// The published name is held to the rule this suite is about: it is an address this emulator
/// answers on, it is the authority of the listener the create opened for THIS distribution, and
/// it is the value a later read of the record reports.
async fn deployed_distribution(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    caller_reference: &str,
    api: &str,
    cache_policy_id: &str,
) -> Edge {
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>api-origin</Id><DomainName>{host}</DomainName><OriginPath>/{STAGE}</OriginPath>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>api-origin</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <AllowedMethods><Quantity>2</Quantity>\
         <Items><Method>GET</Method><Method>HEAD</Method></Items></AllowedMethods>\
         <CachePolicyId>{cache_policy_id}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>an api gateway stage run by a lambda function, fronted by cloudfront</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        host = origin_host(api),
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
    assert_eq!(
        edge_listener_authority(engine, &id).as_deref(),
        Some(domain.as_str()),
        "case {case:?}: expected the published name to be the address of the listener opened \
         for this distribution, got {:?}",
        edge_listener_authority(engine, &id)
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
    // The configuration has to have reached the edge locations before a viewer is served: the
    // wait is on the CONDITION the record reports, never on the clock.
    wait_until_deployed(router, case, &id).await;
    Edge { id, domain }
}

/// The `name` member of the JSON document an answer carries, or the empty string when the body
/// is not that document.
fn served_member(body: &str, name: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.get(name).and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

/// The age an answer stated, as the seconds it is, or `None` when it stated none.
fn stated_age(case: &str, served: &Served) -> Option<u64> {
    let stated = served.header(AGE);
    if stated.is_empty() {
        return None;
    }
    Some(stated.parse().unwrap_or_else(|error| {
        panic!("case {case:?}: the Age {stated:?} is no whole number of seconds: {error}")
    }))
}

/// Hold one answer from the dialled address to being the origin's own document: the marker only
/// the function writes, and the keyed query parameter the origin was asked for. Answers the run
/// of the function that produced it.
fn origin_document(case: &str, served: &Served, keyed: &str) -> String {
    assert_eq!(
        served_member(&served.body, "marker"),
        MARKER,
        "case {case:?}: expected the origin function's own document, got {:?}",
        served.body
    );
    assert_eq!(
        served_member(&served.body, "keyed"),
        keyed,
        "case {case:?}: expected the object the origin produced for {KEYED}={keyed:?}, got {:?}",
        served.body
    );
    let run = served_member(&served.body, "run");
    assert!(
        !run.is_empty(),
        "case {case:?}: the origin's document names no run: {:?}",
        served.body
    );
    run
}

/// State that every object this distribution's edge holds was fetched `held` ago, leaving its
/// expiry where it is — the span an entry has been resident, as a PARAMETER rather than
/// something this suite waits out.
fn held_for(
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    distribution_id: &str,
    held: Duration,
) {
    let stored_at = SystemTime::now()
        .checked_sub(held + HALF_SECOND)
        .expect("the clock reaches back over the span a case holds an entry for");
    let state = engine.state::<ComAmazonawsCloudfrontCloudfront20200531State>();
    let mut store = state.lock();
    let distribution = store
        .distributions
        .get_mut(distribution_id)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the store holds no distribution {distribution_id}")
        });
    assert!(
        !distribution.edge_cache.is_empty(),
        "case {case:?}: the edge cache holds nothing, so there is no entry to age"
    );
    for entry in distribution.edge_cache.values_mut() {
        entry.stored_at = stored_at;
        entry.headers.retain(|(name, _)| name != AGE);
    }
}

/// State that every object this distribution's edge holds has run out of TTL.
fn expired(engine: &Arc<engine::InMemoryEngine>, case: &str, distribution_id: &str) {
    let expires_at = SystemTime::now()
        .checked_sub(Duration::from_secs(1))
        .expect("the clock reaches back a second");
    let state = engine.state::<ComAmazonawsCloudfrontCloudfront20200531State>();
    let mut store = state.lock();
    let distribution = store
        .distributions
        .get_mut(distribution_id)
        .unwrap_or_else(|| {
            panic!("case {case:?}: the store holds no distribution {distribution_id}")
        });
    assert!(
        !distribution.edge_cache.is_empty(),
        "case {case:?}: the edge cache holds nothing, so there is no entry to expire"
    );
    for entry in distribution.edge_cache.values_mut() {
        entry.expires_at = expires_at;
    }
}

// ---------------------------------------------------------------------------
// What the dialled address answers, and what the origin ran for
// ---------------------------------------------------------------------------

/// One row of the viewer table: the request a viewer dials the published address with, which
/// cache entry it falls under, whether the edge must answer it from that entry, and the keyed
/// query string the answer it draws was produced for.
struct ViewerRow {
    case: &'static str,
    /// What the viewer asks for, under the distribution's root.
    request: String,
    /// The cache entry this request falls under, as this table names it: two rows sharing a
    /// label must be served from one entry, and two rows with different labels must not.
    entry: &'static str,
    /// Whether the edge must answer this request from the entry it already holds.
    from_cache: bool,
    /// The keyed query string's value the ORIGIN was asked for, which is what the object this
    /// row is served carries.
    keyed: &'static str,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_dialled_published_address_answers_each_viewer_from_its_query_string_cache_key() {
    let case = "an api gateway stage run by a lambda function";
    let (router, engine) = assembled();
    let estate = Estate::named("keyed");
    let function_arn = staged_function(&router, &estate).await;
    let api = deployed_api(&router, case, &function_arn).await;
    let policy = cache_policy(
        &router,
        case,
        "apigw-lambda-origin-keyed-on-the-query-string",
        HELD_TTL,
    )
    .await;
    let edge = deployed_distribution(
        &router,
        &engine,
        case,
        "ref-apigw-lambda-origin-keyed",
        &api,
        &policy,
    )
    .await;

    // The rows differ along what the cache key generalises over: a repeat of one request,
    // another value for the parameter the policy names, a parameter it names nowhere added
    // beside it, the position the named one was sent in, and a request carrying the named
    // parameter not at all. Each row opens a connection of its OWN to the published address, so
    // every row states that the address is dialable as well as what it answered.
    let rows: Vec<ViewerRow> = vec![
        ViewerRow {
            case: "the first request for a value of the keyed parameter",
            request: format!("/{OBJECT_PATH}?{KEYED}=alpha"),
            entry: "alpha",
            from_cache: false,
            keyed: "alpha",
        },
        ViewerRow {
            case: "the same request again",
            request: format!("/{OBJECT_PATH}?{KEYED}=alpha"),
            entry: "alpha",
            from_cache: true,
            keyed: "alpha",
        },
        ViewerRow {
            case: "a parameter the policy names nowhere, beside the keyed one",
            request: format!("/{OBJECT_PATH}?{KEYED}=alpha&{UNKEYED}=1"),
            entry: "alpha",
            from_cache: true,
            keyed: "alpha",
        },
        ViewerRow {
            case: "another value of the keyed parameter",
            request: format!("/{OBJECT_PATH}?{KEYED}=beta"),
            entry: "beta",
            from_cache: false,
            keyed: "beta",
        },
        ViewerRow {
            case: "the same request again under the other value",
            request: format!("/{OBJECT_PATH}?{KEYED}=beta"),
            entry: "beta",
            from_cache: true,
            keyed: "beta",
        },
        ViewerRow {
            case: "the keyed parameter sent after an unkeyed one",
            request: format!("/{OBJECT_PATH}?{UNKEYED}=2&{KEYED}=gamma"),
            entry: "gamma",
            from_cache: false,
            keyed: "gamma",
        },
        ViewerRow {
            case: "the same pair sent the other way round",
            request: format!("/{OBJECT_PATH}?{KEYED}=gamma&{UNKEYED}=2"),
            entry: "gamma",
            from_cache: true,
            keyed: "gamma",
        },
        ViewerRow {
            case: "no keyed parameter at all",
            request: format!("/{OBJECT_PATH}"),
            entry: "absent",
            from_cache: false,
            keyed: "",
        },
        ViewerRow {
            case: "the same request carrying only an unkeyed parameter",
            request: format!("/{OBJECT_PATH}?{UNKEYED}=3"),
            entry: "absent",
            from_cache: true,
            keyed: "",
        },
    ];

    // What filled each cache entry: the run of the function its bytes were produced by, and
    // those bytes — so a later row the cache answered is held to both.
    let mut filled: BTreeMap<&str, (String, String)> = BTreeMap::new();

    for row in &rows {
        let case = row.case;
        let served = dial(case, &edge.domain, &edge.domain, &row.request).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: expected the published address {:?} to serve the origin's answer \
             with 200, got {} with {:?}",
            edge.domain, served.status, served.raw
        );
        let expected_cache = if row.from_cache { HIT } else { MISS };
        assert_eq!(
            served.header("x-cache"),
            expected_cache,
            "case {case:?}: expected X-Cache {expected_cache:?}, got {:?} with body {:?}",
            served.header("x-cache"),
            served.body
        );
        let run = origin_document(case, &served, row.keyed);
        if row.from_cache {
            // The cache answered: the bytes are the ones the entry holds, down to the run the
            // function was serving when it produced them — nothing ran for THIS request — and
            // the answer states how long the entry has been resident.
            let (filled_by, held) = filled.get(row.entry).unwrap_or_else(|| {
                panic!("case {case:?}: no earlier row filled the entry {:?}", row.entry)
            });
            assert_eq!(
                &run, filled_by,
                "case {case:?}: expected the entry's own answer, produced by the run \
                 {filled_by:?}, got one produced by {run:?}"
            );
            assert_eq!(
                &served.body, held,
                "case {case:?}: expected the bytes the entry holds, got {:?}",
                served.body
            );
            assert!(
                stated_age(case, &served).is_some(),
                "case {case:?}: an answer this cache held states its Age, got none"
            );
            continue;
        }
        // The origin ran for this request: a run no earlier row saw, and an answer the origin
        // produced for this very request, which states no age of this cache's own.
        for (entry, (earlier, _)) in &filled {
            assert_ne!(
                &run, earlier,
                "case {case:?}: expected a run of the origin's own, got the run {run:?} that \
                 filled the entry {entry:?}"
            );
        }
        assert_eq!(
            stated_age(case, &served),
            None,
            "case {case:?}: the origin produced this answer for this request, so the edge states \
             no age of its own about it, got {:?}",
            served.header(AGE)
        );
        filled.insert(row.entry, (run, served.body.clone()));
    }

    // The entries this traffic filled are the distinct cache keys the policy names, and no more:
    // nine viewer requests, one origin run per key.
    let keys = rows.iter().filter(|row| !row.from_cache).count();
    assert_eq!(
        filled.len(),
        keys,
        "expected the origin to run once per cache key the policy names ({keys} of {} viewer \
         requests), got {} runs: {:?}",
        rows.len(),
        filled.len(),
        filled.keys().collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// How old the edge says its held object is, and what happens when it runs out
// ---------------------------------------------------------------------------

/// One row of the age table: how long the entry has been resident, and the age the hit it is
/// served from must state at least.
struct AgeRow {
    case: &'static str,
    held: u64,
    least: u64,
}

/// The rows span the span an entry has been held: no time at all, a second, seconds, just under
/// a minute, and an hour — each stated in the store rather than waited out.
const AGE_ROWS: &[AgeRow] = &[
    AgeRow {
        case: "held no time at all",
        held: 0,
        least: 0,
    },
    AgeRow {
        case: "held a second",
        held: 1,
        least: 1,
    },
    AgeRow {
        case: "held seven seconds",
        held: 7,
        least: 7,
    },
    AgeRow {
        case: "held just under a minute",
        held: 59,
        least: 59,
    },
    AgeRow {
        case: "held an hour",
        held: 3_600,
        least: 3_600,
    },
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hit_states_its_age_and_an_expired_entry_is_fetched_from_the_origin_again() {
    let case = "the aged object of an api gateway origin";
    let (router, engine) = assembled();
    let estate = Estate::named("aged");
    let function_arn = staged_function(&router, &estate).await;
    let api = deployed_api(&router, case, &function_arn).await;
    let policy = cache_policy(
        &router,
        case,
        "apigw-lambda-origin-holding-its-answer",
        HELD_TTL,
    )
    .await;
    let edge = deployed_distribution(
        &router,
        &engine,
        case,
        "ref-apigw-lambda-origin-aged",
        &api,
        &policy,
    )
    .await;

    let request = format!("/{OBJECT_PATH}?{KEYED}=aged");

    // The first request fills the entry every row below ages.
    let first = dial(case, &edge.domain, &edge.domain, &request).await;
    assert_eq!(
        (first.status, first.header("x-cache").as_str()),
        (200, MISS),
        "case {case:?}: the first request must reach the origin, got {} with {:?} (body {:?})",
        first.status,
        first.header("x-cache"),
        first.body
    );
    let filled_by = origin_document(case, &first, "aged");

    for row in AGE_ROWS {
        let case = row.case;
        held_for(&engine, case, &edge.id, Duration::from_secs(row.held));
        let served = dial(case, &edge.domain, &edge.domain, &request).await;
        assert_eq!(
            (served.status, served.header("x-cache").as_str()),
            (200, HIT),
            "case {case:?}: expected the object out of the cache, got {} with {:?} (body {:?})",
            served.status,
            served.header("x-cache"),
            served.body
        );
        let run = origin_document(case, &served, "aged");
        assert_eq!(
            run, filled_by,
            "case {case:?}: expected the entry's own answer, produced by the run {filled_by:?}, \
             got one produced by {run:?}"
        );
        let stated = stated_age(case, &served).unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected an Age of at least {} seconds, got none",
                row.least
            )
        });
        assert!(
            stated >= row.least && stated <= row.least + AGE_SLACK_SECONDS,
            "case {case:?}: expected an Age of {} seconds (and no more than {} while the request \
             is served), got {stated}",
            row.least,
            row.least + AGE_SLACK_SECONDS
        );
    }

    // Past its TTL the entry is not served at all: the request goes to the API Gateway stage
    // again, which runs the function again, so the viewer is answered a miss produced by a NEW
    // run and carrying no age of this cache's own.
    let case = "the entry's TTL has run out";
    expired(&engine, case, &edge.id);
    let refetched = dial(case, &edge.domain, &edge.domain, &request).await;
    assert_eq!(
        (refetched.status, refetched.header("x-cache").as_str()),
        (200, MISS),
        "case {case:?}: past its TTL the object is fetched again, got {} with {:?} (body {:?})",
        refetched.status,
        refetched.header("x-cache"),
        refetched.body
    );
    let refetched_by = origin_document(case, &refetched, "aged");
    assert_ne!(
        refetched_by, filled_by,
        "case {case:?}: expected the origin to run again for the refetch, got the run \
         {filled_by:?} that filled the expired entry"
    );
    assert_eq!(
        stated_age(case, &refetched),
        None,
        "case {case:?}: the origin produced this answer for this request, so the edge states no \
         age of its own about it, got {:?}",
        refetched.header(AGE)
    );

    // And the refetched object is held in its turn: the entry the miss filled is served, aged,
    // to the next viewer asking for the same thing.
    let case = "the refetched object, held in its turn";
    held_for(&engine, case, &edge.id, Duration::from_secs(5));
    let held = dial(case, &edge.domain, &edge.domain, &request).await;
    assert_eq!(
        (held.status, held.header("x-cache").as_str()),
        (200, HIT),
        "case {case:?}: expected the refetched object out of the cache, got {} with {:?} (body \
         {:?})",
        held.status,
        held.header("x-cache"),
        held.body
    );
    let run = origin_document(case, &held, "aged");
    assert_eq!(
        run, refetched_by,
        "case {case:?}: expected the refetched entry's own answer, produced by the run \
         {refetched_by:?}, got one produced by {run:?}"
    );
    let stated = stated_age(case, &held)
        .unwrap_or_else(|| panic!("case {case:?}: expected an Age of at least 5 seconds, got none"));
    assert!(
        (5..=5 + AGE_SLACK_SECONDS).contains(&stated),
        "case {case:?}: expected an Age of 5 seconds (and no more than {} while the request is \
         served), got {stated}",
        5 + AGE_SLACK_SECONDS
    );
}
