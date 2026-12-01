// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack reports on the event of a resource whose provider had its
//! DOWNSTREAM call refused — end to end, over two owning services and three providers.
//!
//! RULE under test: **a resource provider reports a refused downstream call as the exception
//! its own AWS SDK raised — the owning service's own message, then `(Service: <the name that
//! SDK client reports the service under>, Status Code: <the status that service answered>,
//! Request ID: <the id of the call>) (SDK Attempt Count: <how many attempts that SDK made>)`
//! — and CloudFormation quotes that whole exception, wrapped in whatever the provider words
//! around it, in the failed resource's `ResourceStatusReason`: `Resource handler returned
//! message: "<the exception>" (RequestToken: <the resource request's token>,
//! HandlerErrorCode: <the class the refusal falls in>)`.**
//!
//! Why it matters: a client classifies a rolled-back deployment by parsing that reason — the
//! documented way to learn why a stack rolled back. Without the SDK's clause it cannot tell
//! WHICH service refused the call, with what HTTP status, or which call to correlate in logs,
//! so a deployment gate matching AWS's `(Service: …, Status Code: …, Request ID: …)` sees no
//! match and reports an unclassified failure.
//!
//! The rows differ along what the rule generalises over: WHICH service refused the call
//! (Elastic Beanstalk, Amazon RDS — so the clause is not one service's), WHICH provider
//! relayed it (an environment, a saved configuration and a DB subnet group — the first two
//! word the exception differently and file it under different classes, and the third is a
//! provider that STATES the SDK name it holds rather than having it read off the called
//! service), the VALUE the declaration was refused for and the Region the stack deploys in.
//! The control row declares the same environment on a platform version the catalog DOES
//! publish: nothing refuses it, so no resource reports a failure at all.
//!
//! What each row EXPECTS is read from the owning service itself: the suite makes the same
//! refused call against that service directly and composes the reason out of the status and
//! the message IT answered, so no sentence, status or class is restated here from a recording.
//! The two per-run values the clause carries — the id of the call and the attempt count — are
//! asserted by FORM, since each is minted per run.
//!
//! What this asks that `cloudformation_elastic_beanstalk_configuration_template.rs` does not:
//! that suite holds its own two Elastic Beanstalk rows to the reason's PREFIX and to fragments
//! it contains, with the expected sentence read from that service's crate. Here the WHOLE
//! quoted exception is composed from what the owning service ANSWERED to the same call — so a
//! clause that carried an extra field, a wrong status or a mis-ordered diagnostic fails here —
//! and the table reaches a second owning service, whose provider states the SDK name itself.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery form encoder and the XML element readers this crate writes ONCE
// (`tests/all/query_wire.rs`): "Nothing new should write another one — call this module."
use super::query_wire::{element, elements, form_encode, is_minted_uuid, members_of, opt_element};
// The ONE reader of the envelope CloudFormation quotes a provider's answer in, which this
// crate already holds (`Resource handler returned message: "…" (RequestToken: …,
// HandlerErrorCode: …)`): a suite that writes its own drifts from the others.
use crate::cloudformation_provisions_cleanroomsml_training_datasets::quoted_and_class;

/// The API versions the three services' models declare: Elastic Beanstalk's
/// (`version: 2010-12-01`), Amazon RDS's (`2014-10-31`) and CloudFormation's (`2010-05-15`).
const EB_API_VERSION: &str = "2010-12-01";
const RDS_API_VERSION: &str = "2014-10-31";
const CFN_API_VERSION: &str = "2010-05-15";

/// How long a poll below waits for a stack operation to reach a terminal status: generous, so
/// a loaded host is not what decides the outcome. The spans the services choose for the
/// transitions one stack operation starts are their own and far shorter.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll below waits between two looks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The Region the DIRECT probes are made in, which is never a Region a row deploys in: a probe
/// leaves the application it had to create behind, and keeping it out of every deployment's
/// Region leaves each stack's own Region holding only what that stack made.
const PROBE_REGION: &str = "ap-southeast-2";

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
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
    router.register_service(eb::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_rds_amazonrdsv19::EmulatedService::new(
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

/// Call one awsQuery operation of `service` in `region`, returning its status and body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    region: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service, region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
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
    let (status, body) =
        query(router, "cloudformation", region, CFN_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The refusal one owning service answers for a call: the HTTP status, the error code and the
/// message it worded — the three a resource provider's SDK builds its exception out of.
#[derive(Debug, Clone)]
struct Refusal {
    status: u16,
    code: String,
    message: String,
}

/// Make one call that the owning service must REFUSE, and read the refusal it answered.
///
/// This is the probe every row's expectation is computed from: the sentence and the status the
/// reason has to carry are that service's own answer to the very call the provider makes, read
/// here rather than restated, so the assertion below is about the RELAY and not about either
/// service's wording.
async fn refused(
    router: &MultiServiceRouter,
    case: &str,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> Refusal {
    let (status, body) = query(router, service, PROBE_REGION, version, action, members).await;
    assert!(
        !(200..300).contains(&status),
        "case {case:?}: {action} must be refused for this suite to have anything to relay, got \
         {status} with body {body}"
    );
    // Read through the DECODING reader: a refusal's message is XML text, so a sentence
    // quoting the value it refused travels with its apostrophes escaped, and what the
    // provider relays is the sentence that service worded rather than its escaping.
    let read = |name: &str| elements(&body, name).into_iter().next().unwrap_or_default();
    Refusal {
        status,
        code: read("Code"),
        message: read("Message"),
    }
}

/// Create one Elastic Beanstalk application directly, so a probe below has the application its
/// own call names. The name is the probe's, in the probe's Region.
async fn seed_probe_application(router: &MultiServiceRouter, case: &str, application: &str) {
    let (status, body) = query(
        router,
        "elasticbeanstalk",
        PROBE_REGION,
        EB_API_VERSION,
        "CreateApplication",
        &[("ApplicationName", application)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the probe's application must be created, got {status} with body {body}"
    );
}

/// WHICH resource of which owning service a row declares, and so which call the provider makes
/// and which value that service refuses it for.
#[derive(Debug, Clone, Copy)]
enum Declared {
    /// An `AWS::ElasticBeanstalk::Environment` whose `SolutionStackName` names a platform
    /// version the catalog does not publish.
    Environment { solution_stack: &'static str },
    /// An `AWS::ElasticBeanstalk::ConfigurationTemplate` naming the same kind of value: a
    /// SECOND provider over the same service, which words the exception inside a sentence of
    /// its own and files the refusal under another class.
    ConfigurationTemplate { solution_stack: &'static str },
    /// An `AWS::RDS::DBSubnetGroup` whose `SubnetIds` carry a value that is not of the subnet
    /// id form — a refusal of ANOTHER service, relayed by a provider that states the SDK name
    /// it holds rather than having it read off the called service.
    SubnetGroup { subnets: &'static [&'static str] },
}

impl Declared {
    /// The resource type a row declares, as a template spells it.
    fn resource_type(self) -> &'static str {
        match self {
            Self::Environment { .. } => "AWS::ElasticBeanstalk::Environment",
            Self::ConfigurationTemplate { .. } => "AWS::ElasticBeanstalk::ConfigurationTemplate",
            Self::SubnetGroup { .. } => "AWS::RDS::DBSubnetGroup",
        }
    }

    /// The properties the declaration carries, with the value the owning service refuses.
    ///
    /// The two Elastic Beanstalk types belong to an application, which the stack declares
    /// beside them and they name by `Ref`.
    fn properties(self) -> Value {
        match self {
            Self::Environment { solution_stack } => json!({
                "ApplicationName": { "Ref": "App" },
                "SolutionStackName": solution_stack,
                "Description": "an environment the platform version decides"
            }),
            Self::ConfigurationTemplate { solution_stack } => json!({
                "ApplicationName": { "Ref": "App" },
                "SolutionStackName": solution_stack,
                "OptionSettings": []
            }),
            Self::SubnetGroup { subnets } => json!({
                "DBSubnetGroupDescription": "a group over values that name no subnet",
                "SubnetIds": subnets
            }),
        }
    }

    /// Whether the row's template has to declare the Elastic Beanstalk application the
    /// resource belongs to.
    fn needs_an_application(self) -> bool {
        matches!(
            self,
            Self::Environment { .. } | Self::ConfigurationTemplate { .. }
        )
    }

    /// The same call the provider makes, made DIRECTLY against the owning service, and the
    /// refusal it answered.
    async fn probe(self, router: &MultiServiceRouter, case: &str, index: usize) -> Refusal {
        match self {
            Self::Environment { solution_stack } => {
                let application = format!("relayed-probe-app-{index}");
                seed_probe_application(router, case, &application).await;
                refused(
                    router,
                    case,
                    "elasticbeanstalk",
                    EB_API_VERSION,
                    "CreateEnvironment",
                    &[
                        ("ApplicationName", &application),
                        ("EnvironmentName", &format!("relayed-probe-env-{index}")),
                        ("SolutionStackName", solution_stack),
                    ],
                )
                .await
            }
            Self::ConfigurationTemplate { solution_stack } => {
                let application = format!("relayed-probe-app-{index}");
                seed_probe_application(router, case, &application).await;
                refused(
                    router,
                    case,
                    "elasticbeanstalk",
                    EB_API_VERSION,
                    "CreateConfigurationTemplate",
                    &[
                        ("ApplicationName", &application),
                        ("TemplateName", &format!("relayed-probe-template-{index}")),
                        ("SolutionStackName", solution_stack),
                    ],
                )
                .await
            }
            Self::SubnetGroup { subnets } => {
                let mut members = vec![
                    (
                        "DBSubnetGroupName".to_string(),
                        format!("relayed-probe-group-{index}"),
                    ),
                    (
                        "DBSubnetGroupDescription".to_string(),
                        "a group over values that name no subnet".to_string(),
                    ),
                ];
                for (position, subnet) in subnets.iter().enumerate() {
                    members.push((
                        format!("SubnetIds.SubnetIdentifier.{}", position + 1),
                        (*subnet).to_string(),
                    ));
                }
                let members: Vec<(&str, &str)> = members
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
                    .collect();
                refused(
                    router,
                    case,
                    "rds",
                    RDS_API_VERSION,
                    "CreateDBSubnetGroup",
                    &members,
                )
                .await
            }
        }
    }
}

/// One row: the stack to deploy, and what the reason of its failed resource has to report.
struct Row {
    case: &'static str,
    /// The Region the stack deploys in, so no row is the only Region exercised.
    region: &'static str,
    /// The logical id the template declares the refused resource under.
    logical_id: &'static str,
    /// What that resource is, which decides the call and the refusal.
    declared: Declared,
    /// The name the SDK client of the provider that relays the refusal reports the called
    /// service under, which the clause states.
    sdk_service: &'static str,
    /// What this type's PROVIDER words around the exception its SDK raised, as
    /// `(what opens it, what closes it)`: the saved configuration's provider reports the call
    /// it made as an operation that failed and quotes the exception inside that sentence,
    /// where the other two report the exception alone.
    provider_wording: (&'static str, &'static str),
    /// The `HandlerErrorCode` class this type's provider files the refusal under — one of the
    /// model's own values.
    handler_error_code: &'static str,
}

/// Solution stack names the published catalog does not offer, which is what makes each create
/// below one Elastic Beanstalk refuses. Written here rather than read from the catalog: the
/// point of each is that it is NOT one of its entries, and the two differ in FORM — one reads
/// like a catalog entry, the other is a bare slug — because the name is a value the message
/// takes from the declaration.
const UNPUBLISHED_LIKE_A_CATALOG_ENTRY: &str = "64bit Amazon Linux 2023 v9.99.0 running nothing";
const UNPUBLISHED_SLUG: &str = "not-a-real-solution-stack";

const ROWS: &[Row] = &[
    Row {
        case: "an environment on a solution stack name the catalog does not offer",
        region: "us-west-2",
        logical_id: "Environment",
        declared: Declared::Environment {
            solution_stack: UNPUBLISHED_LIKE_A_CATALOG_ENTRY,
        },
        sdk_service: "ElasticBeanstalk",
        provider_wording: ("", ""),
        handler_error_code: "InvalidRequest",
    },
    Row {
        case: "an environment on a bare slug the catalog does not offer, in another Region",
        region: "eu-central-1",
        logical_id: "Environment",
        declared: Declared::Environment {
            solution_stack: UNPUBLISHED_SLUG,
        },
        sdk_service: "ElasticBeanstalk",
        provider_wording: ("", ""),
        handler_error_code: "InvalidRequest",
    },
    Row {
        case: "a saved configuration on a solution stack name the catalog does not offer",
        region: "us-east-1",
        logical_id: "ConfigTemplate",
        declared: Declared::ConfigurationTemplate {
            solution_stack: UNPUBLISHED_SLUG,
        },
        sdk_service: "ElasticBeanstalk",
        provider_wording: ("Error occurred during operation '", "'."),
        handler_error_code: "GeneralServiceException",
    },
    Row {
        case: "a DB subnet group over values that name no subnet — another service's refusal",
        region: "us-west-2",
        logical_id: "SubnetGroup",
        declared: Declared::SubnetGroup {
            subnets: &["not-a-subnet-id", "also-not-a-subnet-id"],
        },
        sdk_service: "Rds",
        provider_wording: ("", ""),
        handler_error_code: "InvalidRequest",
    },
];

/// The template one row deploys: the resource whose create the owning service refuses, beside
/// the Elastic Beanstalk application it belongs to where the type has one.
fn template_of(row: &Row) -> String {
    let mut resources = json!({
        row.logical_id: {
            "Type": row.declared.resource_type(),
            "Properties": row.declared.properties()
        }
    });
    if row.declared.needs_an_application() {
        resources["App"] = json!({ "Type": "AWS::ElasticBeanstalk::Application" });
    }
    json!({ "Resources": resources }).to_string()
}

/// Look again until the stack `stack_id` reaches a status that is not `*_IN_PROGRESS`, and
/// answer the `DescribeStacks` body that reported it.
///
/// The CONDITION is what is waited on, never a fixed time: the spans the services owe are
/// their own, and this only fails where the stack never leaves that status at all.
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
/// the owning service's own message, then the clause naming that service, the status it
/// answered, the id of the call and the attempts the SDK made — inside whatever the provider
/// words around it.
///
/// The two per-run values are checked by FORM: the id of the call is an identifier this
/// emulator mints per call, and the attempt count is a number the SDK's retry policy decides.
fn assert_relayed_exception(case: &str, quoted: &str, row: &Row, refusal: &Refusal) {
    let (opens, closes) = row.provider_wording;
    let head = format!(
        "{opens}{} (Service: {}, Status Code: {}, Request ID: ",
        refusal.message, row.sdk_service, refusal.status,
    );
    let rest = quoted.strip_prefix(&head).unwrap_or_else(|| {
        panic!("case {case:?}: expected the quoted message to open with {head:?}, got {quoted:?}")
    });
    let (request_id, rest) = rest.split_once(") (SDK Attempt Count: ").unwrap_or_else(|| {
        panic!("case {case:?}: expected the SDK's attempt count, got {quoted:?}")
    });
    assert!(
        is_minted_uuid(request_id),
        "case {case:?}: expected the id of the call in the form this emulator mints, got \
         {request_id:?}"
    );
    let rest = rest.strip_suffix(closes).unwrap_or_else(|| {
        panic!(
            "case {case:?}: expected the provider's own wording to close with {closes:?}, got \
             {quoted:?}"
        )
    });
    let attempts = rest.strip_suffix(')').unwrap_or_else(|| {
        panic!("case {case:?}: expected the SDK diagnostic to close, got {quoted:?}")
    });
    assert!(
        attempts.parse::<u32>().is_ok_and(|made| made >= 1),
        "case {case:?}: expected how many attempts the SDK made, got {attempts:?}"
    );
}

#[tokio::test]
async fn a_relayed_refusal_carries_the_refusing_services_sdk_clause() {
    let router = build_router();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        // What the owning service answers for this very call, read from that service.
        let refusal = row.declared.probe(&router, case, index).await;
        assert!(
            !refusal.message.is_empty() && !refusal.code.is_empty(),
            "case {case:?}: the owning service must word a message and name a code, got {refusal:?}"
        );

        let stack_name = format!("relayed-refusal-{index}");
        let body = template_of(row);
        let created = cloudformation(
            &router,
            case,
            row.region,
            "CreateStack",
            &[("StackName", &stack_name), ("TemplateBody", &body)],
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
        // Through the crate's one reader of that envelope, which is also what holds the
        // reason to carrying the resource request's `RequestToken` at all.
        let (quoted, class) = quoted_and_class(case, &reason);
        assert_relayed_exception(case, &quoted, row, &refusal);
        assert_eq!(
            class, row.handler_error_code,
            "case {case:?}: expected the {} class, got {class:?} in {reason:?}",
            row.handler_error_code
        );
    }
}

/// The control row: the same environment declaration on a platform version the catalog DOES
/// publish. Nothing is refused, so no resource reports a failure and the stack completes —
/// which is what says the rows above fail on the value they declare rather than on the
/// declaration's shape.
#[tokio::test]
async fn an_accepted_create_reports_no_relayed_refusal() {
    let case = "an environment on a published solution stack name";
    let region = "us-west-2";
    let router = build_router();
    // The platform version is read from the catalog that service publishes
    // (`ListAvailableSolutionStacks`), never spelled here.
    let published = eb::state::SOLUTION_STACKS
        .first()
        .expect("the published catalog has entries")
        .name();
    let template = json!({
        "Resources": {
            "App": { "Type": "AWS::ElasticBeanstalk::Application" },
            "Environment": {
                "Type": "AWS::ElasticBeanstalk::Environment",
                "Properties": {
                    "ApplicationName": { "Ref": "App" },
                    "SolutionStackName": published,
                    "Description": "an environment the platform version decides"
                }
            }
        }
    })
    .to_string();

    let created = cloudformation(
        &router,
        case,
        region,
        "CreateStack",
        &[
            ("StackName", "relayed-refusal-control"),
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
    let failed = event_reason(
        &router,
        case,
        region,
        &stack_id,
        "Environment",
        "CREATE_FAILED",
    )
    .await;
    assert!(
        failed.is_empty(),
        "case {case:?}: expected no refused resource, got {failed:?}"
    );
}
