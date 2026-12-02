// SPDX-License-Identifier: CC0-1.0

//! HOW the body of a request an Application Load Balancer forwards to a `lambda` target group
//! reaches the function: as the text it is, or base64-encoded with the flag that says so.
//!
//! The rule under test: **the event a load balancer hands a Lambda target carries the request
//! body as TEXT with `isBase64Encoded` false only where the request states the body is text
//! content and states no transfer encoding over it — every `text/*` type, JSON, JavaScript and
//! XML, and a request stating no content type at all. Every other body — another content type,
//! or text with a `Content-Encoding` applied to it — arrives base64-encoded with
//! `isBase64Encoded` true, so a function decoding by the flag reads exactly the bytes the
//! client sent.**
//!
//! That contract is the Lambda-target event format's own: `isBase64Encoded` is what tells a
//! handler how to read `body`, so the flag and the encoding of `body` have to agree with each
//! other and with what the request said the body was. A handler written against AWS decodes
//! when the flag is set and reads the text when it is not, so a flag that disagrees with the
//! encoding mis-parses — or double-decodes — every request of that class.
//!
//! The rows span what the rule generalises over: each class of text content the catalogue
//! names, a parameterised media type, a type stated in another case, several types outside the
//! catalogue, a transfer encoding over text, bytes no text carries at all, a request stating
//! nothing, and a request with no body. The payload is the SAME bytes in almost every row, so
//! only the headers decide.
//!
//! Every row drives the real wire path: an HTTP request to the name the load balancer publishes
//! carrying no AWS credential, served by a real deployment package created through Lambda's OWN
//! API and run by the Lambda emulator mounted on this suite's engine, which echoes back the
//! event it was handed. Nothing here is read from a record a test invented.

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::alb_data_plane::{create_load_balancer, settle};
use crate::alb_lambda_target_published_address::{activate_functions, lambda, HANDLER, RUNTIME};
use crate::provisioning_loop::{action, call, p};
use crate::target_group_attributes_and_modification::create_target_group;

/// The function the load balancer forwards to, and the load balancer and target group in front
/// of it.
const FUNCTION: &str = "alb-lambda-body-encoding";
const LOAD_BALANCER: &str = "lambda-body-alb";
const TARGET_GROUP: &str = "lambda-body-tg";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern. No IAM is
/// mounted here, so nothing is known about it and nothing is refused for it.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The body every row but the empty one sends: text a client would post as a form, as JSON, or
/// as plain text — the same bytes under every content type, so the headers are what decide.
const PAYLOAD: &str = "name=ada&lang=en";

/// The handler every row runs: it echoes the members of the event that say how the body
/// travelled, so what is asserted is what the FUNCTION was handed.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    headers = event.get("headers") or {}
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps(
            {
                "body": event.get("body"),
                "isBase64Encoded": event.get("isBase64Encoded"),
                "contentType": headers.get("content-type"),
                "contentEncoding": headers.get("content-encoding"),
            }
        ),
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

/// This service and Lambda over ONE shared engine, as `core/router/src/lib.rs` mounts them: the
/// function the load balancer forwards to is run by that Lambda, so the event this suite reads
/// back is the event the data plane built.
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
    (router, engine)
}

/// One request to the name the load balancer published, carrying the bytes and the headers the
/// client sent and no credential.
async fn post(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, String) {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("http://{host}/echo"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the data-plane request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(&response.into_body()).into_owned();
    (status, body)
}

/// One row: the headers the client sends, the bytes it sends, and whether the event must carry
/// the body base64-encoded.
struct Row {
    case: &'static str,
    headers: &'static [(&'static str, &'static str)],
    /// The bytes the client sends, `None` for the row that sends none.
    body: Option<&'static [u8]>,
    encoded: bool,
}

/// The rows, spanning the classification: the text classes, a parameterised type, a type in
/// another case, types outside the catalogue, a transfer encoding over text, bytes no text
/// carries, and requests stating nothing or sending nothing.
fn rows() -> Vec<Row> {
    let text = PAYLOAD.as_bytes();
    vec![
        Row {
            case: "application/json",
            headers: &[("content-type", "application/json")],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "text/plain",
            headers: &[("content-type", "text/plain")],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "text/html",
            headers: &[("content-type", "text/html")],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "application/xml",
            headers: &[("content-type", "application/xml")],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "application/javascript",
            headers: &[("content-type", "application/javascript")],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "a charset parameter decides nothing",
            headers: &[("content-type", "application/json; charset=utf-8")],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "a content type stated in another case",
            headers: &[("content-type", "TEXT/Plain")],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "no content type at all",
            headers: &[],
            body: Some(text),
            encoded: false,
        },
        Row {
            case: "no body at all",
            headers: &[],
            body: None,
            encoded: false,
        },
        Row {
            case: "application/x-www-form-urlencoded",
            headers: &[("content-type", "application/x-www-form-urlencoded")],
            body: Some(text),
            encoded: true,
        },
        Row {
            case: "application/octet-stream",
            headers: &[("content-type", "application/octet-stream")],
            body: Some(text),
            encoded: true,
        },
        Row {
            case: "image/png",
            headers: &[("content-type", "image/png")],
            body: Some(text),
            encoded: true,
        },
        Row {
            case: "text with a transfer encoding applied to it",
            headers: &[("content-type", "text/plain"), ("content-encoding", "gzip")],
            body: Some(text),
            encoded: true,
        },
        Row {
            case: "bytes no text carries, under a text content type",
            headers: &[("content-type", "text/plain")],
            body: Some(&[0xff, 0xfe, 0x00, 0x01]),
            encoded: true,
        },
    ]
}

/// RULE: `isBase64Encoded` and the encoding of `body` in the event a Lambda target is handed
/// follow what the request said the body IS — text content with no transfer encoding travels as
/// text, and everything else base64-encoded.
#[tokio::test]
async fn a_lambda_target_event_encodes_the_body_by_the_content_it_is_stated_to_be() {
    let (router, engine) = emulator();

    // The function the load balancer forwards to, created through Lambda's own API.
    let (status, created) = lambda(
        &router,
        "POST",
        "/2015-03-31/functions",
        json!({
            "FunctionName": FUNCTION,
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
    // The activation span Lambda owes a freshly created function, placed rather than slept for.
    activate_functions(&engine);

    // The load balancer, the `lambda` target group, the grant that admits the invocation and
    // the registration it admits, then the listener that forwards to the group.
    let (lb_arn, published) = create_load_balancer(&router, LOAD_BALANCER).await;
    let group = create_target_group(&router, TARGET_GROUP, &[("TargetType", "lambda")]).await;

    let (status, granted) = lambda(
        &router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        json!({
            "StatementId": "elbv2-invoke",
            "Action": "lambda:InvokeFunction",
            "Principal": "elasticloadbalancing.amazonaws.com",
            "SourceArn": group,
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup AddPermission: expected 201, got {status} {granted}"
    );

    let mut form = action("RegisterTargets");
    form.push(p("TargetGroupArn", &group));
    form.push(p("Targets.member.1.Id", &function_arn));
    let reply = call(&router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup RegisterTargets: expected 200, got {} body {}",
        reply.status, reply.body
    );

    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", &lb_arn));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", &group));
    let reply = call(&router, &form).await;
    assert_eq!(
        reply.status, 200,
        "setup CreateListener: expected 200, got {} body {}",
        reply.status, reply.body
    );

    // The move to `active` the clock owes the load balancer, placed rather than slept for.
    settle(&engine, &lb_arn, SystemTime::now() - Duration::from_secs(1));

    for row in rows() {
        let sent = row.body.unwrap_or_default();
        let (status, answered) = post(&router, &published, "POST", row.headers, sent).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the function's own 200, got {status} with body {answered:?}",
            row.case
        );
        let event: Value = serde_json::from_str(&answered).unwrap_or_else(|error| {
            panic!("case {:?}: the echoed event is JSON: {error} in {answered:?}", row.case)
        });
        let flag = event.get("isBase64Encoded").and_then(Value::as_bool);
        assert_eq!(
            flag,
            Some(row.encoded),
            "case {:?}: expected isBase64Encoded {}, got {flag:?} in {event}",
            row.case,
            row.encoded
        );
        // And `body` carries exactly the bytes the client sent, read the way the flag says.
        let carried = event.get("body").and_then(Value::as_str).unwrap_or_default();
        let bytes = if row.encoded {
            aws_smithy_types::base64::decode(carried).unwrap_or_else(|error| {
                panic!(
                    "case {:?}: the body must be base64 when the flag is set: {error} in \
                     {carried:?}",
                    row.case
                )
            })
        } else {
            carried.as_bytes().to_vec()
        };
        assert_eq!(
            bytes, sent,
            "case {:?}: expected the bytes the client sent, got {bytes:?} from {carried:?}",
            row.case
        );
    }
}
