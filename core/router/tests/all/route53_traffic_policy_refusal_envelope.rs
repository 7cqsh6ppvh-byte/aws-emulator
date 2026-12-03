// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack REPORTS when Amazon Route 53 refuses the traffic policy
//! document an `AWS::Route53::TrafficPolicy` declares.
//!
//! The rule under test: **a resource whose owning service refused the call fails with that
//! service's own message wrapped in the envelope its PROVIDER's SDK raises — and for this
//! type's provider that envelope names the operation the refused call made and the error code
//! it was refused with, semicolon-separated, with no attempt count after it.** So the
//! resource's `CREATE_FAILED` reason reads
//! `Resource handler returned message: "<Route 53's sentence> (Service: Route 53; Operation:
//! <the call>; Status Code: <the status>; Error Code: <the code>; Request ID: <this call's
//! id>)" (RequestToken: <this request's token>, HandlerErrorCode: <the class>)`. Only the two
//! identifiers vary per call; everything around them is fixed.
//!
//! Two crates have to agree for that to hold — Route 53 words the sentence and the code,
//! CloudFormation's provider wraps them — so the suite lives here rather than in either crate.
//!
//! The rows differ along what the rule generalises over: WHICH constraint of the document
//! format the declaration broke (an entry point that resolves to nothing, through either of
//! the two members that can carry one, and a record type the format does not accept) and how
//! the template declared the document (as a JSON document, and as the text of one). Every row
//! is refused with the one error code that class of fault carries, so every row must report
//! the SAME envelope around its own sentence.
//!
//! The positive control is the other half of it: a declaration Route 53 ACCEPTS reaches
//! `CREATE_COMPLETE` and leaves a policy that service serves, so the reason under test belongs
//! to the refusal and not to deploying this type at all.
//!
//! Every wait here is a wait on the CONDITION — the stack settling — polled up to a generous
//! deadline, so no row's outcome depends on how fast this host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`).
use super::query_wire::{element, elements, form_encode, is_minted_uuid, opt_element};

/// How long a row looks for its stack to SETTLE — to report a status that is not a transition
/// — before the suite calls it a failure. Many times the clock-owed spans a stack has of its
/// own, so what decides a row is the status the stack reaches; the deadline is only here so a
/// failure is a failure rather than a hang.
const SETTLED_BY: Duration = Duration::from_secs(30);

/// How long a poll waits before it looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The format version the "Traffic Policy Document Format" reference fixes, which every
/// document below declares (`service_..._route53_...::state::TRAFFIC_POLICY_FORMAT_VERSION`).
const FORMAT_VERSION: &str = "2015-10-01";

/// The modelled error Route 53 refuses a document the format does not define with:
/// `CreateTrafficPolicy` binds `InvalidTrafficPolicyDocument` with `httpError` 400
/// (smithy_query(query="operation",operation="CreateTrafficPolicy")).
const DOCUMENT_ERROR: &str = "InvalidTrafficPolicyDocument";

/// The `HandlerErrorCode` a refusal of the REQUEST is reported under, which is the class a
/// service's validation refusal falls in.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request. The signature is never checked: this router runs with request
/// authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Read one Route 53 resource over its restXml wire, signed for `region`.
async fn route53(router: &MultiServiceRouter, region: &str, uri: &str) -> (u16, String) {
    let request = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", format!("route53.{region}.amazonaws.com"))
        .header("content-type", "application/xml")
        .header("authorization", authorization("route53", region))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Look again until `stack` reports a status that is not a transition, and answer the
/// `DescribeStacks` document it last reported. Waits on that CONDITION rather than on a span.
async fn settled_stack(router: &MultiServiceRouter, region: &str, stack: &str) -> String {
    let giving_up_at = Instant::now() + SETTLED_BY;
    loop {
        let (status, described) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "stack {stack:?}: expected HTTP 200 from DescribeStacks, got {status} with body \
             {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") || Instant::now() >= giving_up_at {
            return described;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The template one row deploys: one `AWS::Route53::TrafficPolicy` carrying `document` as its
/// declared `Document`, which a row states either as a JSON document or as the text of one.
fn template(name: &str, document: serde_json::Value) -> String {
    json!({
        "Resources": {
            "Policy": {
                "Type": "AWS::Route53::TrafficPolicy",
                "Properties": { "Name": name, "Document": document }
            }
        }
    })
    .to_string()
}

/// A document whose `StartEndpoint` names an endpoint it does not declare.
fn unresolved_start_endpoint(record_type: &str) -> serde_json::Value {
    json!({
        "AWSPolicyFormatVersion": FORMAT_VERSION,
        "RecordType": record_type,
        "StartEndpoint": "missing",
        "Endpoints": { "main": { "Type": "value", "Value": "192.0.2.10" } }
    })
}

/// A document whose `StartRule` names a rule it does not declare.
fn unresolved_start_rule(record_type: &str) -> serde_json::Value {
    json!({
        "AWSPolicyFormatVersion": FORMAT_VERSION,
        "RecordType": record_type,
        "StartRule": "switch",
        "Endpoints": { "main": { "Type": "value", "Value": "192.0.2.11" } }
    })
}

/// A document the format DOES define: the positive control's.
fn resolvable_document() -> serde_json::Value {
    json!({
        "AWSPolicyFormatVersion": FORMAT_VERSION,
        "RecordType": "A",
        "StartEndpoint": "main",
        "Endpoints": { "main": { "Type": "value", "Value": "192.0.2.12" } }
    })
}

/// One row: the declaration to deploy, and the sentence Route 53's own refusal of it carries.
struct Row {
    case: &'static str,
    region: &'static str,
    document: fn() -> serde_json::Value,
    /// Whether the template states the document as TEXT rather than as a JSON document.
    as_text: bool,
    sentence: &'static str,
    /// The values this row's document carries that the refusal must NOT quote back: the
    /// caller's own text, which is the half AWS's sentence for this class states nothing of.
    unquoted: &'static [&'static str],
}

/// The sentence a document whose entry point resolves to nothing is refused with — the
/// constraint stated, with no part of the document quoted back.
const NO_START_REFERENCE: &str = "No start reference was found.";

/// The sentence a document that declares no record type the service supports is refused with.
const RECORD_TYPE: &str = "Policy RecordType is missing or not supported.";

#[tokio::test]
async fn a_refused_traffic_policy_document_reports_the_providers_own_sdk_envelope() {
    let rows: &[Row] = &[
        Row {
            case: "a StartEndpoint that resolves to nothing, declared as a JSON document",
            region: "us-east-2",
            document: || unresolved_start_endpoint("A"),
            as_text: false,
            sentence: NO_START_REFERENCE,
            unquoted: &["missing"],
        },
        Row {
            case: "a StartRule that resolves to nothing, declared as the TEXT of a document",
            region: "eu-west-1",
            document: || unresolved_start_rule("AAAA"),
            as_text: true,
            sentence: NO_START_REFERENCE,
            unquoted: &["switch"],
        },
        Row {
            case: "a record type the document format does not accept",
            region: "us-east-2",
            document: || {
                json!({
                    "AWSPolicyFormatVersion": FORMAT_VERSION,
                    "RecordType": "NOTATYPE",
                    "StartEndpoint": "main",
                    "Endpoints": { "main": { "Type": "value", "Value": "192.0.2.13" } }
                })
            },
            as_text: false,
            sentence: RECORD_TYPE,
            unquoted: &["NOTATYPE"],
        },
    ];

    let router = build_router();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let stack_name = format!("route53-policy-refused-{index}");
        let declared = (row.document)();
        let declared = if row.as_text {
            serde_json::Value::String(declared.to_string())
        } else {
            declared
        };
        let body = template(&format!("cfn-refused-{index}"), declared);

        let (status, created) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[("StackName", &stack_name), ("TemplateBody", &body)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack — the template is valid, the \
             document is Route 53's to judge — got {status} with body {created}"
        );

        let described = settled_stack(&router, region, &stack_name).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the create to roll back, got {described}"
        );

        let (status, events) = cloudformation(
            &router,
            region,
            "DescribeStackEvents",
            &[("StackName", &stack_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackEvents, got {status} with body \
             {events}"
        );
        let reasons = elements(&events, "ResourceStatusReason");
        let reason = reasons
            .iter()
            .find(|reason| reason.contains(row.sentence))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected an event carrying Route 53's own refusal of the \
                     document ({:?}), got {reasons:?}",
                    row.sentence
                )
            });

        // Everything up to this call's own id is fixed text: the sentence Route 53 worded, and
        // the envelope naming the service, the call, the status and the error code.
        let head = format!(
            "Resource handler returned message: \"{} (Service: Route 53; Operation: \
             CreateTrafficPolicy; Status Code: 400; Error Code: {DOCUMENT_ERROR}; Request ID: ",
            row.sentence
        );
        let rest = reason.strip_prefix(&head).unwrap_or_else(|| {
            panic!("case {case:?}: expected the reason to open {head:?}, got {reason:?}")
        });
        // ...and what follows it is this call's id, then the handler envelope's own tail,
        // carrying the token of the resource request and the class the refusal falls in.
        let (request_id, tail) = rest.split_once(')').unwrap_or_else(|| {
            panic!("case {case:?}: expected the envelope to close, got {reason:?}")
        });
        assert!(
            is_minted_uuid(request_id),
            "case {case:?}: expected the stated request id to be a minted uuid, got \
             {request_id:?}"
        );
        let token = tail
            .strip_prefix("\" (RequestToken: ")
            .and_then(|tail| tail.strip_suffix(&format!(", HandlerErrorCode: {INVALID_REQUEST})")))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the reason to close with the request token and \
                     HandlerErrorCode {INVALID_REQUEST}, got {reason:?}"
                )
            });
        assert!(
            is_minted_uuid(token),
            "case {case:?}: expected the stated request token to be a minted uuid, got {token:?}"
        );
        // This provider's SDK counts no attempts, and the refusal quotes no part of the
        // document the template declared.
        for absent in ["SDK Attempt Count"].iter().chain(row.unquoted) {
            assert!(
                !reason.contains(absent),
                "case {case:?}: the reason must not carry {absent:?}, got {reason:?}"
            );
        }

        // ...and nothing was created: the account holds no traffic policy from this stack.
        let (status, listed) = route53(&router, region, "/2013-04-01/trafficpolicies").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from ListTrafficPolicies, got {status} with body \
             {listed}"
        );
        assert!(
            elements(&listed, "TrafficPolicyId").is_empty(),
            "case {case:?}: expected no traffic policy to have been created, got {listed}"
        );
    }

    // The positive control: the SAME type, with a document Route 53 accepts, reaches
    // CREATE_COMPLETE and leaves a policy that service serves.
    let region = rows[0].region;
    let stack_name = "route53-policy-accepted";
    let body = template("cfn-accepted", resolvable_document());
    let (status, created) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[("StackName", stack_name), ("TemplateBody", &body)],
    )
    .await;
    assert_eq!(
        status, 200,
        "the control stack must be accepted, got {status} with body {created}"
    );
    let described = settled_stack(&router, region, stack_name).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "the control stack must reach CREATE_COMPLETE, got {described}"
    );
    let (status, listed) = route53(&router, region, "/2013-04-01/trafficpolicies").await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from ListTrafficPolicies, got {status} with body {listed}"
    );
    assert_eq!(
        element(&listed, "Name"),
        "cfn-accepted",
        "the control stack's policy must be the one Route 53 holds, got {listed}"
    );
}
