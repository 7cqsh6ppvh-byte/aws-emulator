// SPDX-License-Identifier: CC0-1.0

//! IAM authorization of this service's CONTROL PLANE, over the restJson1 wire.
//!
//! RULE under test: a control-plane request is authorized against the identity-based policies
//! in force on the principal its SIGNING CREDENTIAL speaks for — for the action IAM publishes
//! for that operation (`lambda:<OperationName>`) on the ARN the request ADDRESSES — before the
//! operation reads or writes anything. A request no readable document allows, and one an
//! explicit `Deny` covers, is refused `AccessDeniedException` (HTTP 403) carrying the one
//! sentence IAM words an authorization failure with: a refused read reports nothing, and a
//! refused mutation changes nothing a later caller sees.
//!
//! The decision is the real one: each row's grant is written with IAM's OWN `PutRolePolicy`
//! over the same engine and the caller signs with the access key id `sts:AssumeRole` answered,
//! so the documents the gate reads are the ones those calls wrote. Every claim about what the
//! store holds is read back with the account's own credential, so a write that landed in spite
//! of a refusal fails here.
//!
//! The rows differ along what the rule generalises over: the OPERATION asked for (reads of a
//! function, of one of its published versions, of an alias, of its tags, of a layer version, a
//! listing of the account's functions, a listing narrowed to one function, and a mutation — each
//! with its own action, its own HTTP method and its own kind of addressed resource), and WHICH
//! of IAM's rules decided it (a grant on the resource addressed, a grant on every resource, a
//! grant written about another resource, a grant of another action, and an explicit `Deny`
//! beside a wildcard allow).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::capacity_provider_authorization::xml_element;
use crate::event_source_mapping_role_access::form_encode;
use crate::function_lifecycle::{
    create_function, function_arn, make_activation_due, package_bytes, zip_file, Answer, ACCOUNT,
    REGION, ROLE,
};

/// The function every row addresses, and another one of the same account, which a grant
/// written about the wrong resource names.
const FUNCTION: &str = "cpa-ledger";
const OTHER_FUNCTION: &str = "cpa-other";

/// The function no row creates, which the "reports nothing" test addresses.
const ABSENT_FUNCTION: &str = "cpa-absent";

/// The alias and the layer the rows that address one name.
const ALIAS: &str = "live";
const LAYER: &str = "cpa-shared";

/// The published version every row that addresses one names: `PublishVersion` numbers a
/// function's first published version `1`.
const VERSION: &str = "1";

/// The role every row's grant is written on, and the name of its inline policy.
/// `iam:PutRolePolicy` REPLACES the policy of that name, so one role is re-judged row by row.
const ROLE_NAME: &str = "cpa-caller";
const POLICY_NAME: &str = "inline";

/// The session name the role is assumed under.
const SESSION: &str = "probe";

/// The access key id standing for the account's own published credential: neither STS nor IAM
/// holds a record for it, so it resolves to the account's own identity, which holds no IAM
/// policies — the position AWS account root credentials are in. Every fixture is built with
/// it, because this gate serves it.
const ACCOUNT_KEY_ID: &str = "AKIDTESTONLYACCOUNT1";

/// The wire name and status of the refusal, which no operation of this service models: the
/// service answers the AWS common `AccessDeniedException` at HTTP 403.
const ACCESS_DENIED: &str = "AccessDeniedException";
const ACCESS_DENIED_STATUS: u16 = 403;

/// The reserved concurrency the mutation row asks for, inside the model's
/// `@range(min: 0)` for `ReservedConcurrentExecutions`.
const REQUESTED_CONCURRENCY: i64 = 1;

/// The ARN the account holds the role under, and the principal a session of it speaks for —
/// what a refusal names.
fn role_arn(role: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{role}")
}

fn session_arn(role: &str) -> String {
    format!("arn:aws:sts::{ACCOUNT}:assumed-role/{role}/{SESSION}")
}

/// The ARN of the layer version the layer rows address, as the model's `LayerVersionArn`
/// pattern spells it.
fn layer_version_arn() -> String {
    format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:{LAYER}:{VERSION}")
}

/// Lambda beside the IAM and STS services over ONE shared engine, which is what `core/router`
/// assembles, with the engine itself so a row can bring the clock's own work forward.
fn router_with_identity() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (engine, router)
}

/// One Lambda request signed with `access_key_id`.
async fn lambda(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    uri: &str,
    body: &Value,
) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the request body serializes")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("http://lambda.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/lambda/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// One `awsQuery` call to IAM or STS, signed with the account's own credential, percent-encoded
/// by this crate's one test-side encoder ([`form_encode`]).
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.amazonaws.com/"))
        .header("host", format!("{signing_name}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY_ID}/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// Write `document` on the role as its inline policy through `iam:PutRolePolicy`, which
/// REPLACES the policy of that name — so the next request is decided on this document alone.
async fn given_role_policy(router: &MultiServiceRouter, case: &str, document: &Value) {
    let (status, body) = query(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", ROLE_NAME.to_string()),
            ("PolicyName", POLICY_NAME.to_string()),
            ("PolicyDocument", document.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy must succeed, got {status} {body}"
    );
}

/// Create the caller's role and assume it: the answer is the access key id of the session,
/// which is the credential every row signs its call with.
async fn given_assumed_role(router: &MultiServiceRouter) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, body) = query(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", ROLE_NAME.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateRole must succeed, got {status} {body}"
    );
    let (status, body) = query(
        router,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            ("RoleArn", role_arn(ROLE_NAME)),
            ("RoleSessionName", SESSION.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: AssumeRole must succeed, got {status} {body}"
    );
    xml_element(&body, "AccessKeyId")
        .unwrap_or_else(|| panic!("setup: AssumeRole must answer an AccessKeyId, got {body}"))
}

/// Create the function `name` with the account's own credential, which this gate serves.
async fn given_function(router: &MultiServiceRouter, name: &str) {
    // The create resolves the execution role against this account's IAM before it stores
    // anything, and IAM is mounted here, so the role is provisioned through its own
    // `CreateRole` first
    // (`crate::event_source_mapping_role_access::given_execution_role`).
    crate::event_source_mapping_role_access::given_execution_role(router, name, ROLE).await;
    let created = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(&package_bytes(64)) },
        }),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "setup: CreateFunction({name:?}) must succeed, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// Publish a version of the function and alias it, with the account's own credential: the two
/// qualified identities the qualified rows address.
async fn given_published_identities(router: &MultiServiceRouter) {
    let published = lambda(
        router,
        ACCOUNT_KEY_ID,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/versions"),
        &json!({}),
    )
    .await;
    assert_eq!(
        published.status, 201,
        "setup: PublishVersion must succeed, got {} {}",
        published.status,
        String::from_utf8_lossy(&published.body)
    );
    assert_eq!(
        published.string("Version").as_deref(),
        Some(VERSION),
        "setup: the first published version must be {VERSION:?}, got {}",
        String::from_utf8_lossy(&published.body)
    );
    let aliased = lambda(
        router,
        ACCOUNT_KEY_ID,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/aliases"),
        &json!({ "Name": ALIAS, "FunctionVersion": VERSION }),
    )
    .await;
    assert_eq!(
        aliased.status, 201,
        "setup: CreateAlias must succeed, got {} {}",
        aliased.status,
        String::from_utf8_lossy(&aliased.body)
    );
}

/// Publish one version of the layer the layer rows address, with the account's own credential.
async fn given_layer_version(router: &MultiServiceRouter) {
    let published = lambda(
        router,
        ACCOUNT_KEY_ID,
        "POST",
        &format!("/2018-10-31/layers/{LAYER}/versions"),
        &json!({ "Content": { "ZipFile": zip_file(&package_bytes(48)) } }),
    )
    .await;
    assert_eq!(
        published.status, 201,
        "setup: PublishLayerVersion must succeed, got {} {}",
        published.status,
        String::from_utf8_lossy(&published.body)
    );
}

/// Tag the function with the account's own credential, so the tag read has something to
/// report.
async fn given_tag(router: &MultiServiceRouter) {
    let tagged = lambda(
        router,
        ACCOUNT_KEY_ID,
        "POST",
        &format!("/2017-03-31/tags/{}", function_arn(FUNCTION)),
        &json!({ "Tags": { "team": "payments" } }),
    )
    .await;
    assert_eq!(
        tagged.status, 204,
        "setup: TagResource must succeed, got {} {}",
        tagged.status,
        String::from_utf8_lossy(&tagged.body)
    );
}

/// The reserved concurrency the store holds for the function, as `GetFunctionConcurrency`
/// reports it with the account's own credential — `None` when the function carries none.
async fn stored_concurrency(router: &MultiServiceRouter) -> Option<i64> {
    let read = lambda(
        router,
        ACCOUNT_KEY_ID,
        "GET",
        &format!("/2019-09-30/functions/{FUNCTION}/concurrency"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "GetFunctionConcurrency as the account must be served, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    read.json()
        .get("ReservedConcurrentExecutions")
        .and_then(Value::as_i64)
}

/// Remove the function's reserved concurrency with the account's own credential, so the next
/// mutation row starts from a function that carries none.
async fn without_concurrency(router: &MultiServiceRouter) {
    let removed = lambda(
        router,
        ACCOUNT_KEY_ID,
        "DELETE",
        &format!("/2017-10-31/functions/{FUNCTION}/concurrency"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        removed.status, 204,
        "DeleteFunctionConcurrency as the account must be served, got {} {}",
        removed.status,
        String::from_utf8_lossy(&removed.body)
    );
}

/// One operation of the control-plane surface: how a request to it is made, the action it is
/// performed under, the resource it addresses, and what a served call answers.
#[derive(Clone, Copy, Debug)]
enum Call {
    GetFunction,
    GetPublishedVersion,
    GetAlias,
    GetConfiguration,
    ListVersions,
    ListTags,
    ListFunctions,
    ListMappingsOfFunction,
    GetLayerVersion,
    PutConcurrency,
}

impl Call {
    /// Every row's call.
    const ALL: [Self; 10] = [
        Self::GetFunction,
        Self::GetPublishedVersion,
        Self::GetAlias,
        Self::GetConfiguration,
        Self::ListVersions,
        Self::ListTags,
        Self::ListFunctions,
        Self::ListMappingsOfFunction,
        Self::GetLayerVersion,
        Self::PutConcurrency,
    ];

    /// The operation's own name, which also names the IAM action a policy states about it.
    fn operation(self) -> &'static str {
        match self {
            Self::GetFunction | Self::GetPublishedVersion => "GetFunction",
            Self::GetAlias => "GetAlias",
            Self::GetConfiguration => "GetFunctionConfiguration",
            Self::ListVersions => "ListVersionsByFunction",
            Self::ListTags => "ListTags",
            Self::ListFunctions => "ListFunctions",
            Self::ListMappingsOfFunction => "ListEventSourceMappings",
            Self::GetLayerVersion => "GetLayerVersion",
            Self::PutConcurrency => "PutFunctionConcurrency",
        }
    }

    /// The IAM action the call is performed under: `lambda:<OperationName>`, which is what the
    /// IAM Service Authorization Reference publishes for each of these ("Actions defined by AWS
    /// Lambda").
    fn action(self) -> String {
        format!("lambda:{}", self.operation())
    }

    /// The HTTP method and path the request is made at, from each operation's own `@http`
    /// binding (`smithy_query(query="digest")`).
    fn method(self) -> &'static str {
        match self {
            Self::PutConcurrency => "PUT",
            _ => "GET",
        }
    }

    fn uri(self) -> String {
        match self {
            Self::GetFunction => format!("/2015-03-31/functions/{FUNCTION}"),
            Self::GetPublishedVersion => {
                format!("/2015-03-31/functions/{FUNCTION}?Qualifier={VERSION}")
            }
            Self::GetAlias => format!("/2015-03-31/functions/{FUNCTION}/aliases/{ALIAS}"),
            Self::GetConfiguration => format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            Self::ListVersions => format!("/2015-03-31/functions/{FUNCTION}/versions"),
            Self::ListTags => format!("/2017-03-31/tags/{}", function_arn(FUNCTION)),
            Self::ListFunctions => "/2015-03-31/functions".to_string(),
            Self::ListMappingsOfFunction => {
                format!("/2015-03-31/event-source-mappings?FunctionName={FUNCTION}")
            }
            Self::GetLayerVersion => {
                format!("/2018-10-31/layers/{LAYER}/versions/{VERSION}")
            }
            Self::PutConcurrency => format!("/2017-10-31/functions/{FUNCTION}/concurrency"),
        }
    }

    /// The body the request carries, and the JSON null for the reads, which carry none.
    fn body(self) -> Value {
        match self {
            Self::PutConcurrency => {
                json!({ "ReservedConcurrentExecutions": REQUESTED_CONCURRENCY })
            }
            _ => Value::Null,
        }
    }

    /// The status a SERVED call answers, from each operation's own modelled success code.
    fn served_status(self) -> u16 {
        200
    }

    /// The resource the call is judged against: the ARN of the identity it addresses, and the
    /// any-resource wildcard for the listing that addresses no resource of its own.
    fn resource(self) -> String {
        match self {
            Self::GetFunction | Self::GetConfiguration | Self::ListVersions | Self::ListTags => {
                function_arn(FUNCTION)
            }
            Self::GetPublishedVersion => format!("{}:{VERSION}", function_arn(FUNCTION)),
            Self::GetAlias => format!("{}:{ALIAS}", function_arn(FUNCTION)),
            // A listing that names a function NARROWS what it reports to that function, and is
            // judged against it: the member is the function this call is about, however it is
            // bound.
            Self::ListMappingsOfFunction => function_arn(FUNCTION),
            Self::ListFunctions => "*".to_string(),
            Self::GetLayerVersion => layer_version_arn(),
            Self::PutConcurrency => function_arn(FUNCTION),
        }
    }

    /// Whether the call MUTATES the store, which is what the read-back below checks.
    fn mutates(self) -> bool {
        matches!(self, Self::PutConcurrency)
    }
}

/// A policy document with one statement per `(effect, action, resource)` triple.
fn policy(statements: &[(&str, String, String)]) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": statements
            .iter()
            .map(|(effect, action, resource)| json!({
                "Effect": effect,
                "Action": action,
                "Resource": resource,
            }))
            .collect::<Vec<Value>>(),
    })
}

/// One grant the rows are judged under: what makes it different, the document in force, and
/// whether it permits the call.
struct Grant {
    case: &'static str,
    /// The document, built from the call it is written about.
    document: fn(Call) -> Value,
    /// Whether the call is served.
    served: bool,
    /// The clause the refusal ends in, for a grant that does not permit it.
    clause: Option<fn(Call) -> String>,
}

/// The clause IAM's refusal ends in when no readable statement allows the action.
fn no_grant(call: Call) -> String {
    format!(
        "because no identity-based policy allows the {} action",
        call.action()
    )
}

/// The clause it ends in when a statement DENIES the action.
fn explicit_deny(_call: Call) -> String {
    "with an explicit deny in an identity-based policy".to_string()
}

/// The grants every call above is judged under.
fn grants() -> Vec<Grant> {
    vec![
        Grant {
            case: "the action on the resource the request addresses",
            document: |call| policy(&[("Allow", call.action(), call.resource())]),
            served: true,
            clause: None,
        },
        Grant {
            case: "every action of this service on every resource",
            document: |_call| policy(&[("Allow", "lambda:*".to_string(), "*".to_string())]),
            served: true,
            clause: None,
        },
        Grant {
            case: "the action on ANOTHER resource of the same account",
            document: |call| {
                policy(&[(
                    "Allow",
                    call.action(),
                    function_arn(OTHER_FUNCTION),
                )])
            },
            served: false,
            clause: Some(no_grant),
        },
        Grant {
            case: "another action of this service on every resource",
            document: |_call| {
                policy(&[(
                    "Allow",
                    "lambda:DeleteFunction".to_string(),
                    "*".to_string(),
                )])
            },
            served: false,
            clause: Some(no_grant),
        },
        Grant {
            case: "a wildcard allow with the action denied beside it",
            document: |call| {
                policy(&[
                    ("Allow", "lambda:*".to_string(), "*".to_string()),
                    ("Deny", call.action(), "*".to_string()),
                ])
            },
            served: false,
            clause: Some(explicit_deny),
        },
    ]
}

/// The sentence IAM refuses an unauthorized request with, spelled out here rather than read
/// from the code under test: the principal, the action, the resource and the rule that
/// withheld the grant.
fn refusal_message(principal: &str, action: &str, resource: &str, clause: &str) -> String {
    format!("User: {principal} is not authorized to perform: {action} on resource: {resource} {clause}")
}

/// RULE: every control-plane call is decided on the documents in force on the principal that
/// signed it, for its own action on the resource it addresses — and a call no document allows
/// is refused 403 `AccessDeniedException` carrying IAM's sentence, having read and written
/// nothing.
#[tokio::test]
async fn every_control_plane_call_is_decided_on_the_documents_in_force() {
    let (engine, router) = router_with_identity();
    given_function(&router, FUNCTION).await;
    given_function(&router, OTHER_FUNCTION).await;
    make_activation_due(&engine);
    given_published_identities(&router).await;
    given_layer_version(&router).await;
    given_tag(&router).await;
    let access_key_id = given_assumed_role(&router).await;
    let principal = session_arn(ROLE_NAME);

    for grant in grants() {
        for call in Call::ALL {
            let case = format!("{} under {:?}", grant.case, call);
            given_role_policy(&router, &case, &(grant.document)(call)).await;
            if call.mutates() {
                without_concurrency(&router).await;
            }
            let answered = lambda(
                &router,
                &access_key_id,
                call.method(),
                &call.uri(),
                &call.body(),
            )
            .await;
            let body = String::from_utf8_lossy(&answered.body).to_string();
            if grant.served {
                assert_eq!(
                    answered.status,
                    call.served_status(),
                    "case {case:?}: expected the call to be served, got {} {body}",
                    answered.status
                );
            } else {
                assert_eq!(
                    answered.status, ACCESS_DENIED_STATUS,
                    "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {} {body}",
                    answered.status
                );
                assert_eq!(
                    answered.error_code(),
                    ACCESS_DENIED,
                    "case {case:?}: expected the {ACCESS_DENIED} code, got {body}"
                );
                let clause = (grant.clause.expect("a refusing grant names its clause"))(call);
                let expected = refusal_message(
                    &principal,
                    &call.action(),
                    &call.resource(),
                    &clause,
                );
                let stated = answered
                    .string("Message")
                    .or_else(|| answered.string("message"))
                    .unwrap_or_default();
                assert_eq!(
                    stated, expected,
                    "case {case:?}: expected the message {expected:?}, got {stated:?}"
                );
            }
            if call.mutates() {
                let held = stored_concurrency(&router).await;
                let expected = grant.served.then_some(REQUESTED_CONCURRENCY);
                assert_eq!(
                    held, expected,
                    "case {case:?}: expected the store to hold {expected:?} reserved \
                     concurrency, got {held:?}"
                );
            }
        }
    }
}

/// RULE: the decision is taken AHEAD of the service reading what the request asks for, so a
/// caller no document allows is refused whether or not the resource it named exists — and the
/// same request under a grant is answered by the operation itself.
#[tokio::test]
async fn a_refused_read_tells_the_caller_nothing_about_what_the_account_holds() {
    let (_engine, router) = router_with_identity();
    given_function(&router, FUNCTION).await;
    let access_key_id = given_assumed_role(&router).await;
    let principal = session_arn(ROLE_NAME);
    let action = "lambda:GetFunction";

    // (case, the function the read addresses, the status an UNAUTHORIZED read answers)
    let rows: &[(&str, &str)] = &[
        ("a function the account holds", FUNCTION),
        ("a function the account holds none of", ABSENT_FUNCTION),
    ];

    given_role_policy(
        &router,
        "no grant at all",
        &policy(&[(
            "Allow",
            "lambda:DeleteFunction".to_string(),
            "*".to_string(),
        )]),
    )
    .await;
    for (case, name) in rows {
        let answered = lambda(
            &router,
            &access_key_id,
            "GET",
            &format!("/2015-03-31/functions/{name}"),
            &Value::Null,
        )
        .await;
        let body = String::from_utf8_lossy(&answered.body).to_string();
        assert_eq!(
            answered.status, ACCESS_DENIED_STATUS,
            "case {case:?}: expected HTTP {ACCESS_DENIED_STATUS}, got {} {body}",
            answered.status
        );
        let expected = refusal_message(
            &principal,
            action,
            &function_arn(name),
            &format!("because no identity-based policy allows the {action} action"),
        );
        let stated = answered
            .string("Message")
            .or_else(|| answered.string("message"))
            .unwrap_or_default();
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the message {expected:?}, got {stated:?}"
        );
    }

    // The SAME two reads under a grant: the one the account holds is served, and the one it
    // does not is the operation's own 404 — which is what makes the refusals above a decision
    // about the caller rather than about the resource.
    given_role_policy(
        &router,
        "the read on every resource",
        &policy(&[("Allow", action.to_string(), "*".to_string())]),
    )
    .await;
    for (case, name, expected_status) in [
        ("a function the account holds", FUNCTION, 200),
        ("a function the account holds none of", ABSENT_FUNCTION, 404),
    ] {
        let answered = lambda(
            &router,
            &access_key_id,
            "GET",
            &format!("/2015-03-31/functions/{name}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            answered.status,
            expected_status,
            "case {case:?} under a grant: expected HTTP {expected_status}, got {} {}",
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
    }
}

/// RULE: the principal a call speaks for is the one its signing credential speaks for, so the
/// grant in force follows the credential: the account's own published credential, which holds
/// no IAM policy, is served, and a session of a role carrying no grant is not.
#[tokio::test]
async fn the_grant_in_force_follows_the_credential_the_request_is_signed_with() {
    let (_engine, router) = router_with_identity();
    given_function(&router, FUNCTION).await;
    let access_key_id = given_assumed_role(&router).await;
    given_role_policy(
        &router,
        "no grant at all",
        &policy(&[(
            "Allow",
            "lambda:DeleteFunction".to_string(),
            "*".to_string(),
        )]),
    )
    .await;
    let uri = format!("/2015-03-31/functions/{FUNCTION}");

    // (case, the credential the read is signed with, the status it answers)
    let rows: Vec<(&str, &str, u16)> = vec![
        ("the account's own published credential", ACCOUNT_KEY_ID, 200),
        (
            "a session of a role whose policy allows the action nowhere",
            access_key_id.as_str(),
            ACCESS_DENIED_STATUS,
        ),
    ];
    for (case, credential, expected) in rows {
        let answered = lambda(&router, credential, "GET", &uri, &Value::Null).await;
        assert_eq!(
            answered.status, expected,
            "case {case:?}: expected HTTP {expected}, got {} {}",
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
    }
}
