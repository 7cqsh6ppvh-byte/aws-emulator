// SPDX-License-Identifier: CC0-1.0

//! A Cases case event reaches the SQS target of its EventBridge rule on a router that
//! VERIFIES request signatures — the configuration the emulator serves traffic in.
//!
//! The RULE under test: **a Cases domain whose case event configuration is ENABLED
//! announces every change of one of its cases once onto the account's default EventBridge
//! bus, as `source` `aws.cases` with the `detail-type` `Amazon Connect Cases Change`,
//! carrying the DOMAIN's ARN and the CASE's ARN in `resources` and a `detail` naming the
//! change's `eventType`, the domain and the `case` — its identifiers, its template and the
//! field values the configuration includes, keyed by field id; a rule whose `EventPattern`
//! matches that envelope delivers it to that rule's targets, and a domain whose
//! configuration is disabled announces nothing.**
//! Sources: `PutCaseEventConfiguration` and
//! `smithy_query(query="shape",shape="CaseEventIncludedData")` for what the configuration
//! says is published, and `PutTargets` for the grant a queue target needs ("for Lambda
//! functions, Amazon SNS topics and Amazon SQS queues, EventBridge relies on
//! resource-based policies").
//!
//! The crate-local suite of `service-com-amazonaws-connectcases-amazonconnectcases`
//! (`tests/all/case_event_stream.rs`) pins the rule over three services mounted alone with
//! request authentication OFF. This suite adds the axis that one cannot see: every call
//! below is signed with the keys this process publishes once authentication is on — and so
//! is the publication Cases makes THROUGH THE EMULATOR'S OWN CALLBACK, which a router that
//! authenticates every request has to accept before EventBridge ever sees the event — and
//! the whole emulator is assembled, so the event travels the same route a client's does.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on an explicitly sized thread.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above the size `boot_serve.rs` uses: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call is signed for and addressed in, and so the `region` the envelope
/// must report.
const REGION: &str = "us-west-2";

/// The `source`, the `detail-type` and the `eventType` a created case is announced under,
/// spelled out here rather than imported, so a wrong constant in the implementation cannot
/// make this suite pass.
const SOURCE: &str = "aws.cases";
const DETAIL_TYPE: &str = "Amazon Connect Cases Change";
const CASE_CREATED: &str = "CASE.CREATED";

/// The service principal EventBridge delivers to an SQS target as, which the queue's own
/// policy has to allow the send for.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// How long the suite waits for the publication and its delivery before giving up, and how
/// often it looks meanwhile. Generous: what is asserted is that the envelope arrives at
/// all, never how fast the host runs.
const DELIVERY_WAIT: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How long the NEGATIVE half keeps looking at the queue before concluding that a case
/// created in a domain whose stream is disabled was delivered nowhere. A bound on an
/// absence, so it is the one span a slow host may spend without changing the verdict: the
/// positive half proves the same wiring delivers in a fraction of it.
const WITHHELD_WINDOW: Duration = Duration::from_secs(5);

/// The key pair this process publishes once request authentication is on, which every call
/// below is signed with.
struct Signer {
    key_id: String,
    secret: String,
}

impl Signer {
    /// Sign `request` for `signing_name` in [`REGION`], in the `Authorization` header an SDK
    /// request carries.
    fn sign(
        &self,
        mut request: http::Request<Vec<u8>>,
        signing_name: &str,
    ) -> http::Request<Vec<u8>> {
        let identity = Credentials::new(&self.key_id, &self.secret, None, None, "test").into();
        let params = SigningParams::builder()
            .identity(&identity)
            .region(REGION)
            .name(signing_name)
            .time(SystemTime::now())
            .settings(SigningSettings::default())
            .build()
            .expect("the signing parameters are complete")
            .into();
        let (method, uri) = (request.method().to_string(), request.uri().to_string());
        let headers: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().expect("a text header").to_string(),
                )
            })
            .collect();
        let signable = SignableRequest::new(
            &method,
            &uri,
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::Bytes(request.body()),
        )
        .expect("the request is signable");
        let (instructions, _) = sign(signable, &params)
            .expect("the request signs")
            .into_parts();
        instructions.apply_to_request_http1x(&mut request);
        request
    }
}

/// One request as this suite sends it: the service whose signing name routes and signs it,
/// the method and path it is addressed to, its content type, the `X-Amz-Target` an RPC
/// protocol carries, and its body.
struct Call<'a> {
    signing_name: &'a str,
    method: &'a str,
    path: &'a str,
    content_type: &'a str,
    target: Option<&'a str>,
    body: Vec<u8>,
}

/// One SIGNED request, answering the HTTP status and the body bytes as answered.
async fn call(router: &MultiServiceRouter, signer: &Signer, sent: Call<'_>) -> (u16, Vec<u8>) {
    let Call {
        signing_name,
        method,
        path,
        content_type,
        target,
        body,
    } = sent;
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("content-type", content_type);
    if let Some(target) = target {
        builder = builder.header("x-amz-target", target);
    }
    let built = builder.body(body).expect("the test request is well formed");
    let signed = signer.sign(built, signing_name);
    let (parts, payload) = signed.into_parts();
    let request = http::Request::from_parts(parts, bytes::Bytes::from(payload));
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.body().to_vec())
}

/// One `X-Amz-Target` RPC call, requiring a 200 and answering the parsed body.
async fn rpc(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> Value {
    let (status, payload) = call(
        router,
        signer,
        Call {
            signing_name,
            method: "POST",
            path: "/",
            content_type,
            target: Some(target),
            body: body.to_string().into_bytes(),
        },
    )
    .await;
    let parsed: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {parsed}"
    );
    parsed
}

/// One EventBridge call (`awsJson1_1`).
async fn events(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        signer,
        case,
        "events",
        "application/x-amz-json-1.1",
        &format!("AWSEvents.{operation}"),
        body,
    )
    .await
}

/// One Amazon SQS call (`awsJson1_0`).
async fn sqs(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        signer,
        case,
        "sqs",
        "application/x-amz-json-1.0",
        &format!("AmazonSQS.{operation}"),
        body,
    )
    .await
}

/// One Cases call over its `restJson1` wire, requiring a success and answering the parsed
/// body.
async fn cases(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    method: &str,
    path: &str,
    body: &Value,
) -> Value {
    let (status, payload) = call(
        router,
        signer,
        Call {
            signing_name: "cases",
            method,
            path,
            content_type: "application/json",
            target: None,
            body: body.to_string().into_bytes(),
        },
    )
    .await;
    let parsed: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    assert!(
        (200..300).contains(&status),
        "case {case:?}: expected a success from Cases {method} {path}, got {status} with \
         {parsed}"
    );
    parsed
}

/// A string member of a response, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// A queue a rule can target: its url and the ARN a rule names it by, with its own policy
/// allowing EventBridge the send.
async fn given_target_queue(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    name: &str,
) -> (String, String) {
    let created = sqs(
        router,
        signer,
        case,
        "CreateQueue",
        &json!({"QueueName": name}),
    )
    .await;
    let url = member(case, &created, "/QueueUrl");
    let attributes = sqs(
        router,
        signer,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let arn = member(case, &attributes, "/Attributes/QueueArn");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridgeDelivery",
            "Effect": "Allow",
            "Principal": {"Service": EVENTS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs(
        router,
        signer,
        case,
        "SetQueueAttributes",
        &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
    )
    .await;
    (url, arn)
}

/// A Cases domain with one custom field and one template, and the case event configuration
/// `configuration`, answered as `(domainId, templateId, fieldId)`.
async fn given_domain(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    name: &str,
    configuration: &Value,
) -> (String, String, String) {
    let created = cases(
        router,
        signer,
        case,
        "POST",
        "/domains",
        &json!({"name": name}),
    )
    .await;
    let domain_id = member(case, &created, "/domainId");
    let field = cases(
        router,
        signer,
        case,
        "POST",
        &format!("/domains/{domain_id}/fields"),
        &json!({"name": "note", "type": "Text"}),
    )
    .await;
    let field_id = member(case, &field, "/fieldId");
    let template = cases(
        router,
        signer,
        case,
        "POST",
        &format!("/domains/{domain_id}/templates"),
        &json!({"name": format!("{name}-template")}),
    )
    .await;
    let template_id = member(case, &template, "/templateId");
    cases(
        router,
        signer,
        case,
        "PUT",
        &format!("/domains/{domain_id}/case-event-configuration"),
        &json!({"eventBridge": configuration}),
    )
    .await;
    (domain_id, template_id, field_id)
}

/// `CreateCase` with a title and a value for the domain's custom field, as
/// `(caseId, caseArn)`.
async fn given_case(
    router: &MultiServiceRouter,
    signer: &Signer,
    case: &str,
    domain_id: &str,
    template_id: &str,
    field_id: &str,
    note: &str,
) -> (String, String) {
    let created = cases(
        router,
        signer,
        case,
        "POST",
        &format!("/domains/{domain_id}/cases"),
        &json!({
            "templateId": template_id,
            "fields": [
                {"id": "title", "value": {"stringValue": "a customer issue"}},
                {"id": field_id, "value": {"stringValue": note}},
            ],
        }),
    )
    .await;
    (
        member(case, &created, "/caseId"),
        member(case, &created, "/caseArn"),
    )
}

/// Receive everything waiting on the queue at `url` and delete it; answers the parsed
/// envelopes its message bodies carried.
async fn drain(router: &MultiServiceRouter, signer: &Signer, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        signer,
        case,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let mut envelopes: Vec<Value> = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                signer,
                case,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": handle}),
            )
            .await;
        }
        envelopes.push(
            serde_json::from_str::<Value>(message["Body"].as_str().unwrap_or_default())
                .unwrap_or(Value::Null),
        );
    }
    envelopes
}

/// The configuration enabling the stream and naming `fields` as the case data to include.
fn enabled_for(fields: &[&str]) -> Value {
    let named: Vec<Value> = fields.iter().map(|id| json!({"id": id})).collect();
    json!({
        "enabled": true,
        "includedData": {"caseData": {"fields": named}},
    })
}

/// The ARN of the Cases domain `domain_id`, which is what the envelope names in `resources`
/// and what a rule scoped to one domain's case events filters on.
fn domain_arn(domain_id: &str) -> String {
    format!(
        "arn:aws:cases:{REGION}:{}:domain/{domain_id}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// RULE: on a router that verifies request signatures, a case created in a domain whose
/// case event configuration is enabled is published onto the default event bus as
/// `aws.cases` / `Amazon Connect Cases Change`, naming the DOMAIN's and the CASE's ARNs in
/// `resources` and the change, the domain and the case with its configured field values in
/// `detail`, so a rule whose pattern matches it delivers it to the rule's SQS target —
/// while a case created in a domain whose configuration is disabled is delivered nowhere.
#[test]
fn a_case_event_reaches_its_rule_s_queue_on_an_authenticating_router() {
    std::thread::Builder::new()
        .name("connectcases-case-event-authenticated".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(drive());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

/// The whole assembled emulator, driven once: the enabled domain's case announced, and the
/// disabled domain's case announced nowhere.
async fn drive() {
    let case = "a created case on the assembled router";
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    // The whole suite runs with request authentication ON, as the emulator serves traffic.
    router.set_request_authentication(true);
    let published = ::emulator_server::SigV4Authenticator::minted_credentials()
        .expect("turning authentication on publishes this process's keys");
    let signer = Signer {
        key_id: published.access_key_id.clone(),
        secret: published.secret_access_key.clone(),
    };

    let (url, queue_arn) = given_target_queue(&router, &signer, case, "case-events").await;
    // Both domains, and the rule a client scoping its automation to their case events
    // writes: the pair of `source` and `detail-type` the stream is, filtered down to the
    // domains whose events it wants. The rule exists before either case does, which is how
    // a client subscribes to a domain's stream.
    let (quiet_domain, quiet_template, quiet_field) = given_domain(
        &router,
        &signer,
        case,
        "quiet-domain",
        &json!({"enabled": false}),
    )
    .await;
    let (domain_id, template_id, field_id) = given_domain(
        &router,
        &signer,
        case,
        "announcing-domain",
        &enabled_for(&["title"]),
    )
    .await;
    events(
        &router,
        &signer,
        case,
        "PutRule",
        &json!({
            "Name": "case-events-rule",
            "EventPattern": json!({
                "source": [SOURCE],
                "detail-type": [DETAIL_TYPE],
                "resources": [domain_arn(&quiet_domain), domain_arn(&domain_id)],
            })
            .to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    let targeted = events(
        &router,
        &signer,
        case,
        "PutTargets",
        &json!({
            "Rule": "case-events-rule",
            "Targets": [{"Id": "q", "Arn": &queue_arn}],
        }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be accepted, got {targeted}"
    );

    // The NEGATIVE half: a domain whose stream is disabled announces nothing, however long
    // the queue is watched.
    let (quiet_case, _) = given_case(
        &router,
        &signer,
        case,
        &quiet_domain,
        &quiet_template,
        &quiet_field,
        "a note nobody hears about",
    )
    .await;
    let watching = Instant::now();
    while watching.elapsed() < WITHHELD_WINDOW {
        let withheld = drain(&router, &signer, case, &url).await;
        assert!(
            withheld.is_empty(),
            "case {case:?}: a case created in a domain whose stream is disabled must be \
             announced nowhere, got {withheld:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }

    // The POSITIVE half: the same create in the domain whose stream is enabled.
    let (case_id, case_arn) = given_case(
        &router,
        &signer,
        case,
        &domain_id,
        &template_id,
        &field_id,
        "a note the stream carries nothing of",
    )
    .await;

    let started = Instant::now();
    let mut held: Vec<Value> = Vec::new();
    while started.elapsed() < DELIVERY_WAIT && held.is_empty() {
        held.extend(drain(&router, &signer, case, &url).await);
        if held.is_empty() {
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: expected exactly one announcement for the case {case_id} on {url}, \
         got {held:?}"
    );
    let envelope = held[0].clone();
    for (pointer, expected) in [
        ("/source", json!(SOURCE)),
        ("/detail-type", json!(DETAIL_TYPE)),
        ("/region", json!(REGION)),
        ("/account", json!(engine::EMULATOR_ACCOUNT_ID)),
        ("/resources", json!([domain_arn(&domain_id), &case_arn])),
        ("/detail/eventType", json!(CASE_CREATED)),
        ("/detail/domainId", json!(&domain_id)),
        ("/detail/domainArn", json!(domain_arn(&domain_id))),
        ("/detail/case/caseId", json!(&case_id)),
        ("/detail/case/caseArn", json!(&case_arn)),
        ("/detail/case/templateId", json!(&template_id)),
        (
            "/detail/case/fields",
            json!({"title": {"value": {"stringValue": "a customer issue"}}}),
        ),
    ] {
        let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} to be {expected}, got {actual} in {envelope}"
        );
    }
    // The case created in the quiet domain is announced by nothing, including the rule that
    // just delivered its sibling.
    assert!(
        !envelope.to_string().contains(&quiet_case),
        "case {case:?}: the disabled domain's case {quiet_case} must appear in no \
         announcement, got {envelope}"
    );
}
