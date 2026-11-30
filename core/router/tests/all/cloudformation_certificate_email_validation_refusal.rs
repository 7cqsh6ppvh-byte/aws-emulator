// SPDX-License-Identifier: CC0-1.0

//! An `AWS::CertificateManager::Certificate` declaration this provider itself will not act on
//! is refused BEFORE the certificate is requested, so nothing is minted for a resource that
//! fails.
//!
//! The rule under test, which three crates have to agree on (CloudFormation makes the calls,
//! ACM would mint the certificate, Route 53 holds the zone a declaration names), so the suite
//! lives here rather than in any of them:
//!
//! **A resource provider validates the declaration it was handed before it calls the service
//! that owns the type: a declaration its own input check refuses mints nothing, so the failed
//! resource publishes NO physical resource id and the owning service holds no resource for it —
//! which is what a client reading a failed row relies on when it decides there is nothing to
//! clean up. For this type the check is the pair of instructions one `DomainValidationOptions`
//! entry can carry: `HostedZoneId` asks this provider to publish the covered name's DNS
//! challenge record, and that record exists only while ACM validates the name through DNS, so
//! an entry naming a zone under the mail method describes evidence no certificate would ever
//! hand out and is refused.**
//!
//! The rows of the first table differ along what the rule generalises over: how many covered
//! names the certificate has, how many of their entries name a zone, how many zones those are
//! spread over, whether another entry states the mail suffix instead, the FORM of the covered
//! name (an apex name, a subdomain, a wildcard), the Region the stack deploys in, and which
//! `CreateStack` member leaves the failed resource in place so its row stays readable. The
//! `Ref` form of the named zone — a zone the same template declares — is its own test, and the
//! contrast test holds the two declarations the check does NOT refuse: the mail method with no
//! zone named at all, and the identical zone and covered name under the DNS method.
//!
//! Only the refusal's own request token is per-run; every other expected value is computed from
//! what the row declares.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module."
use super::query_wire::{element, elements, form_encode, opt_element};

/// How long the suite goes on polling for an outcome that is already due, and how often: the
/// span behind these outcomes is the stack's own, and a loaded machine can be far slower than
/// it without the rule being any different.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLLS: usize = 400;

/// The account id every ARN this emulator mints carries.
const ACCOUNT: &str = "000000000000";

/// The `ResourceStatus` values the rule is stated in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The `CertificateStatus` a requested certificate enters ("a certificate enters status
/// PENDING_VALIDATION upon being requested", `CertificateDetail$Status`).
const PENDING_VALIDATION: &str = "PENDING_VALIDATION";

/// The two `ValidationMethod` values this suite declares, from ACM's own enum
/// (`com.amazonaws.acm#ValidationMethod`).
const EMAIL: &str = "EMAIL";
const DNS: &str = "DNS";

/// The sentence the provider refuses the pair of instructions with, and the `HandlerErrorCode`
/// class it falls in: the request the handler was given is what is at fault.
const REFUSAL_MESSAGE: &str = "HostedZoneId cannot be used with Email validation";
const INVALID_REQUEST: &str = "InvalidRequest";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
///
/// Request authentication is off, as in every other suite here; the in-process calls
/// CloudFormation makes sign themselves either way (the credential scope is what routes them).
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
        service_com_amazonaws_acm_certificatemanager::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(engine),
    );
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
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one ACM operation over its awsJson1_1 wire, signed for `region`.
async fn acm(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("acm.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("CertificateManager.{operation}"))
        .header("authorization", authorization("acm", region))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// Create one PUBLIC hosted zone for `name` and answer the bare id Route 53 minted, which is
/// what a template states as a `HostedZoneId`.
async fn create_zone(router: &MultiServiceRouter, region: &str, name: &str, case: &str) -> String {
    let request = http::Request::builder()
        .method("POST")
        .uri("/2013-04-01/hostedzone")
        .header("host", format!("route53.{region}.amazonaws.com"))
        .header("content-type", "application/xml")
        .header("authorization", authorization("route53", region))
        .body(Bytes::from(format!(
            "<CreateHostedZoneRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <Name>{name}</Name><CallerReference>{case}-{name}</CallerReference>\
             </CreateHostedZoneRequest>"
        )))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from CreateHostedZone for {name:?}, got {status} with \
         body {body}"
    );
    element(&body, "Id")
        .trim_start_matches("/hostedzone/")
        .to_string()
}

/// The `(ResourceStatus, PhysicalResourceId, ResourceStatusReason, body)` the stack reports for
/// one of its resources, read through `DescribeStackResource` so the answer carries that
/// resource alone.
///
/// The reason is read through the DECODING reader: it quotes a provider's message inside its
/// own, so the answer carries that message's quotes as entities.
async fn stack_resource(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
) -> (String, String, String, String) {
    let (_, body) = cloudformation(
        router,
        region,
        "DescribeStackResource",
        &[("StackName", stack), ("LogicalResourceId", logical_id)],
    )
    .await;
    (
        opt_element(&body, "ResourceStatus").unwrap_or_default(),
        opt_element(&body, "PhysicalResourceId").unwrap_or_default(),
        elements(&body, "ResourceStatusReason")
            .first()
            .cloned()
            .unwrap_or_default(),
        body,
    )
}

/// Poll one resource of the stack until it reports `wanted`, or answer the last reading.
///
/// Waits for the CONDITION rather than for a span: the outcome is owed as soon as the services
/// behind it have answered, so a slower machine takes more polls and not a different answer.
async fn wait_for_resource(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
    wanted: &str,
) -> (String, String, String, String) {
    let mut last = stack_resource(router, region, stack, logical_id).await;
    for _ in 0..POLLS {
        if last.0 == wanted {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
        last = stack_resource(router, region, stack, logical_id).await;
    }
    last
}

/// Poll a resource until it reports a physical id at all, or answer the last reading.
async fn wait_for_physical_id(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
) -> (String, String, String, String) {
    let mut last = stack_resource(router, region, stack, logical_id).await;
    for _ in 0..POLLS {
        if !last.1.is_empty() {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
        last = stack_resource(router, region, stack, logical_id).await;
    }
    last
}

/// Whether `arn` satisfies `DescribeCertificate`'s `CertificateArn` modelled `@pattern`
/// (`^arn:[\w+=/,.@-]+:acm:[\w+=/,.@-]*:[0-9]+:[\w+=,.@-]+(/[\w+=,.@-]+)*$`) and its modelled
/// length (20..2048) for `region` and the account this emulator mints.
fn is_well_formed_certificate_arn(arn: &str, region: &str) -> bool {
    let prefix = format!("arn:aws:acm:{region}:{ACCOUNT}:certificate/");
    let Some(id) = arn.strip_prefix(&prefix) else {
        return false;
    };
    (20..=2048).contains(&arn.len())
        && !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+=,.@-".contains(c))
}

/// Every certificate ACM reports holding, as the `(CertificateArn, DomainName)` its list
/// carries — the question "did anything get minted?" asked of the service that would own it.
///
/// `region` only routes the call; what a row judges is which certificates came back.
async fn listed_certificates(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
) -> Vec<(String, String)> {
    let (status, answer) = acm(router, region, "ListCertificates", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListCertificates in {region}, got {status} with \
         body {answer}"
    );
    answer["CertificateSummaryList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|summary| {
            (
                summary["CertificateArn"].as_str().unwrap_or_default().to_string(),
                summary["DomainName"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// The provider's refusal as the failed row's `ResourceStatusReason` carries it, with the only
/// per-run part of it — the token of the resource request it answered — handed back.
///
/// The envelope is CloudFormation quoting a resource provider: the message, the request token
/// and the `HandlerErrorCode` class, and nothing else. A refusal the provider had made by
/// CALLING another service would carry that call's own SDK diagnostic inside the quotes, so
/// requiring the quoted message to be exactly the provider's sentence is what says no call was
/// made.
fn request_token_of(reason: &str, case: &str) -> String {
    let opening = format!("Resource handler returned message: \"{REFUSAL_MESSAGE}\" (RequestToken: ");
    let closing = format!(", HandlerErrorCode: {INVALID_REQUEST})");
    assert!(
        reason.starts_with(&opening),
        "case {case:?}: expected the failed row's reason to open {opening:?}, got {reason:?}"
    );
    assert!(
        reason.ends_with(&closing),
        "case {case:?}: expected the failed row's reason to close {closing:?}, got {reason:?}"
    );
    let token = reason[opening.len()..reason.len() - closing.len()].to_string();
    assert!(
        !token.is_empty() && !token.contains(|c: char| c.is_whitespace() || c == '"'),
        "case {case:?}: expected the reason to carry the resource request's own token, got \
         {token:?} in {reason:?}"
    );
    token
}

// ---------------------------------------------------------------------------
// A zone named under the mail method is refused, and nothing is minted
// ---------------------------------------------------------------------------

/// What one `DomainValidationOptions` entry of a row states beside the covered name: the hosted
/// zone this provider is to publish the challenge record in, or the mail suffix ACM is to write
/// to (`DomainValidationOption$ValidationDomain`, "the suffix of the email addresses").
#[derive(Clone, Copy, Debug)]
enum Evidence {
    /// The zone at that index of the row's zones.
    Zone(usize),
    MailSuffix,
}

/// One entry of a row's `DomainValidationOptions`: the covered name it is about, and what it
/// states beside it.
type Entry = (&'static str, Evidence);

/// One row of the refusal table.
struct RefusedRow {
    case: &'static str,
    region: &'static str,
    /// The zones created before the stack, by DNS name — real zones, so what the declaration
    /// names is a zone that would otherwise have taken the record.
    zones: &'static [&'static str],
    /// The certificate's `DomainName`.
    domain: &'static str,
    /// Its `SubjectAlternativeNames`.
    alternatives: &'static [&'static str],
    /// Its `DomainValidationOptions`, in the order the declaration states them.
    entries: &'static [Entry],
    /// The `CreateStack` member that leaves the failed resource in place rather than rolling it
    /// back, so its row stays readable — the row being what this rule is about.
    kept_by: (&'static str, &'static str),
}

const REFUSED_ROWS: &[RefusedRow] = &[
    RefusedRow {
        case: "one covered name, its only entry naming the zone it lives in",
        region: "us-east-1",
        // A reserved top-level label (RFC 2606), which the public DNS delegates to nobody.
        zones: &["cfn-acm-email-one.example"],
        domain: "cfn-acm-email-one.example",
        alternatives: &[],
        entries: &[("cfn-acm-email-one.example", Evidence::Zone(0))],
        kept_by: ("DisableRollback", "true"),
    },
    RefusedRow {
        case: "two covered names, only the second entry naming a zone",
        region: "eu-west-1",
        zones: &["cfn-acm-email-two.example"],
        domain: "cfn-acm-email-two.example",
        alternatives: &["shop.cfn-acm-email-two.example"],
        entries: &[
            ("cfn-acm-email-two.example", Evidence::MailSuffix),
            ("shop.cfn-acm-email-two.example", Evidence::Zone(0)),
        ],
        kept_by: ("OnFailure", "DO_NOTHING"),
    },
    RefusedRow {
        case: "a wildcard covered name whose entry names the zone it is written in",
        region: "ap-southeast-2",
        zones: &["cfn-acm-email-three.example"],
        domain: "*.cfn-acm-email-three.example",
        alternatives: &[],
        entries: &[("*.cfn-acm-email-three.example", Evidence::Zone(0))],
        kept_by: ("DisableRollback", "true"),
    },
    RefusedRow {
        case: "three covered names spread over two zones, every entry naming one",
        region: "us-west-2",
        zones: &[
            "cfn-acm-email-four.example",
            "cfn-acm-email-four-other.example",
        ],
        domain: "cfn-acm-email-four.example",
        alternatives: &[
            "api.cfn-acm-email-four.example",
            "cfn-acm-email-four-other.example",
        ],
        entries: &[
            ("cfn-acm-email-four.example", Evidence::Zone(0)),
            ("api.cfn-acm-email-four.example", Evidence::Zone(0)),
            ("cfn-acm-email-four-other.example", Evidence::Zone(1)),
        ],
        kept_by: ("OnFailure", "DO_NOTHING"),
    },
];

/// The `DomainValidationOptions` a row declares, with the zone ids Route 53 really minted.
fn declared_options(entries: &[Entry], zone_ids: &[String]) -> Vec<Value> {
    entries
        .iter()
        .map(|(name, evidence)| match evidence {
            Evidence::Zone(zone) => json!({ "DomainName": name, "HostedZoneId": zone_ids[*zone] }),
            // The mail suffix ACM writes to for that name, which `ValidationDomain` requires to
            // be "the same as the DomainName value or a superdomain of the DomainName value".
            Evidence::MailSuffix => json!({ "DomainName": name, "ValidationDomain": name }),
        })
        .collect()
}

/// Every row: the resource reaches `CREATE_FAILED` carrying the provider's own refusal and NO
/// physical resource id, in the single read and in the list read alike, and ACM holds no
/// certificate at all — the create was never sent.
#[tokio::test]
async fn a_hosted_zone_under_the_mail_method_is_refused_before_any_certificate_is_minted() {
    let router = build_router();

    for (index, row) in REFUSED_ROWS.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let stack_name = format!("acm-email-refused-{index}");
        let mut zone_ids = Vec::new();
        for zone in row.zones {
            zone_ids.push(create_zone(&router, region, zone, case).await);
        }
        let mut properties = json!({
            "DomainName": row.domain,
            "ValidationMethod": EMAIL,
            "DomainValidationOptions": declared_options(row.entries, &zone_ids),
        });
        if !row.alternatives.is_empty() {
            properties["SubjectAlternativeNames"] = json!(row.alternatives);
        }
        let template = json!({
            "Resources": {
                "Certificate": {
                    "Type": "AWS::CertificateManager::Certificate",
                    "Properties": properties
                }
            }
        })
        .to_string();

        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", &stack_name),
                ("TemplateBody", &template),
                (row.kept_by.0, row.kept_by.1),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let (resource_status, physical_id, reason, read) =
            wait_for_resource(&router, region, &stack_name, "Certificate", CREATE_FAILED).await;
        assert_eq!(
            resource_status, CREATE_FAILED,
            "case {case:?}: expected the certificate resource to reach {CREATE_FAILED}, got {read}"
        );
        assert_eq!(
            physical_id, "",
            "case {case:?}: expected a refused create to publish no physical resource id, got \
             {physical_id:?} in {read}"
        );
        let token = request_token_of(&reason, case);

        // The LIST read a client makes of the same row says the same: no identifier, and the
        // one refusal under the same token.
        let (status, listed) = cloudformation(
            &router,
            region,
            "DescribeStackResources",
            &[
                ("StackName", &stack_name),
                ("LogicalResourceId", "Certificate"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackResources, got {status} with \
             body {listed}"
        );
        assert_eq!(
            opt_element(&listed, "ResourceStatus").as_deref(),
            Some(CREATE_FAILED),
            "case {case:?}: expected the listed row to report {CREATE_FAILED}, got {listed}"
        );
        assert_eq!(
            opt_element(&listed, "PhysicalResourceId").unwrap_or_default(),
            "",
            "case {case:?}: expected the listed row to carry no physical resource id, got \
             {listed}"
        );
        let listed_reason = elements(&listed, "ResourceStatusReason")
            .first()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            request_token_of(&listed_reason, case),
            token,
            "case {case:?}: expected both reads of the row to report the same refusal, got \
             {listed_reason:?} and {reason:?}"
        );

        // And the service that would have owned the certificate holds none: the refusal ran
        // ahead of the create, so there is nothing for a client to find or to clean up.
        let held = listed_certificates(&router, region, case).await;
        assert!(
            held.is_empty(),
            "case {case:?}: expected ACM to hold no certificate after the refused declaration, \
             it holds {held:?}"
        );
    }
}

/// The named zone in its `Ref` form — a zone the SAME template declares, which resolves to the
/// id Route 53 minted — is refused exactly as a literal id is: what the check reads is the
/// resolved declaration, and the zone the template brought up is left standing.
#[tokio::test]
async fn a_zone_of_the_same_template_named_under_the_mail_method_is_refused_too() {
    let router = build_router();
    let case = "the hosted zone declared beside the certificate";
    let region = "eu-central-1";
    let domain = "cfn-acm-email-same-template.example";
    let stack_name = "acm-email-same-template";
    let template = json!({
        "Resources": {
            "Zone": {
                "Type": "AWS::Route53::HostedZone",
                "Properties": { "Name": domain }
            },
            "Certificate": {
                "Type": "AWS::CertificateManager::Certificate",
                "Properties": {
                    "DomainName": domain,
                    "ValidationMethod": EMAIL,
                    "DomainValidationOptions": [
                        { "DomainName": domain, "HostedZoneId": { "Ref": "Zone" } }
                    ]
                }
            }
        }
    })
    .to_string();

    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", &template),
            ("DisableRollback", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );

    let (_, zone_id, _, read) =
        wait_for_physical_id(&router, region, stack_name, "Zone").await;
    assert!(
        !zone_id.is_empty(),
        "case {case:?}: expected the hosted zone to report the id Route 53 minted, got {read}"
    );
    let (resource_status, physical_id, reason, read) =
        wait_for_resource(&router, region, stack_name, "Certificate", CREATE_FAILED).await;
    assert_eq!(
        resource_status, CREATE_FAILED,
        "case {case:?}: expected the certificate resource to reach {CREATE_FAILED}, got {read}"
    );
    assert_eq!(
        physical_id, "",
        "case {case:?}: expected a refused create to publish no physical resource id, got \
         {physical_id:?} in {read}"
    );
    request_token_of(&reason, case);
    let held = listed_certificates(&router, region, case).await;
    assert!(
        held.is_empty(),
        "case {case:?}: expected ACM to hold no certificate after the refused declaration, it \
         holds {held:?}"
    );
}

// ---------------------------------------------------------------------------
// The two declarations the check does NOT refuse
// ---------------------------------------------------------------------------

/// One row of the accepted table: a declaration the input check passes, which therefore reaches
/// ACM and is minted under the ARN that service answered.
struct AcceptedRow {
    case: &'static str,
    region: &'static str,
    /// The zone the covered name lives in, created before the stack.
    zone: &'static str,
    /// The method the declaration asks for.
    method: &'static str,
    /// Whether the entry names that zone, or states the mail suffix instead.
    names_the_zone: bool,
    /// The `ResourceStatus` the resource settles in: a DNS-validated name whose challenge record
    /// this provider publishes is proven and issued, while a name waiting on mail is still
    /// coming up.
    settles_in: Option<&'static str>,
}

const ACCEPTED_ROWS: &[AcceptedRow] = &[
    AcceptedRow {
        case: "the mail method with no zone named at all",
        region: "us-east-2",
        zone: "cfn-acm-email-accepted.example",
        method: EMAIL,
        names_the_zone: false,
        // Nothing this emulator does proves a name by mail, so the resource is left coming up:
        // what the row is about is that the certificate was REQUESTED.
        settles_in: None,
    },
    AcceptedRow {
        case: "the identical zone and covered name under the DNS method",
        region: "eu-west-2",
        zone: "cfn-acm-dns-accepted.example",
        method: DNS,
        names_the_zone: true,
        settles_in: Some(CREATE_COMPLETE),
    },
];

/// Both rows: the declaration is NOT refused — the create is sent, ACM mints the certificate,
/// and the resource publishes the ARN that service answered. So the refusal above is keyed to
/// the PAIR of instructions, not to either of them alone.
#[tokio::test]
async fn a_declaration_the_input_check_passes_reaches_acm_and_is_minted() {
    let router = build_router();

    for (index, row) in ACCEPTED_ROWS.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let stack_name = format!("acm-email-accepted-{index}");
        let zone_id = create_zone(&router, region, row.zone, case).await;
        let entry = if row.names_the_zone {
            json!({ "DomainName": row.zone, "HostedZoneId": zone_id })
        } else {
            json!({ "DomainName": row.zone, "ValidationDomain": row.zone })
        };
        let template = json!({
            "Resources": {
                "Certificate": {
                    "Type": "AWS::CertificateManager::Certificate",
                    "Properties": {
                        "DomainName": row.zone,
                        "ValidationMethod": row.method,
                        "DomainValidationOptions": [entry]
                    }
                }
            }
        })
        .to_string();

        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", &stack_name),
                ("TemplateBody", &template),
                ("DisableRollback", "true"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let (_, certificate_arn, _, read) =
            wait_for_physical_id(&router, region, &stack_name, "Certificate").await;
        assert!(
            is_well_formed_certificate_arn(&certificate_arn, region),
            "case {case:?}: expected the resource to publish the ACM certificate ARN the create \
             minted, got {certificate_arn:?} in {read}"
        );

        // That identifier is a usable ACM handle, and the certificate ACM holds is the one the
        // declaration asked for.
        let (status, answer) = acm(
            &router,
            region,
            "DescribeCertificate",
            &json!({ "CertificateArn": certificate_arn.clone() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeCertificate on the id the row \
             carries, got {status} with body {answer}"
        );
        assert_eq!(
            answer["Certificate"]["DomainName"].as_str(),
            Some(row.zone),
            "case {case:?}: expected ACM to hold a certificate for {:?}, got {answer}",
            row.zone
        );
        let held: Vec<(String, String)> = listed_certificates(&router, region, case)
            .await
            .into_iter()
            .filter(|(_, domain)| domain == row.zone)
            .collect();
        assert_eq!(
            held,
            vec![(certificate_arn.clone(), row.zone.to_string())],
            "case {case:?}: expected ACM to hold exactly the certificate the stack requested, it \
             holds {held:?}"
        );

        match row.settles_in {
            Some(wanted) => {
                let (resource_status, reported_id, _, read) =
                    wait_for_resource(&router, region, &stack_name, "Certificate", wanted).await;
                assert_eq!(
                    resource_status, wanted,
                    "case {case:?}: expected the certificate resource to reach {wanted}, got \
                     {read}"
                );
                assert_eq!(
                    reported_id, certificate_arn,
                    "case {case:?}: expected the resource to keep reporting the ARN ACM minted, \
                     got {reported_id:?}"
                );
            }
            // Still waiting on evidence nothing here supplies: the certificate exists and is
            // waiting on proof of domain control, which is what the create was for.
            None => {
                assert_eq!(
                    answer["Certificate"]["Status"].as_str(),
                    Some(PENDING_VALIDATION),
                    "case {case:?}: expected the requested certificate to be waiting on proof of \
                     domain control, got {answer}"
                );
            }
        }
    }
}
