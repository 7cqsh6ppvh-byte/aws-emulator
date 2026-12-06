// SPDX-License-Identifier: CC0-1.0

//! The response headers an Application Load Balancer's listener attributes have it ADD to an
//! answer a TARGET produced, end to end: written through `ModifyListenerAttributes`, read back
//! through `DescribeListenerAttributes`, and observed on the answer a client receives on the
//! name the load balancer published.
//!
//! The rule under test: **a listener's `routing.http.response.*` attributes decide what the
//! LOAD BALANCER puts on an answer, not what the target was allowed to say.
//! `routing.http.response.server.enabled` decides whether the load balancer names itself in
//! the `Server` header — sent in place of whatever the target returned under that name while
//! the attribute allows it, and added at all once a caller removes it, which leaves a target's
//! own `Server` header reaching the client unchanged. Each
//! `routing.http.response.<header>.header_value` attribute holding a value has the load
//! balancer ADD that response header with that value, once, beside any header of the same name
//! the target set itself; an attribute at the empty string — the value the collection carries
//! it at until a caller writes one — adds nothing.**
//!
//! The rows span what the rule generalises over: the three states of the pair of attributes
//! (carried, written, written back), and what produced the answer each is applied to — a
//! target that returns neither header, a target that returns both of them itself, and a status
//! the load balancer produced on its own. What each case expects is computed from the rule
//! rather than written out per cell, so a row cannot be satisfied by a value kept beside it.
//!
//! Every case drives the real wire path: the control plane through this service's own awsQuery
//! API, the target is a real deployment package created through Lambda's OWN API and RUN by the
//! Lambda emulator mounted on this suite's engine, and the data plane is driven BOTH ways a
//! client reaches it — as an HTTP request to the published `DNSName` carrying no AWS credential,
//! and as a real TLS client of an HTTPS listener on the very address the load balancer published,
//! under a certificate imported through Certificate Manager's own API.

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::alb_data_plane::{create_load_balancer, settle};
use crate::alb_https_listener_tls::{client_config, dial, import, mint, EXCHANGE_TIMEOUT};
use crate::provisioning_loop::{action, attribute_sequence, call, p, REGION};
use crate::target_group_attributes_and_modification::unescaped;

/// The function the load balancer forwards to, and the module and attribute its package
/// carries the handler as.
const FUNCTION: &str = "alb-response-header-target";
const HANDLER: &str = "lambda_function.lambda_handler";

/// The runtime the package is created for.
const RUNTIME: &str = "python3.12";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The two attributes under test, and what the load balancer names itself in the header the
/// first of them switches.
const SERVER_ENABLED: &str = "routing.http.response.server.enabled";
const HSTS_VALUE: &str = "routing.http.response.strict_transport_security.header_value";
const LOAD_BALANCER_SERVER: &str = "awselb/2.0";

/// The headers the TARGET itself returns, which the load balancer's own must be told apart
/// from.
const TARGET_SERVER: &str = "target-server/1.0";
const TARGET_HSTS: &str = "max-age=1";

/// The body the target answers with, and the body the load balancer's own `fixed-response`
/// rule answers with.
const TARGET_BODY: &str = "TARGET-OK";
const GENERATED_BODY: &str = "LOAD-BALANCER-OK";

/// The handler the target runs: one package serving the paths the rows ask for, so what
/// differs between two rows is the headers the TARGET set and nothing else.
const HANDLER_SOURCE: &str = r#"
def lambda_handler(event, context):
    path = (event.get("path") or "/").lstrip("/")
    if path == "own":
        return {
            "statusCode": 200,
            "headers": {
                "content-type": "text/plain",
                "server": "target-server/1.0",
                "strict-transport-security": "max-age=1",
            },
            "body": "TARGET-OK",
        }
    return {
        "statusCode": 200,
        "headers": {"content-type": "text/plain"},
        "body": "TARGET-OK",
    }
"#;

/// A .zip deployment package holding [`HANDLER_SOURCE`] as `lambda_function.py`, written in
/// memory the way a caller uploads one.
fn package() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(HANDLER_SOURCE.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// This service, Lambda and Certificate Manager over ONE shared engine, as the assembled
/// router mounts them: the target is a function Lambda runs, and the certificate an HTTPS
/// listener presents is Certificate Manager's own resource.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_acm_certificatemanager::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// One answered request, with EVERY value of every header name it carried: the rule is about
/// how many values of one name travel, so nothing here collapses them.
struct Answered {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answered {
    /// Every value the answer carries under `name`, in the order it carries them.
    fn values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(held, _)| held.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect()
    }
}

/// One request to the name the load balancer published, carrying no credential, as a client of
/// that name sends it.
async fn send(router: &MultiServiceRouter, host: &str, target: &str) -> Answered {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("http://{host}{target}"))
        .header("host", host)
        .body(bytes::Bytes::new())
        .expect("the data-plane request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_ascii_lowercase(), value.to_owned()))
        })
        .collect();
    let body = String::from_utf8_lossy(&response.into_body()).into_owned();
    Answered {
        status,
        headers,
        body,
    }
}

/// One Lambda `restJson1` call.
async fn lambda(router: &MultiServiceRouter, method: &str, path: &str, body: Value) -> (u16, Value) {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).expect("the request body serializes")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://lambda.{REGION}.amazonaws.com{path}"))
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/lambda/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Write `writes` onto the listener's attributes, which must be accepted.
async fn modify(router: &MultiServiceRouter, case: &str, listener_arn: &str, writes: &[(&str, &str)]) {
    let mut form = action("ModifyListenerAttributes");
    form.push(p("ListenerArn", listener_arn));
    for (index, (key, value)) in writes.iter().enumerate() {
        let member = index + 1;
        form.push(p(&format!("Attributes.member.{member}.Key"), key));
        form.push(p(&format!("Attributes.member.{member}.Value"), value));
    }
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from ModifyListenerAttributes, got {} body {}",
        reply.status, reply.body
    );
}

/// What `DescribeListenerAttributes` reports one attribute at.
async fn described(router: &MultiServiceRouter, case: &str, listener_arn: &str, key: &str) -> String {
    let mut form = action("DescribeListenerAttributes");
    form.push(p("ListenerArn", listener_arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from DescribeListenerAttributes, got {} body {}",
        reply.status, reply.body
    );
    attribute_sequence(&reply.body)
        .into_iter()
        .find(|(held, _)| held == key)
        // The attribute values are a caller's own text, which the response carries XML
        // escaped: what the caller wrote is what it unescapes to.
        .map(|(_, value)| unescaped(&value))
        .unwrap_or_else(|| panic!("case {case:?}: no {key} in {}", reply.body))
}

/// What ONE addressing of the deployment is: the path a client asks for, what the answer's
/// status and body must be, and the two headers the thing that produced it set ITSELF.
struct Addressing {
    case: &'static str,
    target: &'static str,
    status: u16,
    body: &'static str,
    own_server: Option<&'static str>,
    own_hsts: Option<&'static str>,
}

/// The three answers every leg is applied to: a target that returns neither header, a target
/// that returns both itself, and a status the load balancer produced on its own.
fn addressings() -> Vec<Addressing> {
    vec![
        Addressing {
            case: "a target that returns neither header",
            target: "/bare",
            status: 200,
            body: TARGET_BODY,
            own_server: None,
            own_hsts: None,
        },
        Addressing {
            case: "a target that returns both headers itself",
            target: "/own",
            status: 200,
            body: TARGET_BODY,
            own_server: Some(TARGET_SERVER),
            own_hsts: Some(TARGET_HSTS),
        },
        Addressing {
            case: "an answer the load balancer produced itself",
            target: "/generated",
            status: 200,
            body: GENERATED_BODY,
            own_server: None,
            own_hsts: None,
        },
    ]
}

/// One leg of the scenario: what the attributes are written to, and what they then report.
struct Leg {
    case: &'static str,
    /// The writes the leg makes, empty for the leg that writes nothing at all.
    writes: Vec<(&'static str, &'static str)>,
    /// What the collection then carries the two attributes at, which is what the rule is read
    /// against.
    server_enabled: &'static str,
    hsts: &'static str,
}

/// The legs, in the order one scenario walks them: the values the collection carries, a write
/// of both attributes, another value of the header one, and both written back to what the
/// collection carries them at.
fn legs() -> Vec<Leg> {
    vec![
        Leg {
            case: "nothing written",
            writes: Vec::new(),
            server_enabled: "true",
            hsts: "",
        },
        Leg {
            case: "the server header removed and an HSTS value configured",
            writes: vec![
                (SERVER_ENABLED, "false"),
                (HSTS_VALUE, "max-age=31536000; includeSubDomains"),
            ],
            server_enabled: "false",
            hsts: "max-age=31536000; includeSubDomains",
        },
        Leg {
            case: "the server header allowed again beside another HSTS value",
            writes: vec![(SERVER_ENABLED, "true"), (HSTS_VALUE, "max-age=600")],
            server_enabled: "true",
            hsts: "max-age=600",
        },
        Leg {
            case: "both written back to the values the collection carries",
            writes: vec![(SERVER_ENABLED, "true"), (HSTS_VALUE, "")],
            server_enabled: "true",
            hsts: "",
        },
    ]
}

/// The `Server` header values the rule says travel: the load balancer's own in place of
/// whatever the producer set while the switch allows it, and the producer's own alone once it
/// is removed.
fn expected_server<'a>(leg: &Leg, own: Option<&'a str>) -> Vec<&'a str> {
    if leg.server_enabled.eq_ignore_ascii_case("true") {
        return vec![LOAD_BALANCER_SERVER];
    }
    own.into_iter().collect()
}

/// The `Strict-Transport-Security` values the rule says travel: whatever the producer set,
/// and the configured value beside it, once, where one is configured.
fn expected_hsts<'a>(leg: &'a Leg, own: Option<&'a str>) -> Vec<&'a str> {
    let mut expected: Vec<&str> = own.into_iter().collect();
    if !leg.hsts.is_empty() {
        expected.push(leg.hsts);
    }
    expected
}

/// Everything one deployment of the fixture holds: the address the load balancer published,
/// and the listener whose attributes each leg writes.
struct Deployment {
    dns_name: String,
    listener_arn: String,
}

/// Stand the deployment up: the function, the `lambda` target group it is registered in, the
/// grant that admits the invocation, the listener that forwards to the group on `protocol`:
/// `port` under `certificate_arn` where it has one, and the rule that answers `/generated`
/// with a status of the load balancer's own.
async fn stand_up(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    name: &str,
    protocol: &str,
    port: &str,
    certificate_arn: Option<&str>,
) -> Deployment {
    // The target: a real function, created through Lambda's own API and activated the way
    // every suite that invokes a freshly created function activates one.
    let (status, created) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": 30,
            "Code": { "ZipFile": aws_smithy_types::base64::encode(package()) },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateFunction: expected 201, got {status} {created}"
    );
    let function_arn = created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateFunction: no FunctionArn in {created}"))
        .to_string();
    {
        let state = engine
            .state::<service_com_amazonaws_lambda_awsgirapiservice::state::ComAmazonawsLambdaAwsgirapiserviceState>();
        let mut store = state.lock();
        let past = SystemTime::now() - Duration::from_secs(1);
        for record in store.functions.values_mut() {
            record.active_due = past;
        }
    }

    let (lb_arn, dns_name) = create_load_balancer(router, name).await;

    let mut form = action("CreateTargetGroup");
    form.push(p("Name", &format!("{name}-tg")));
    form.push(p("TargetType", "lambda"));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup CreateTargetGroup: expected 200, got {} body {}",
        reply.status, reply.body
    );
    let tg_arn = reply
        .text("TargetGroupArn")
        .unwrap_or_else(|| panic!("setup CreateTargetGroup: no TargetGroupArn in {}", reply.body));

    // The grant that admits the load balancer's invocation, written through Lambda's own
    // `AddPermission` as a client grants it.
    let (status, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{name}/policy"),
        json!({
            "StatementId": "elbv2-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "elasticloadbalancing.amazonaws.com",
            "SourceArn": tg_arn,
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup AddPermission: expected 201, got {status} {granted}"
    );

    let mut form = action("RegisterTargets");
    form.push(p("TargetGroupArn", &tg_arn));
    form.push(p("Targets.member.1.Id", &function_arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup RegisterTargets: expected 200, got {} body {}",
        reply.status, reply.body
    );

    // The listener forwards to that group by default, and one rule answers a path with a
    // status of the load balancer's OWN — so the same attributes are observed on both kinds
    // of answer.
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &lb_arn));
    form.push(p("Protocol", protocol));
    form.push(p("Port", port));
    if let Some(arn) = certificate_arn {
        form.push(p("Certificates.member.1.CertificateArn", arn));
    }
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", &tg_arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup CreateListener: expected 200, got {} body {}",
        reply.status, reply.body
    );
    let listener_arn = reply
        .text("ListenerArn")
        .unwrap_or_else(|| panic!("setup CreateListener: no ListenerArn in {}", reply.body));

    let mut form = action("CreateRule");
    form.push(p("ListenerArn", &listener_arn));
    form.push(p("Priority", "10"));
    form.push(p("Conditions.member.1.Field", "path-pattern"));
    form.push(p("Conditions.member.1.Values.member.1", "/generated"));
    form.push(p("Actions.member.1.Type", "fixed-response"));
    form.push(p("Actions.member.1.FixedResponseConfig.StatusCode", "200"));
    form.push(p(
        "Actions.member.1.FixedResponseConfig.MessageBody",
        GENERATED_BODY,
    ));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup CreateRule: expected 200, got {} body {}",
        reply.status, reply.body
    );

    // The move to `active` the clock owes the load balancer, placed rather than slept for.
    settle(engine, &lb_arn, SystemTime::now() - Duration::from_secs(1));

    Deployment {
        dns_name,
        listener_arn,
    }
}

/// RULE, over the addressing a client of the published name uses: the listener's attributes
/// decide what the LOAD BALANCER adds to the answer, whatever produced it.
#[tokio::test]
async fn a_listeners_attributes_add_their_headers_to_what_a_target_answered() {
    let (router, engine) = emulator();
    let deployed = stand_up(&router, &engine, FUNCTION, "HTTP", "80", None).await;
    let (dns_name, listener_arn) = (deployed.dns_name, deployed.listener_arn);

    for leg in legs() {
        if !leg.writes.is_empty() {
            modify(&router, leg.case, &listener_arn, &leg.writes).await;
        }
        // What the collection reports is what the answers below are read against: the control
        // plane and the data plane read ONE attribute collection.
        for (key, expected) in [(SERVER_ENABLED, leg.server_enabled), (HSTS_VALUE, leg.hsts)] {
            let reported = described(&router, leg.case, &listener_arn, key).await;
            assert_eq!(
                reported, expected,
                "case {:?}: expected {key} reported at {expected:?}, got {reported:?}",
                leg.case
            );
        }
        for addressing in addressings() {
            let answered = send(&router, &dns_name, addressing.target).await;
            assert_eq!(
                (answered.status, answered.body.as_str()),
                (addressing.status, addressing.body),
                "case {:?} / {:?}: expected ({}, {:?}), got ({}, {:?})",
                leg.case,
                addressing.case,
                addressing.status,
                addressing.body,
                answered.status,
                answered.body
            );
            let server = answered.values("server");
            let expected = expected_server(&leg, addressing.own_server);
            assert_eq!(
                server, expected,
                "case {:?} / {:?}: expected the Server header at {expected:?}, got {server:?}",
                leg.case, addressing.case
            );
            let hsts = answered.values("strict-transport-security");
            let expected = expected_hsts(&leg, addressing.own_hsts);
            assert_eq!(
                hsts, expected,
                "case {:?} / {:?}: expected Strict-Transport-Security at {expected:?}, got \
                 {hsts:?}",
                leg.case, addressing.case
            );
        }
    }
}

/// One answer read off a real TLS connection to the published address: the status line and
/// every header of the response head, parsed as the wire carries them.
fn read_answer(case: &str, raw: &str) -> Answered {
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries no head: {raw:?}"));
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: no status line in {raw:?}"));
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    Answered {
        status,
        headers,
        body: body.to_string(),
    }
}

/// Dial the address the load balancer published, complete a real TLS handshake on it and send
/// one `GET` of `target` — the way a client of an HTTPS listener asks.
async fn https_get(case: &str, published: &str, target: &str) -> Answered {
    let conn = dial(published).await;
    let connector = tokio_rustls::TlsConnector::from(client_config());
    let asked_for = rustls::pki_types::ServerName::from(std::net::Ipv4Addr::LOCALHOST);
    let mut stream = tokio::time::timeout(EXCHANGE_TIMEOUT, connector.connect(asked_for, conn))
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: the handshake did not complete in time"))
        .unwrap_or_else(|error| panic!("case {case:?}: the handshake must complete, got {error}"));
    let request =
        format!("GET {target} HTTP/1.1\r\nHost: {published}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request was not sent: {error}"));
    let mut answer = Vec::new();
    tokio::time::timeout(EXCHANGE_TIMEOUT, stream.read_to_end(&mut answer))
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: the listener did not answer in time"))
        .unwrap_or_else(|error| panic!("case {case:?}: the answer was not read: {error}"));
    read_answer(case, &String::from_utf8_lossy(&answer))
}

/// RULE, over the addressing a client of an HTTPS LISTENER uses: the same attributes decide
/// the headers of the answer a real TLS client reads off the published address, because they
/// are the listener's and not the addressing's.
#[tokio::test]
async fn the_headers_reach_a_tls_client_of_the_published_address() {
    let (router, engine) = emulator();
    // The certificate the listener presents: minted by `rcgen` and brought in through
    // Certificate Manager's own `ImportCertificate`, as a client imports one.
    let minted = mint(&["alb.example.com"]);
    let certificate_arn = import(&router, "the listener's certificate", &minted).await;
    let deployed = stand_up(
        &router,
        &engine,
        "response-header-tls-target",
        "HTTPS",
        "443",
        Some(&certificate_arn),
    )
    .await;
    let (dns_name, listener_arn) = (deployed.dns_name, deployed.listener_arn);

    for leg in legs() {
        if !leg.writes.is_empty() {
            modify(&router, leg.case, &listener_arn, &leg.writes).await;
        }
        for addressing in addressings() {
            let case = format!("{} / {} over TLS", leg.case, addressing.case);
            let answered = https_get(&case, &dns_name, addressing.target).await;
            assert_eq!(
                (answered.status, answered.body.as_str()),
                (addressing.status, addressing.body),
                "case {case:?}: expected ({}, {:?}), got ({}, {:?})",
                addressing.status,
                addressing.body,
                answered.status,
                answered.body
            );
            let server = answered.values("server");
            let expected = expected_server(&leg, addressing.own_server);
            assert_eq!(
                server, expected,
                "case {case:?}: expected the Server header at {expected:?}, got {server:?}"
            );
            let hsts = answered.values("strict-transport-security");
            let expected = expected_hsts(&leg, addressing.own_hsts);
            assert_eq!(
                hsts, expected,
                "case {case:?}: expected Strict-Transport-Security at {expected:?}, got {hsts:?}"
            );
        }
    }
}
