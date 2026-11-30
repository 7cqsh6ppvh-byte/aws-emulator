// SPDX-License-Identifier: CC0-1.0

//! WHO may reach this service's operations, driven end to end over the real wire path (a
//! restJson1 request through the multi-service router into the mounted service), with IAM and
//! STS mounted beside it on one engine — so the role, its policies and the session are the
//! records those services' own handlers wrote, and what is asserted is what a client holding
//! those credentials sees.
//!
//! THE RULE UNDER TEST: every operation of this service declares `AccessDeniedException`
//! (HTTP 403), and each evaluates the identity-based IAM policies in force on the principal
//! its credentials name against `osis:<OperationName>`, on the resource the request
//! ADDRESSES, BEFORE it reads or writes anything — so a request no statement allows (IAM's
//! default deny), or one an explicit `Deny` covers, is refused 403 whatever the state of the
//! pipeline it named, and nothing is created, changed or reported; a request a matching
//! `Allow` covers reaches the operation's own answer, including the operation's own refusal.
//!
//! The rows differ along what the rule generalises over: the documents in force on the caller
//! (none, an allow of another action, an allow of another service, an allow scoped to another
//! resource, an allow of exactly this action, an allow of the whole service, an allow of
//! everything, and an explicit deny beside an allow), the operation asked for, the kind of
//! resource it addresses (a pipeline named by the request, an ARN carried in the request, and
//! an operation that addresses no single pipeline), and the class of credential the request
//! signs with (an assumed-role session, and the account's own published credential).
//!
//! The account's own published credential is NOT bounded by this gate — it holds no IAM
//! policies, which is the position AWS account root credentials are in — so the suite also
//! asserts that it is answered something other than this refusal.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::configuration_role_validation::{
    call_as, form_encode, iam, Answer, ACCOUNT, ACCOUNT_KEY_ID, REGION,
};

/// The role the calls below assume, and the session name they assume it under.
const CALLER_ROLE: &str = "osis-caller-role";
const CALLER_SESSION: &str = "osis-authorization-suite";

/// The inline policy name the documents in force are written under.
const POLICY_NAME: &str = "osis-caller-policy";

/// The pipeline the resource-scoped rows address. It is never created: the decision is taken
/// before anything is read, so a name the account holds nothing under is enough.
const PIPELINE: &str = "authorization-pipeline";

/// This service and the two identity services on ONE engine — the shape
/// `core/router/src/lib.rs` mounts them in: the session a request signs with is the one STS
/// minted, and the documents it is judged on are the ones IAM holds.
fn new_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern and is exercised elsewhere; these
    // cases are about which principal this service's operations serve.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_osis_amazonopensearchingestionservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    router
}

/// One STS call: STS speaks `awsQuery`, so its parameters travel as a form body and its
/// answer comes back as XML.
async fn sts(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2011-06-15");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sts.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY_ID}/20260101/{REGION}/sts/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("build request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    (status, body)
}

/// The text of the first `<name>` element of an XML answer.
fn element(case: &str, document: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let start = document
        .find(&open)
        .unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {document}"))
        + open.len();
    let end = document[start..]
        .find(&format!("</{name}>"))
        .unwrap_or_else(|| panic!("case {case:?}: no </{name}> in {document}"))
        + start;
    document[start..end].to_string()
}

/// Create [`CALLER_ROLE`] through IAM's own wire, trusting this account to assume it, and
/// assume it through STS's — the credentials the rows below sign with are the ones that
/// assume answered, exactly as a client obtains them.
async fn given_assumed_session(router: &MultiServiceRouter) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, created) = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", CALLER_ROLE),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateRole answered {status}: {created}"
    );

    let (status, assumed) = sts(
        router,
        "AssumeRole",
        &[
            ("RoleArn", &format!("arn:aws:iam::{ACCOUNT}:role/{CALLER_ROLE}")),
            ("RoleSessionName", CALLER_SESSION),
        ],
    )
    .await;
    assert_eq!(status, 200, "setup AssumeRole answered {status}: {assumed}");
    element("setup AssumeRole", &assumed, "AccessKeyId")
}

/// Put `document` in force on [`CALLER_ROLE`] as its inline policy, replacing whatever it
/// carried; `None` takes every policy off it.
async fn given_role_policy(router: &MultiServiceRouter, case: &str, document: Option<&Value>) {
    let (status, answered) = iam(
        router,
        "DeleteRolePolicy",
        &[("RoleName", CALLER_ROLE), ("PolicyName", POLICY_NAME)],
    )
    .await;
    assert!(
        status == 200 || status == 404,
        "case {case:?}: setup DeleteRolePolicy answered {status}: {answered}"
    );
    if let Some(document) = document {
        let document = document.to_string();
        let (status, answered) = iam(
            router,
            "PutRolePolicy",
            &[
                ("RoleName", CALLER_ROLE),
                ("PolicyName", POLICY_NAME),
                ("PolicyDocument", &document),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: setup PutRolePolicy answered {status}: {answered}"
        );
    }
}

/// A policy allowing `actions` on `resource`.
fn allow(actions: Value, resource: Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resource }],
    })
}

/// The principal ARN an assumed-role session of [`CALLER_ROLE`] speaks for — what an
/// authorization refusal names.
fn session_arn() -> String {
    format!("arn:aws:sts::{ACCOUNT}:assumed-role/{CALLER_ROLE}/{CALLER_SESSION}")
}

/// The ARN of a pipeline of the signed Region, whether or not the account holds one.
fn pipeline_arn(name: &str) -> String {
    format!("arn:aws:osis:{REGION}:{ACCOUNT}:pipeline/{name}")
}

/// The resource an operation that addresses no single pipeline is judged against.
fn account_resource() -> String {
    format!("arn:aws:osis:{REGION}:{ACCOUNT}:*")
}

/// Which of IAM's two refusals a row expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// The default deny of a request no statement allows.
    DefaultDeny,
    /// The explicit deny of a request a `Deny` statement covers.
    ExplicitDeny,
}

impl Refusal {
    /// The clause IAM closes the refusal with.
    fn reason(self, action: &str) -> String {
        match self {
            Self::DefaultDeny => {
                format!("because no identity-based policy allows the {action} action")
            }
            Self::ExplicitDeny => "with an explicit deny in an identity-based policy".to_string(),
        }
    }
}

/// The sentence IAM refuses a request with: who, which action, on which resource, and which of
/// its rules refused. Spelled out here rather than taken from the crate, so the wording itself
/// is under test; every part of it comes from the request and the stored policies.
fn not_authorized(principal: &str, action: &str, resource: &str, refusal: Refusal) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} {}",
        refusal.reason(action)
    )
}

/// `ResourceArn` travels as one path segment, so an ARN's `:` and `/` have to be escaped.
fn encode_label(arn: &str) -> String {
    arn.replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
}

/// A configuration body every row can submit: one sub-pipeline whose source and sink the
/// service runs, and which names no role.
fn configuration_body() -> String {
    "version: \"2\"\nlog-pipeline:\n  source:\n    http:\n      path: \"/ingest\"\n  sink:\n    \
     - s3:\n        bucket: \"records\"\n"
        .to_string()
}

/// One operation under the gate: how a client calls it, and the resource its own request
/// addresses.
struct Guarded {
    operation: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    resource: String,
}

/// A request for each shape of resource an operation of this service addresses: a pipeline
/// named by the request, a pipeline ARN carried in the request (as a query parameter and as a
/// path label), and an operation that addresses no single pipeline.
fn guarded() -> Vec<Guarded> {
    vec![
        Guarded {
            operation: "ValidatePipeline",
            method: "POST",
            path: "/2022-01-01/osis/validatePipeline".to_string(),
            body: Some(json!({ "PipelineConfigurationBody": configuration_body() })),
            resource: account_resource(),
        },
        Guarded {
            operation: "CreatePipeline",
            method: "POST",
            path: "/2022-01-01/osis/createPipeline".to_string(),
            body: Some(json!({
                "PipelineName": PIPELINE,
                "MinUnits": 1,
                "MaxUnits": 2,
                "PipelineConfigurationBody": configuration_body(),
            })),
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "GetPipeline",
            method: "GET",
            path: format!("/2022-01-01/osis/getPipeline/{PIPELINE}"),
            body: None,
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "UpdatePipeline",
            method: "PUT",
            path: format!("/2022-01-01/osis/updatePipeline/{PIPELINE}"),
            body: Some(json!({ "PipelineConfigurationBody": configuration_body() })),
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "StopPipeline",
            method: "PUT",
            path: format!("/2022-01-01/osis/stopPipeline/{PIPELINE}"),
            body: None,
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "DeletePipeline",
            method: "DELETE",
            path: format!("/2022-01-01/osis/deletePipeline/{PIPELINE}"),
            body: None,
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "GetPipelineChangeProgress",
            method: "GET",
            path: format!("/2022-01-01/osis/getPipelineChangeProgress/{PIPELINE}"),
            body: None,
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "ListTagsForResource",
            method: "GET",
            path: format!(
                "/2022-01-01/osis/listTagsForResource?arn={}",
                encode_label(&pipeline_arn(PIPELINE))
            ),
            body: None,
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "TagResource",
            method: "POST",
            path: format!(
                "/2022-01-01/osis/tagResource?arn={}",
                encode_label(&pipeline_arn(PIPELINE))
            ),
            body: Some(json!({ "Tags": [{ "Key": "team", "Value": "ingest" }] })),
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "GetResourcePolicy",
            method: "GET",
            path: format!(
                "/2022-01-01/osis/resourcePolicy/{}",
                encode_label(&pipeline_arn(PIPELINE))
            ),
            body: None,
            resource: pipeline_arn(PIPELINE),
        },
        Guarded {
            operation: "ListPipelines",
            method: "GET",
            path: "/2022-01-01/osis/listPipelines".to_string(),
            body: None,
            resource: account_resource(),
        },
        Guarded {
            operation: "ListPipelineBlueprints",
            method: "POST",
            path: "/2022-01-01/osis/listPipelineBlueprints".to_string(),
            body: Some(json!({})),
            resource: account_resource(),
        },
        Guarded {
            operation: "GetPipelineBlueprint",
            method: "GET",
            path: "/2022-01-01/osis/getPipelineBlueprint/AWS-ApacheLogPipeline".to_string(),
            body: None,
            resource: account_resource(),
        },
        Guarded {
            operation: "ListPipelineEndpoints",
            method: "GET",
            path: "/2022-01-01/osis/listPipelineEndpoints".to_string(),
            body: None,
            resource: account_resource(),
        },
    ]
}

/// RULE: every operation under the gate takes the decision against its OWN action name and
/// the resource its own request addresses, and a caller whose role carries no policy at all is
/// refused 403 with IAM's default-deny sentence — whatever the operation would otherwise have
/// answered, and whether or not the pipeline it named exists.
#[tokio::test]
async fn every_operation_refuses_a_caller_no_policy_allows() {
    let router = new_router();
    let session_key = given_assumed_session(&router).await;
    given_role_policy(&router, "a role carrying no policy", None).await;

    for Guarded {
        operation,
        method,
        path,
        body,
        resource,
    } in guarded()
    {
        let action = format!("osis:{operation}");
        let refused = call_as(&router, &session_key, method, &path, body.clone()).await;
        assert_eq!(
            (refused.status, refused.error_type.as_str()),
            (403, "AccessDeniedException"),
            "case {operation:?}: expected 403 AccessDeniedException, got {} / {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.message(),
            not_authorized(&session_arn(), &action, &resource, Refusal::DefaultDeny),
            "case {operation:?}: expected IAM's refusal naming this operation's action and \
             resource, got {:?}",
            refused.message()
        );

        // The account's own published credential holds no IAM policies, so this gate does not
        // bound it: whatever it is answered, it is not this refusal.
        let served = call_as(&router, ACCOUNT_KEY_ID, method, &path, body).await;
        assert_ne!(
            (served.status, served.error_type.as_str()),
            (403, "AccessDeniedException"),
            "case {operation:?}: the account's own credential must not be denied, got {} / \
             {:?}",
            served.status,
            served.body
        );
    }
}

/// One row of the documents-in-force table: the document on the calling role, and which
/// refusal — if any — the request then meets.
struct InForce {
    case: &'static str,
    document: Option<Value>,
    refusal: Option<Refusal>,
}

/// RULE: which answer a request gets is the verdict of the documents in force on its
/// principal — an explicit `Deny` wins over any `Allow`, an `Allow` that covers the action and
/// the resource grants the call, and anything else falls to IAM's default deny.
#[tokio::test]
async fn the_documents_in_force_decide_the_request() {
    let router = new_router();
    let session_key = given_assumed_session(&router).await;
    let action = "osis:ValidatePipeline";
    let resource = account_resource();

    let rows = vec![
        InForce {
            case: "no policy at all",
            document: None,
            refusal: Some(Refusal::DefaultDeny),
        },
        InForce {
            case: "an allow of another action of this service, but not this one",
            document: Some(allow(json!("osis:ListPipelines"), json!("*"))),
            refusal: Some(Refusal::DefaultDeny),
        },
        InForce {
            case: "an allow of every action of another service",
            document: Some(allow(json!("es:*"), json!("*"))),
            refusal: Some(Refusal::DefaultDeny),
        },
        InForce {
            case: "an allow of this action scoped to one pipeline, which this call is not",
            document: Some(allow(json!(action), json!(pipeline_arn(PIPELINE)))),
            refusal: Some(Refusal::DefaultDeny),
        },
        InForce {
            case: "an explicit deny of this whole service beside an allow of this action",
            document: Some(json!({
                "Statement": [
                    { "Effect": "Allow", "Action": action, "Resource": "*" },
                    { "Effect": "Deny", "Action": "osis:*", "Resource": "*" },
                ],
            })),
            refusal: Some(Refusal::ExplicitDeny),
        },
        InForce {
            case: "an allow of exactly this action on every resource",
            document: Some(allow(json!(action), json!("*"))),
            refusal: None,
        },
        InForce {
            // IAM compares action names case-insensitively, so the spelling of the allow is
            // not what decides the request.
            case: "an allow of this action spelled in lower case",
            document: Some(allow(json!(action.to_lowercase()), json!("*"))),
            refusal: None,
        },
        InForce {
            case: "an allow of this action on the account's own osis resources",
            document: Some(allow(json!(action), json!(resource.clone()))),
            refusal: None,
        },
        InForce {
            case: "an allow of every action of this service",
            document: Some(allow(json!("osis:*"), json!("*"))),
            refusal: None,
        },
        InForce {
            case: "an allow of every action",
            document: Some(allow(json!("*"), json!("*"))),
            refusal: None,
        },
    ];

    for InForce {
        case,
        document,
        refusal,
    } in rows
    {
        given_role_policy(&router, case, document.as_ref()).await;
        let answered = call_as(
            &router,
            &session_key,
            "POST",
            "/2022-01-01/osis/validatePipeline",
            Some(json!({ "PipelineConfigurationBody": configuration_body() })),
        )
        .await;
        match refusal {
            Some(refusal) => {
                assert_eq!(
                    (answered.status, answered.error_type.as_str()),
                    (403, "AccessDeniedException"),
                    "case {case:?}: expected 403 AccessDeniedException, got {} / {:?}",
                    answered.status,
                    answered.body
                );
                assert_eq!(
                    answered.message(),
                    not_authorized(&session_arn(), action, &resource, refusal),
                    "case {case:?}: expected IAM's wording for this refusal, got {:?}",
                    answered.message()
                );
            }
            None => {
                assert_eq!(
                    answered.status, 200,
                    "case {case:?}: an authorized caller is served, got {} / {:?}",
                    answered.status, answered.body
                );
                assert_eq!(
                    answered.body["isValid"].as_bool(),
                    Some(true),
                    "case {case:?}: expected the operation's own verdict, got {:?}",
                    answered.body
                );
            }
        }
    }
}

/// RULE: the decision precedes every write and every read, so a refused mutation leaves the
/// account exactly as it was — and the same caller, once a matching `Allow` is in force,
/// reaches the operation's own answer.
#[tokio::test]
async fn a_refused_call_changes_nothing_and_a_granted_one_is_served() {
    let router = new_router();
    let session_key = given_assumed_session(&router).await;
    let case = "a create by a caller no policy allows";
    given_role_policy(&router, case, None).await;

    let created = create_as(&router, &session_key, "refused-create-pipeline").await;
    assert_eq!(
        (created.status, created.error_type.as_str()),
        (403, "AccessDeniedException"),
        "case {case:?}: expected 403 AccessDeniedException, got {} / {:?}",
        created.status,
        created.body
    );
    // Nothing was created: the account's own credential, which this gate does not bound, sees
    // no pipeline under that name.
    let names = listed_names(&router, case).await;
    assert!(
        !names.iter().any(|name| name == "refused-create-pipeline"),
        "case {case:?}: a refused create persists nothing, ListPipelines reported {names:?}"
    );

    let case = "the same create once the role may perform it";
    given_role_policy(
        &router,
        case,
        Some(&allow(json!("osis:*"), json!("*"))),
    )
    .await;
    let created = create_as(&router, &session_key, "granted-create-pipeline").await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: expected 200, got {} / {:?}",
        created.status, created.body
    );
    let names = listed_names(&router, case).await;
    assert!(
        names.iter().any(|name| name == "granted-create-pipeline"),
        "case {case:?}: the granted create must persist, ListPipelines reported {names:?}"
    );
}

/// A create signed with `access_key_id`.
async fn create_as(router: &MultiServiceRouter, access_key_id: &str, name: &str) -> Answer {
    call_as(
        router,
        access_key_id,
        "POST",
        "/2022-01-01/osis/createPipeline",
        Some(json!({
            "PipelineName": name,
            "MinUnits": 1,
            "MaxUnits": 2,
            "PipelineConfigurationBody": configuration_body(),
        })),
    )
    .await
}

/// The pipelines the account holds, read with the account's own credential.
async fn listed_names(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let listed = call_as(
        router,
        ACCOUNT_KEY_ID,
        "GET",
        "/2022-01-01/osis/listPipelines",
        None,
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: ListPipelines answered {} / {:?}",
        listed.status, listed.body
    );
    listed.body["Pipelines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|summary| {
            summary["PipelineName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}
