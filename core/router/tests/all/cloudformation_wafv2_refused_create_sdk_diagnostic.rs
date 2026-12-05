// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack reports on the event of an `AWS::WAFv2::*` resource whose
//! provider had its call to AWS WAF refused — end to end, over the two crates.
//!
//! RULE under test: **a resource provider reports a refused downstream call as the exception
//! its own AWS SDK raised — the owning service's own message, then `(Service: <the name that
//! SDK client reports the service under>, Status Code: <the status that service answered>,
//! Request ID: <the id of the call>) (SDK Attempt Count: <how many attempts that SDK made>)`
//! — and CloudFormation quotes that whole exception in the failed resource's
//! `ResourceStatusReason`: `Resource handler returned message: "<the exception>"
//! (RequestToken: <the resource request's token>, HandlerErrorCode: <the class the refusal
//! falls in>)`. That holds for EVERY service a provider calls, so a service whose SDK name
//! and diagnostic shape the emulator does not record reports a truncated reason.**
//!
//! Why it matters: a client classifies a rolled-back deployment by parsing that reason. With
//! the clause missing it cannot tell WHICH service refused the call, with what HTTP status, or
//! which call to correlate in logs, so it cannot separate a 4xx declaration fault from a
//! retryable 5xx and has no request id to escalate with.
//!
//! The rows differ along what the rule generalises over: WHICH call of that service the
//! provider made and so which of its resource types failed (`CreateWebACL`,
//! `CreateRuleGroup`, `CreateIPSet`), WHICH value the declaration was refused for (a
//! duplicated rule priority, a capacity below what the rules cost, an address outside the
//! CIDR notation) and the Region the stack deploys in. Two rows declare the same kind of fault
//! at a DIFFERENT duplicated priority, because the value the message names comes from the
//! declaration rather than from a constant. The control row declares a web ACL whose rules
//! carry distinct priorities: nothing refuses it, so no resource reports a failure at all and
//! the priorities read back through `GetWebACL`.
//!
//! What each row EXPECTS is read from AWS WAF itself: the suite makes the same refused call
//! against that service directly, in a Region no row deploys in, and composes the reason out
//! of the status, the code and the message IT answered — so no sentence, status or class is
//! restated here from a recording. The three per-run values the reason carries (the id of the
//! call, the token of the resource request and the attempt count) are asserted by FORM.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module."
use super::query_wire::{element, elements, form_encode, is_minted_uuid, members_of, opt_element};
// The ONE reader of the envelope CloudFormation quotes a provider's answer in, which this
// crate already holds: a suite that writes its own drifts from the others.
use crate::cloudformation_provisions_cleanroomsml_training_datasets::quoted_and_class;

/// The API version CloudFormation's model declares (`version: 2010-05-15`), and the awsJson
/// target prefix AWS WAF's does (service shape `AWSWAF_20190729`, `awsJson1_1`).
const CFN_API_VERSION: &str = "2010-05-15";
const WAFV2_TARGET_PREFIX: &str = "AWSWAF_20190729";

/// The name the SDK client of a WAFv2 resource provider reports the called service under,
/// which the clause states: that model's own `sdkId` (`WAFV2`) with only its initial
/// capitalised, which is neither its signing name nor the `cloudFormationName` its resource
/// type names carry (`WAFv2`).
const WAFV2_SDK_SERVICE: &str = "Wafv2";

/// The `Scope` every entity below is created in: "whether this is for a global resource type"
/// — the regional namespace, which is served at every endpoint, so a row may deploy in any
/// Region (`Scope`'s own doc).
const SCOPE_REGIONAL: &str = "REGIONAL";

/// The Region the DIRECT probes are made in, which is never a Region a row deploys in: a
/// probe leaves nothing behind in a deployment's namespace, where an entity name is unique
/// per scope and Region.
const PROBE_REGION: &str = "ap-southeast-2";

/// How long a poll below waits for a stack operation to reach a terminal status: generous, so
/// a loaded host is not what decides the outcome. The span the stack owes for a transition is
/// its own and far shorter.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll below waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in the suites
/// beside this one; the in-process call CloudFormation makes signs its request either way
/// (the credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_wafv2_awswaf_20190729::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, failing the named case unless it
/// answered 200.
async fn cloudformation(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={CFN_API_VERSION}");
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
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {text}"
    );
    text
}

/// Call one AWS WAF operation over the awsJson1_1 wire its model declares, in `region`.
async fn wafv2(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("wafv2.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{WAFV2_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("wafv2", region))
        .body(Bytes::from(
            serde_json::to_vec(request).expect("the request serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The refusal AWS WAF answers for one call: the HTTP status, the error code and the message
/// it worded — the three a resource provider's SDK builds its exception out of.
#[derive(Debug, Clone)]
struct Refusal {
    status: u16,
    code: String,
    message: String,
}

/// Make the same call the provider makes DIRECTLY against AWS WAF, in the probe's Region, and
/// read the refusal it answered.
///
/// This is the probe every row's expectation is computed from, so the assertion below is about
/// the RELAY and not about either service's wording.
async fn refused(router: &MultiServiceRouter, case: &str, row: &Row) -> Refusal {
    let request = row.properties(&format!("wafv2-sdk-probe-{}", row.logical_id));
    let (status, body) = wafv2(router, PROBE_REGION, row.create, &request).await;
    assert!(
        !(200..300).contains(&status),
        "case {case:?}: {} must be refused for this suite to have anything to relay, got \
         {status} with body {body}",
        row.create
    );
    // An awsJson error answer names the error shape in `__type` and words its sentence under
    // `message` — the member `WAFInvalidParameterException` declares — where the shapes of
    // this service that declare it capitalised carry it under `Message`.
    let message = body
        .get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let code = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    Refusal {
        status,
        code,
        message,
    }
}

/// One rule, as a web ACL and a rule group alike declare one: a geographic match that costs
/// one capacity unit, counted rather than acted on, at `priority`.
///
/// `Rule` requires a `Name`, a `Priority`, a `Statement` and a `VisibilityConfig`, and a rule
/// whose statement references no rule group states an `Action`
/// (`smithy_query(query="shape",shape="Rule")`).
fn counting_rule(name: &str, priority: u32) -> Value {
    json!({
        "Name": name,
        "Priority": priority,
        "Action": { "Count": {} },
        "Statement": { "GeoMatchStatement": { "CountryCodes": ["US"] } },
        "VisibilityConfig": {
            "SampledRequestsEnabled": true,
            "CloudWatchMetricsEnabled": true,
            "MetricName": name
        }
    })
}

/// The visibility settings every entity below declares, which each create requires.
fn visibility(metric: &str) -> Value {
    json!({
        "SampledRequestsEnabled": true,
        "CloudWatchMetricsEnabled": true,
        "MetricName": metric
    })
}

/// WHAT a row declares, which decides the call its provider makes and the value AWS WAF
/// refuses it for.
#[derive(Debug, Clone, Copy)]
enum Declared {
    /// A web ACL whose `Rules` declare two rules at ONE `Priority`: "the priorities don't need
    /// to be consecutive, but they must all be different" (`Rule$Priority`).
    WebAclDuplicatePriority { priority: u32 },
    /// A rule group whose declared `Capacity` is below what its rules cost, which is a member
    /// of the request rather than an account quota.
    RuleGroupUnderCapacity { capacity: u32, rules: u32 },
    /// An IP set one of whose `Addresses` is not a CIDR block of the family it declares: "all
    /// addresses must be specified using Classless Inter-Domain Routing (CIDR) notation"
    /// (`IPSet$Addresses`).
    IpSetMalformedAddress { address: &'static str },
}

/// One row: the declaration to deploy, and which of AWS WAF's calls its provider makes.
struct Row {
    case: &'static str,
    /// The Region the stack deploys in, so no row is the only Region exercised.
    region: &'static str,
    /// The logical id the template declares the refused resource under.
    logical_id: &'static str,
    /// The resource type a template spells, and the operation its provider calls.
    resource_type: &'static str,
    create: &'static str,
    /// What the declaration is.
    declared: Declared,
    /// The error code AWS WAF answers for it, which is what decides the class the failure is
    /// filed under — never the message, which a request can influence.
    code: &'static str,
    /// The `HandlerErrorCode` class that code falls in: one of the model's own values, and the
    /// class every refusal of the REQUEST falls in.
    handler_error_code: &'static str,
}

impl Row {
    /// The members the declaration carries, which are also the create's own: these types'
    /// properties ARE their create's members, named identically on both sides, so one document
    /// serves the template and the direct probe.
    fn properties(&self, name: &str) -> Value {
        let mut properties = match self.declared {
            Declared::WebAclDuplicatePriority { priority } => json!({
                "Scope": SCOPE_REGIONAL,
                "DefaultAction": { "Allow": {} },
                "VisibilityConfig": visibility("refusedWebAcl"),
                "Rules": [
                    counting_rule("First", priority),
                    counting_rule("Second", priority)
                ]
            }),
            Declared::RuleGroupUnderCapacity { capacity, rules } => json!({
                "Scope": SCOPE_REGIONAL,
                "Capacity": capacity,
                "VisibilityConfig": visibility("refusedRuleGroup"),
                "Rules": (0..rules)
                    .map(|at| counting_rule(&format!("Priced{at}"), at))
                    .collect::<Vec<Value>>()
            }),
            Declared::IpSetMalformedAddress { address } => json!({
                "Scope": SCOPE_REGIONAL,
                "IPAddressVersion": "IPV4",
                "Addresses": [address]
            }),
        };
        properties["Name"] = Value::String(name.to_string());
        properties
    }
}

const ROWS: &[Row] = &[
    Row {
        case: "a web ACL whose two rules share the lowest priority",
        region: "us-west-2",
        logical_id: "WebAcl",
        resource_type: "AWS::WAFv2::WebACL",
        create: "CreateWebACL",
        declared: Declared::WebAclDuplicatePriority { priority: 0 },
        code: "WAFInvalidParameterException",
        handler_error_code: "InvalidRequest",
    },
    Row {
        case: "a web ACL whose two rules share a higher priority, in another Region",
        region: "eu-central-1",
        logical_id: "WebAcl",
        resource_type: "AWS::WAFv2::WebACL",
        create: "CreateWebACL",
        declared: Declared::WebAclDuplicatePriority { priority: 7 },
        code: "WAFInvalidParameterException",
        handler_error_code: "InvalidRequest",
    },
    Row {
        case: "a rule group declaring less capacity than its rules cost",
        region: "eu-central-1",
        logical_id: "RuleGroup",
        resource_type: "AWS::WAFv2::RuleGroup",
        create: "CreateRuleGroup",
        declared: Declared::RuleGroupUnderCapacity {
            capacity: 1,
            rules: 3,
        },
        code: "WAFInvalidParameterException",
        handler_error_code: "InvalidRequest",
    },
    Row {
        case: "an IP set declaring an address outside the CIDR notation",
        region: "us-west-2",
        logical_id: "Blocked",
        resource_type: "AWS::WAFv2::IPSet",
        create: "CreateIPSet",
        declared: Declared::IpSetMalformedAddress {
            address: "203.0.113.5/40",
        },
        code: "WAFInvalidParameterException",
        handler_error_code: "InvalidRequest",
    },
];

/// The template one row deploys: the one resource whose create AWS WAF refuses.
fn template_of(row: &Row, name: &str) -> String {
    json!({
        "Resources": {
            row.logical_id: {
                "Type": row.resource_type,
                "Properties": row.properties(name)
            }
        }
    })
    .to_string()
}

/// Look again until the stack reaches a status that is not `*_IN_PROGRESS`, and answer the
/// `DescribeStacks` body that reported it.
///
/// The CONDITION is what is waited on, never a fixed time: the span the stack owes is its own,
/// and this only fails where the stack never leaves that status at all.
async fn settled(router: &MultiServiceRouter, case: &str, region: &str, stack_id: &str) -> String {
    let started = Instant::now();
    loop {
        let described =
            cloudformation(router, case, region, "DescribeStacks", &[("StackName", stack_id)])
                .await;
        let status = opt_element(&described, "StackStatus").unwrap_or_default();
        if !status.ends_with("_IN_PROGRESS") {
            return described;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {case:?}: the stack never reached a terminal status, last body {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `ResourceStatusReason` of the event `logical_id` recorded in `resource_status`, or the
/// empty string where the stack recorded none.
async fn event_reason(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    stack_id: &str,
    logical_id: &str,
    resource_status: &str,
) -> String {
    let events = cloudformation(
        router,
        case,
        region,
        "DescribeStackEvents",
        &[("StackName", stack_id)],
    )
    .await;
    members_of(&events)
        .into_iter()
        .filter(|member| {
            elements(member, "LogicalResourceId")
                .first()
                .is_some_and(|id| id == logical_id)
                && elements(member, "ResourceStatus")
                    .first()
                    .is_some_and(|status| status == resource_status)
        })
        .filter_map(|member| elements(member, "ResourceStatusReason").into_iter().next())
        .next()
        .unwrap_or_default()
}

/// RULE: the quoted message is the exception the provider's SDK raised for the refused call —
/// the message AWS WAF worded, then the clause naming that service as its SDK names it, the
/// status it answered, the id of the call and the attempts the SDK made — and nothing else.
///
/// The two per-run values are checked by FORM: the id of the call is an identifier this
/// emulator mints per call, and the attempt count is a number the SDK's retry policy decides.
/// The id of the CALL is answered back here, so the caller can hold it against the token of
/// the resource request, which is a different identifier.
fn asserted_request_id(case: &str, quoted: &str, refusal: &Refusal) -> String {
    let head = format!(
        "{} (Service: {WAFV2_SDK_SERVICE}, Status Code: {}, Request ID: ",
        refusal.message, refusal.status,
    );
    let rest = quoted.strip_prefix(&head).unwrap_or_else(|| {
        panic!("case {case:?}: expected the quoted message to open with {head:?}, got {quoted:?}")
    });
    let (request_id, attempts) = rest.split_once(") (SDK Attempt Count: ").unwrap_or_else(|| {
        panic!("case {case:?}: expected the SDK's attempt count, got {quoted:?}")
    });
    assert!(
        is_minted_uuid(request_id),
        "case {case:?}: expected the id of the call in the form this emulator mints, got \
         {request_id:?}"
    );
    let attempts = attempts.strip_suffix(')').unwrap_or_else(|| {
        panic!("case {case:?}: expected the SDK diagnostic to close the quoted message, got \
                {quoted:?}")
    });
    assert!(
        attempts.parse::<u32>().is_ok_and(|made| made >= 1),
        "case {case:?}: expected how many attempts the SDK made, got {attempts:?}"
    );
    request_id.to_string()
}

#[tokio::test]
async fn a_refused_wafv2_create_reports_that_services_sdk_exception() {
    let router = build_router();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        // What AWS WAF answers for this very call, read from that service.
        let refusal = refused(&router, case, row).await;
        assert_eq!(
            refusal.code, row.code,
            "case {case:?}: expected the error code that decides the class, got {refusal:?}"
        );
        assert!(
            !refusal.message.is_empty(),
            "case {case:?}: AWS WAF must word a message for this suite to have anything to \
             relay, got {refusal:?}"
        );

        let stack_name = format!("wafv2-refused-create-{index}");
        let template = template_of(row, &format!("{stack_name}-entity"));
        let created = cloudformation(
            &router,
            case,
            row.region,
            "CreateStack",
            &[("StackName", &stack_name), ("TemplateBody", &template)],
        )
        .await;
        let stack_id = element(&created, "StackId");

        let described = settled(&router, case, row.region, &stack_id).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the refused stack to roll back, got {described}"
        );

        let reason = event_reason(
            &router,
            case,
            row.region,
            &stack_id,
            row.logical_id,
            "CREATE_FAILED",
        )
        .await;
        assert!(
            !reason.is_empty(),
            "case {case:?}: {} recorded no CREATE_FAILED reason at all",
            row.logical_id
        );
        // Through the crate's one reader of that envelope, which is also what holds the reason
        // to carrying the resource request's `RequestToken` at all.
        let (quoted, class) = quoted_and_class(case, &reason);
        let request_id = asserted_request_id(case, &quoted, &refusal);
        assert_eq!(
            class, row.handler_error_code,
            "case {case:?}: expected the {} class, got {class:?} in {reason:?}",
            row.handler_error_code
        );
        // The token closing the envelope is the RESOURCE REQUEST's, where the id inside the
        // quotes is that one CALL's: two identifiers of two different things.
        let token = reason
            .split_once("(RequestToken: ")
            .and_then(|(_, tail)| tail.split_once(','))
            .map(|(token, _)| token.to_string())
            .unwrap_or_default();
        assert!(
            is_minted_uuid(&token) && token != request_id,
            "case {case:?}: expected the resource request's own token beside the call's id \
             {request_id:?}, got {token:?} in {reason:?}"
        );
    }
}

/// The control row: the same web ACL with its two rules at DISTINCT priorities. Nothing is
/// refused, so no resource reports a failure, the stack completes and AWS WAF reads the rules
/// back at the priorities the template declared — which is what says the rows above fail on
/// the value they declare rather than on the declaration's shape.
#[tokio::test]
async fn an_accepted_web_acl_reports_no_refusal_and_reads_its_priorities_back() {
    let case = "a web ACL whose two rules carry distinct priorities";
    let region = "us-west-2";
    let router = build_router();
    let name = "wafv2-accepted-create-acl";
    let template = json!({
        "Resources": {
            "WebAcl": {
                "Type": "AWS::WAFv2::WebACL",
                "Properties": {
                    "Name": name,
                    "Scope": SCOPE_REGIONAL,
                    "DefaultAction": { "Allow": {} },
                    "VisibilityConfig": visibility("acceptedWebAcl"),
                    "Rules": [counting_rule("First", 0), counting_rule("Second", 1)]
                }
            }
        },
        "Outputs": { "AclArn": { "Value": { "Fn::GetAtt": ["WebAcl", "Arn"] } } }
    })
    .to_string();

    let created = cloudformation(
        &router,
        case,
        region,
        "CreateStack",
        &[
            ("StackName", "wafv2-accepted-create"),
            ("TemplateBody", &template),
        ],
    )
    .await;
    let stack_id = element(&created, "StackId");
    let described = settled(&router, case, region, &stack_id).await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the accepted stack to complete, got {described}"
    );
    let failed = event_reason(&router, case, region, &stack_id, "WebAcl", "CREATE_FAILED").await;
    assert!(
        failed.is_empty(),
        "case {case:?}: expected no refused resource, got {failed:?}"
    );

    // Read the web ACL back through AWS WAF's own `GetWebACL`, by the ARN the stack published.
    let arn = elements(&described, "OutputValue")
        .into_iter()
        .next()
        .unwrap_or_default();
    let (status, read) = wafv2(&router, region, "GetWebACL", &json!({ "ARN": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetWebACL({arn:?}) to answer 200, got {status} with {read}"
    );
    let priorities: Vec<i64> = read
        .get("WebACL")
        .and_then(|acl| acl.get("Rules"))
        .and_then(Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .filter_map(|rule| rule.get("Priority").and_then(Value::as_i64))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        priorities,
        vec![0, 1],
        "case {case:?}: expected the priorities the template declared, got {read}"
    );
}
