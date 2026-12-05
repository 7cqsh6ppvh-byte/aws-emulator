// SPDX-License-Identifier: CC0-1.0

//! A PRIVATE integration of an HTTP api really DELIVERS: a route whose integration connects
//! through a VPC link is answered by the load-balancer backend that link reaches.
//!
//! The rule under test: **an HTTP api route whose integration is `IntegrationType=HTTP_PROXY`
//! with `ConnectionType=VPC_LINK`, a `ConnectionId` naming a VPC link of the account and an
//! `IntegrationUri` naming a load-balancer listener, fronted by a deployed stage, carries a
//! request that arrives at the api's invoke endpoint through the link to that listener and
//! answers the caller with the backend's own status and body; and where the delivery cannot be
//! made — a link the account does not hold, a listener nothing resolves — the api ANSWERS the
//! caller with the status it answers for an integration that produced no response rather than
//! leaving the call unanswered.** Three crates have to agree for that to hold (API Gateway v2
//! serves the invoke, Elastic Load Balancing owns the listener that answers it, and Amazon EC2
//! owns the subnets both are placed in), so the suite lives here rather than in any of them.
//!
//! Every value asserted is one of the owning services' own: the subnets come from EC2's
//! `CreateSubnet`, the listener and the address it answers on from Elastic Load Balancing's
//! `CreateLoadBalancer`/`CreateListener`, the link's id from `CreateVpcLink` and the api's
//! endpoint from `CreateApi` — nothing is written into a store by hand and no body is invented
//! here: the marker the caller must read is the one the LISTENER was configured to answer.
//!
//! The rows differ along what the rule generalises over: the form of the route key (an exact
//! path and a greedy proxy path), the method the client sends (`GET` and `POST`, against a
//! route that names `ANY`), which part of the listener's configuration answers (a rule matched
//! on the request's path, and the listener's own default action), and the status the backend
//! answers (`200` and a non-2xx).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every request below is signed for, and the one every resource is created in.
const REGION: &str = "us-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The API version an ELBv2 client names in its awsQuery envelope, which is what the shared
/// `elasticloadbalancing` endpoint serves the ELBv2 model for.
const ELB_VERSION: &str = "2015-12-01";

/// The `VpcLinkStatus` a link that has finished coming up reports, which is the status it
/// carries traffic in.
const AVAILABLE: &str = "AVAILABLE";

/// The payload format version every integration here names: "for all other integrations, 1.0 is
/// the only supported value" (`CreateIntegration$PayloadFormatVersion`).
const PAYLOAD_FORMAT_VERSION: &str = "1.0";

/// The stage every row deploys, and the path within it the client addresses.
const STAGE: &str = "prod";

/// How long a poll waits for a condition, and how long it pauses between looks. Generous: what
/// it waits for is a span the services' own clocks owe, never anything this suite measures.
const POLL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The status and the sentence an HTTP api answers for an integration that produced no response
/// at all, which is what a delivery that cannot be made earns.
const NO_RESPONSE_STATUS: u16 = 500;
const NO_RESPONSE_MESSAGE: &str = "Internal Server Error";

/// One emulator carrying the four services this suite exercises over ONE shared engine, as the
/// production router mounts them: API Gateway v2, both Elastic Load Balancing models — the
/// Classic one owns the `elasticloadbalancing` signing name the two share — and Amazon EC2.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: a control-plane call carries a credential
    // scope so the router can name the target service, and the invoke of the published address
    // carries none, as a client of a published HTTP api endpoint does.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_elasticloadbalancing_elasticloadbalancing_v7::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request here; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One form-encoded call against the host of `signing_name`, answered with its XML body.
async fn form_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    action: &str,
    version: &str,
    params: &[(String, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// One ec2Query action that must succeed.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let owned: Vec<(String, String)> = params
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    let (status, body) = form_call(
        router,
        "ec2",
        &format!("ec2.{REGION}.amazonaws.com"),
        action,
        EC2_API_VERSION,
        &owned,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {body}"
    );
    body
}

/// One Elastic Load Balancing action at the endpoint the two models SHARE, with the ELBv2 API
/// version in the envelope — exactly how an ELBv2 SDK client addresses it — which must succeed.
async fn elb(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> String {
    let (status, body) = form_call(
        router,
        "elasticloadbalancing",
        &format!("elasticloadbalancing.{REGION}.amazonaws.com"),
        action,
        ELB_VERSION,
        params,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: Elastic Load Balancing {action} must succeed, got {status} with {body}"
    );
    body
}

/// One parameter of a form-encoded call.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One API Gateway v2 control-plane call over its restJson1 wire.
async fn apigatewayv2(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("serialize the request body"))
        .unwrap_or_default();
    let host = format!("apigateway.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .header("authorization", authorization("apigateway"))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, serde_json::from_slice(response.body()).unwrap_or(Value::Null))
}

/// One API Gateway v2 control-plane call that must answer `expected`.
async fn control(
    router: &MultiServiceRouter,
    case: &str,
    expected: u16,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Value {
    let (status, answered) = apigatewayv2(router, method, uri, body).await;
    assert_eq!(
        status, expected,
        "case {case:?}: expected {expected} from {method} {uri}, got {status} with {answered}"
    );
    answered
}

/// A string member of an answered document.
fn member(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {name:?}, got {body}"))
        .to_string()
}

/// The subnets of one VPC the account really holds, minted through EC2's own operations.
async fn subnets(router: &MultiServiceRouter, second_octet: u8, zones: &[&str]) -> Vec<String> {
    let cidr = format!("10.{second_octet}.0.0/16");
    let vpc = element(&ec2(router, "CreateVpc", &[("CidrBlock", &cidr)]).await, "vpcId");
    let mut created = Vec::new();
    for (index, zone) in zones.iter().enumerate() {
        let subnet_cidr = format!("10.{second_octet}.{}.0/24", index + 1);
        created.push(element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", subnet_cidr.as_str()),
                    ("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    created
}

/// The private backend every row is answered by: an INTERNAL Application Load Balancer in
/// `placed`, with one HTTP listener whose default action answers [`DEFAULT_BODY`] and one rule
/// that answers [`RULE_BODY`] for the path it matches. Answers the listener's ARN.
async fn backend(router: &MultiServiceRouter, name: &str, placed: &[String]) -> String {
    let mut form = vec![
        p("Name", name),
        p("Type", "application"),
        p("Scheme", "internal"),
    ];
    for (index, subnet) in placed.iter().enumerate() {
        form.push(p(&format!("Subnets.member.{}", index + 1), subnet));
    }
    let created = elb(router, "CreateLoadBalancer", &form).await;
    let load_balancer = element(&created, "LoadBalancerArn");
    let listener = elb(
        router,
        "CreateListener",
        &[
            p("LoadBalancerArn", &load_balancer),
            p("Protocol", "HTTP"),
            p("Port", "80"),
            p("DefaultActions.member.1.Type", "fixed-response"),
            p(
                "DefaultActions.member.1.FixedResponseConfig.StatusCode",
                &DEFAULT_STATUS.to_string(),
            ),
            p(
                "DefaultActions.member.1.FixedResponseConfig.MessageBody",
                DEFAULT_BODY,
            ),
        ],
    )
    .await;
    let listener_arn = element(&listener, "ListenerArn");
    elb(
        router,
        "CreateRule",
        &[
            p("ListenerArn", &listener_arn),
            p("Priority", "10"),
            p("Conditions.member.1.Field", "path-pattern"),
            p("Conditions.member.1.Values.member.1", RULE_PATH),
            p("Actions.member.1.Type", "fixed-response"),
            p("Actions.member.1.FixedResponseConfig.StatusCode", "200"),
            p("Actions.member.1.FixedResponseConfig.MessageBody", RULE_BODY),
        ],
    )
    .await;
    listener_arn
}

/// The path the backend's RULE matches, and the marker body it answers there — the body a
/// delivery that really reached the listener's rules produces.
const RULE_PATH: &str = "/orders";
const RULE_BODY: &str = "private-backend-rule-marker";

/// What the listener's own DEFAULT action answers, for a request no rule of it matches: the
/// non-2xx status and the marker body a delivery must carry back unchanged.
const DEFAULT_STATUS: u16 = 418;
const DEFAULT_BODY: &str = "private-backend-default-marker";

/// A VPC link of the account over `placed`, polled until it reports [`AVAILABLE`] — the status
/// a link carries traffic in. Answers its id.
async fn vpc_link(router: &MultiServiceRouter, case: &str, name: &str, placed: &[String]) -> String {
    let created = control(
        router,
        case,
        201,
        "POST",
        "/v2/vpclinks",
        Some(json!({ "name": name, "subnetIds": placed })),
    )
    .await;
    let id = member(case, &created, "vpcLinkId");
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let read = control(router, case, 200, "GET", &format!("/v2/vpclinks/{id}"), None).await;
        if read.get("vpcLinkStatus").and_then(Value::as_str) == Some(AVAILABLE) {
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the VPC link {id} to reach {AVAILABLE}, last read {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// An HTTP api with one route fronted by the private integration `row` declares, deployed to an
/// auto-deploying stage. Answers the api's id.
async fn private_api(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    route_key: &str,
    connection_id: &str,
    listener_arn: &str,
) -> String {
    let api = control(
        router,
        case,
        201,
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP" })),
    )
    .await;
    let api_id = member(case, &api, "apiId");
    let integration = control(
        router,
        case,
        201,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "HTTP_PROXY",
            "integrationMethod": "ANY",
            "connectionType": "VPC_LINK",
            "connectionId": connection_id,
            "integrationUri": listener_arn,
            "payloadFormatVersion": PAYLOAD_FORMAT_VERSION,
        })),
    )
    .await;
    let integration_id = member(case, &integration, "integrationId");
    control(
        router,
        case,
        201,
        "POST",
        &format!("/v2/apis/{api_id}/routes"),
        Some(json!({ "routeKey": route_key,
                     "target": format!("integrations/{integration_id}") })),
    )
    .await;
    control(
        router,
        case,
        201,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": STAGE, "autoDeploy": true })),
    )
    .await;
    api_id
}

/// One client request to the api's invoke endpoint, carrying no credential — as a client of a
/// published HTTP api endpoint does — handed straight to the router IN PROCESS.
async fn invoke(
    router: &MultiServiceRouter,
    api_id: &str,
    method: &str,
    path: &str,
) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://localhost/_aws/execute-api/{api_id}/{STAGE}{path}"))
        .header("host", "localhost")
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Poll the api's invoke endpoint until it answers `expected_status` with a body carrying
/// `expected_body`, which is what a stage that has released its deployment and a delivery that
/// reached the backend produce together.
async fn delivered(
    router: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    method: &str,
    path: &str,
    expected_status: u16,
    expected_body: &str,
) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = invoke(router, api_id, method, path).await;
        if status == expected_status && body.contains(expected_body) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {method} {path} to answer {expected_status} carrying \
             {expected_body:?}, last saw {status} with {body:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row: the route the api carries, the request the client makes, and what the BACKEND
/// answers it.
struct Row {
    case: &'static str,
    route_key: &'static str,
    method: &'static str,
    path: &'static str,
    status: u16,
    body: &'static str,
}

/// RULE: a request to a route whose integration connects through a VPC link is delivered to the
/// listener the integration names, and the caller reads the backend's own status and body.
#[tokio::test]
async fn a_private_integration_answers_with_the_backend_behind_its_vpc_link() {
    let rows = [
        Row {
            case: "an exact route key, answered by the listener's rule",
            route_key: "ANY /orders",
            method: "GET",
            path: RULE_PATH,
            status: 200,
            body: RULE_BODY,
        },
        Row {
            case: "a greedy route key, answered by the listener's rule",
            route_key: "ANY /{proxy+}",
            method: "POST",
            path: RULE_PATH,
            status: 200,
            body: RULE_BODY,
        },
        Row {
            case: "a greedy route key on a path no rule matches, answered by the default action",
            route_key: "ANY /{proxy+}",
            method: "GET",
            path: "/anything-else",
            status: DEFAULT_STATUS,
            body: DEFAULT_BODY,
        },
    ];

    let router = build_router();
    let placed = subnets(&router, 1, &["us-west-2a", "us-west-2b"]).await;
    let listener_arn = backend(&router, "private-backend", &placed).await;
    let link = vpc_link(&router, "the shared link", "private-delivery-link", &placed).await;

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let api_id = private_api(
            &router,
            case,
            &format!("private-delivery-{index}"),
            row.route_key,
            &link,
            &listener_arn,
        )
        .await;
        delivered(
            &router, case, &api_id, row.method, row.path, row.status, row.body,
        )
        .await;
    }
}

/// RULE: a private integration whose delivery cannot be made ANSWERS the caller — with the
/// status an integration that produced no response earns — rather than leaving the call
/// unanswered.
///
/// The configuration here is one API Gateway accepts and this emulator cannot deliver through:
/// the link is the account's and the URI names a listener of the right form that Elastic Load
/// Balancing holds none of, so there is nothing behind the delivery to answer it.
#[tokio::test]
async fn a_private_integration_that_reaches_no_backend_answers_rather_than_hanging() {
    let case = "an integration uri naming no listener of the account";
    let router = build_router();
    let placed = subnets(&router, 2, &["us-west-2a", "us-west-2b"]).await;
    let link = vpc_link(&router, "the held link", "unreachable-delivery-link", &placed).await;
    let account = engine::emulator_account_id();
    let unheld_listener = format!(
        "arn:aws:elasticloadbalancing:{REGION}:{account}:listener/app/absent/\
         0123456789abcdef/0123456789abcdef"
    );
    let api_id = private_api(
        &router,
        case,
        "unreachable-delivery",
        "ANY /{proxy+}",
        &link,
        &unheld_listener,
    )
    .await;
    delivered(
        &router,
        case,
        &api_id,
        "GET",
        "/orders",
        NO_RESPONSE_STATUS,
        NO_RESPONSE_MESSAGE,
    )
    .await;
}

/// RULE: the two references a PRIVATE integration carries are resolved where it is WRITTEN —
/// its `ConnectionId` has to name a VPC link the account holds, and its `IntegrationUri` has to
/// name an ELB listener or an AWS Cloud Map service of that account — so a configuration that
/// could never deliver is refused instead of being stored on an api that then looks deployable.
///
/// The rows span what each rule generalises over: a link id the account holds none of and one
/// whose link has been deleted; and a URI naming the load balancer itself, a target group of
/// it, a fully qualified URL and a listener of another account. The positive control is the
/// same call with the held link and the real listener ARN.
#[tokio::test]
async fn a_private_integration_resolves_its_link_and_its_listener_where_it_is_written() {
    let router = build_router();
    let placed = subnets(&router, 3, &["us-west-2a", "us-west-2b"]).await;
    let listener_arn = backend(&router, "written-backend", &placed).await;
    let link = vpc_link(&router, "the held link", "written-delivery-link", &placed).await;
    let account = engine::emulator_account_id();
    let load_balancer = format!(
        "arn:aws:elasticloadbalancing:{REGION}:{account}:loadbalancer/app/written-backend/\
         0123456789abcdef"
    );
    let target_group = format!(
        "arn:aws:elasticloadbalancing:{REGION}:{account}:targetgroup/written/0123456789abcdef"
    );
    let other_account_listener = format!(
        "arn:aws:elasticloadbalancing:{REGION}:111122223333:listener/app/written-backend/\
         0123456789abcdef/0123456789abcdef"
    );

    // A link the account held and no longer holds: deleted through this service's own
    // `DeleteVpcLink`, so the id is one it really minted.
    let deleted = vpc_link(&router, "the deleted link", "written-deleted-link", &placed).await;
    let (status, body) = apigatewayv2(
        &router,
        "DELETE",
        &format!("/v2/vpclinks/{deleted}"),
        None,
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: expected 202 from DeleteVpcLink, got {status} with {body}"
    );

    let api = control(
        &router,
        "the written api",
        201,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "private-written", "protocolType": "HTTP" })),
    )
    .await;
    let api_id = member("the written api", &api, "apiId");

    /// What one refused row expects: the status, the error shape and the sentence.
    struct Refusal<'a> {
        case: &'a str,
        connection_id: &'a str,
        uri: &'a str,
        status: u16,
        code: &'a str,
        message: &'a str,
    }
    let unresolved_link = format!(
        "Vpc link {deleted} was not found in account {}",
        engine::emulator_account_id()
    );
    let unresolved_unheld = format!(
        "Vpc link vpclink0 was not found in account {}",
        engine::emulator_account_id()
    );
    let unresolved_endpoint = "For VpcLink VPC_LINK, integration uri should be a valid ELB \
                               listener ARN or a valid Cloud Map service ARN.";
    let rows = [
        Refusal {
            case: "a link id the account holds none of",
            connection_id: "vpclink0",
            uri: &listener_arn,
            status: 400,
            code: "BadRequestException",
            message: &unresolved_unheld,
        },
        Refusal {
            case: "a link the account has deleted",
            connection_id: &deleted,
            uri: &listener_arn,
            status: 400,
            code: "BadRequestException",
            message: &unresolved_link,
        },
        Refusal {
            case: "the load balancer itself rather than its listener",
            connection_id: &link,
            uri: &load_balancer,
            status: 400,
            code: "BadRequestException",
            message: unresolved_endpoint,
        },
        Refusal {
            case: "a target group of that load balancer",
            connection_id: &link,
            uri: &target_group,
            status: 400,
            code: "BadRequestException",
            message: unresolved_endpoint,
        },
        Refusal {
            case: "a fully qualified URL, which a public integration takes",
            connection_id: &link,
            uri: "https://example.com/backend",
            status: 400,
            code: "BadRequestException",
            message: unresolved_endpoint,
        },
        Refusal {
            case: "a listener of another account",
            connection_id: &link,
            uri: &other_account_listener,
            status: 400,
            code: "BadRequestException",
            message: unresolved_endpoint,
        },
    ];

    for row in &rows {
        let case = row.case;
        let request = json!({
            "integrationType": "HTTP_PROXY",
            "integrationMethod": "ANY",
            "connectionType": "VPC_LINK",
            "connectionId": row.connection_id,
            "integrationUri": row.uri,
            "payloadFormatVersion": PAYLOAD_FORMAT_VERSION,
        });
        let (status, body) = apigatewayv2(
            &router,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(request),
        )
        .await;
        assert_eq!(
            status, row.status,
            "case {case:?}: expected {} from CreateIntegration, got {status} with {body}",
            row.status
        );
        let reported = body.get("__type").and_then(Value::as_str).unwrap_or_default();
        assert!(
            reported.ends_with(row.code),
            "case {case:?}: expected the error shape {}, got {body}",
            row.code
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(row.message),
            "case {case:?}: expected the refusal {:?}, got {body}",
            row.message
        );
    }

    // ...and the refused calls wrote nothing: the api holds no integration at all until the
    // same call names the held link and the real listener.
    let listed = control(
        &router,
        "the written api",
        200,
        "GET",
        &format!("/v2/apis/{api_id}/integrations"),
        None,
    )
    .await;
    let held = listed
        .get("items")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        held, 0,
        "case \"the refused writes\": expected the api to hold no integration, got {listed}"
    );
    control(
        &router,
        "the positive control",
        201,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "HTTP_PROXY",
            "integrationMethod": "ANY",
            "connectionType": "VPC_LINK",
            "connectionId": link,
            "integrationUri": listener_arn,
            "payloadFormatVersion": PAYLOAD_FORMAT_VERSION,
        })),
    )
    .await;
}
