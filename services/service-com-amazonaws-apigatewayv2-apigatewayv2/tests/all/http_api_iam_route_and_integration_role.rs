// SPDX-License-Identifier: CC0-1.0

//! The TWO IAM decisions an `AWS_IAM` route of a deployed HTTP api stage with a first-class
//! Amazon SQS integration turns on: whether its CALLER may invoke that route, and whether the
//! ROLE its integration names is one API Gateway may assume.
//!
//! The RULES every table below is one slice of:
//!
//! 1. **a route whose `AuthorizationType` is `AWS_IAM` is AUTHORIZED as well as
//!    authenticated: the gateway decides `execute-api:Invoke` on THAT ROUTE's own
//!    `execute-api` resource ARN — `arn:aws:execute-api:{region}:{account}:{api-id}/{stage}/
//!    {method}/{path}` — for the principal the presented credential speaks for, and a caller
//!    no policy in force on that principal allows is refused `403` `{"message":"Forbidden"}`
//!    with the route's integration never performed**. Authorization is therefore per route: a
//!    policy naming one route of an api admits that route and no sibling of it;
//! 2. **the credential an integration's call is made with is a session of the role its
//!    `CredentialsArn` names, which exists only where that role's own trust policy lets the
//!    API Gateway service principal perform `sts:AssumeRole`** — so a role this account's IAM
//!    holds that the gateway may not assume performs nothing at all, which is the gateway's
//!    own `500` `{"message":"Internal Server Error"}`, while a role nothing can be shown about
//!    is not refused on.
//!
//! Nothing asserted here is a value this emulator fills in: every delivery is read back off
//! the queue AMAZON SQS holds, every policy and every role is the record IAM's own operations
//! wrote, and the credential each row presents is the access key `iam:CreateAccessKey` minted
//! — which is why the rows run on the estate
//! [`crate::http_api_service_action_integration`] mounts (this service, Amazon SQS, IAM and
//! the token service over one engine).
//!
//! What this suite does NOT own: whether a presented SIGNATURE verifies at all
//! (`http_api_signed_invoke.rs`), and the WIRE FORM a refusal the queue api stated is relayed
//! in (`http_api_sqs_subtype_refusal_wire_form.rs`, which pins the `ErrorResponse` document
//! the `AccessDenied` of a role without the send permission reaches the caller as).

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::http_api_service_action_integration::{grant, subtype_integration, Emulator, REGION};
use crate::portal_identity_authorization::xml_element;

/// The subtype every integration below names, and the one queue action it performs.
const SEND_MESSAGE_SUBTYPE: &str = "SQS-SendMessage";
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The service principal API Gateway assumes an integration's role as, which that role's
/// trust policy has to admit.
const GATEWAY_PRINCIPAL: &str = "apigateway.amazonaws.com";

/// The action a trust policy has to name for the principal it names to be able to assume the
/// role (`sts:AssumeRole`, "the trust relationship policy document that grants an entity
/// permission to assume the role", `CreateRole$AssumeRolePolicyDocument`).
const ASSUME_ROLE_ACTION: &str = "sts:AssumeRole";

/// The IAM action an invoke of a route asks for: AWS publishes the `execute-api` endpoint's
/// invoke permission as `execute-api:Invoke`.
const INVOKE_ACTION: &str = "execute-api:Invoke";

/// Another action of the same service, which a statement naming it grants no invoke of
/// ("execute-api:ManageConnections", the action AWS publishes the `@connections` management
/// api under).
const MANAGE_CONNECTIONS_ACTION: &str = "execute-api:ManageConnections";

/// The stage the api below is deployed to, whose name the route ARNs carry.
const STAGE: &str = "$default";

/// The two routes of the api, and the paths a client posts to.
const FIRST_ROUTE: (&str, &str) = ("POST /first", "/first");
const SECOND_ROUTE: (&str, &str) = ("POST /second", "/second");

/// The status and sentence an `execute-api` endpoint answers a request whose credential did
/// not admit the call.
const FORBIDDEN: u16 = 403;
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The status and sentence it answers for an integration that produced no response at all —
/// which is what a role the gateway cannot assume leaves it with.
const INTEGRATION_FAULT: u16 = 500;
const INTEGRATION_FAULT_MESSAGE: &str = "Internal Server Error";

/// The status a performed action's own answer carries.
const PERFORMED: u16 = 200;

/// An access key id of the shape AWS mints long-term credentials under that neither the token
/// service nor IAM holds a record of, which is the account's own published credential.
const UNHELD_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// How long a poll waits for the queue's backlog to reach the count a row expects, and how
/// long one turn of it waits before looking again.
///
/// Generous on purpose: what is waited for is the CONDITION — the count the queue reports —
/// re-read until it holds, so a slow or loaded host only takes more turns of the loop.
const POLL_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// A trust document admitting `principal` the action `action` on the role, with `effect`.
fn trust_document(effect: &str, action: &str, principal: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": effect,
            "Principal": { "Service": principal },
            "Action": action,
        }],
    })
    .to_string()
}

/// The trust document a role an integration names carries when API Gateway may assume it.
fn gateway_trust() -> String {
    trust_document("Allow", ASSUME_ROLE_ACTION, GATEWAY_PRINCIPAL)
}

/// One role of this account named `name`, carrying `trust` as its trust policy and a grant of
/// [`SEND_MESSAGE_ACTION`] as its inline identity policy — written with IAM's own operations,
/// so the role a session is minted of is the record `iam:CreateRole` wrote. Answers its ARN.
async fn role_trusting(emulator: &Emulator, case: &str, name: &str, trust: &str) -> String {
    emulator
        .iam(
            case,
            "CreateRole",
            &[
                ("RoleName", name.to_string()),
                ("AssumeRolePolicyDocument", trust.to_string()),
            ],
        )
        .await;
    emulator
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", name.to_string()),
                ("PolicyName", "may-send".to_string()),
                (
                    "PolicyDocument",
                    json!({ "Version": "2012-10-17", "Statement": grant(SEND_MESSAGE_ACTION) })
                        .to_string(),
                ),
            ],
        )
        .await;
    format!(
        "arn:aws:iam::{}:role/{name}",
        ::engine::emulator_account_id()
    )
}

/// One IAM user carrying `statements` as its inline identity policy (or none at all), and the
/// ACCESS KEY `iam:CreateAccessKey` minted for it — the credential a row presents, which is
/// what makes the decision below one about a principal this account holds.
async fn principal(
    emulator: &Emulator,
    case: &str,
    user_name: &str,
    statements: Option<Value>,
) -> String {
    emulator
        .iam(case, "CreateUser", &[("UserName", user_name.to_string())])
        .await;
    if let Some(statements) = statements {
        emulator
            .iam(
                case,
                "PutUserPolicy",
                &[
                    ("UserName", user_name.to_string()),
                    ("PolicyName", "may-invoke".to_string()),
                    (
                        "PolicyDocument",
                        json!({ "Version": "2012-10-17", "Statement": statements }).to_string(),
                    ),
                ],
            )
            .await;
    }
    let answered = emulator
        .iam_answered(case, "CreateAccessKey", &[("UserName", user_name.to_string())])
        .await;
    // The access key id is a value only IAM's own answer carries, read through this target's
    // one reader of an awsQuery element.
    xml_element(&answered, "AccessKeyId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateAccessKey answered no key: {answered}"))
}

/// The `Authorization` field a client presenting `access_key_id` to the `execute-api` data
/// plane sends: the credential scope alone, under the signing name an invoke of a deployed
/// stage is signed under. The estate verifies no signature, so what this carries is WHO the
/// request claims to be — which is what the decision under test is taken about.
fn presenting(access_key_id: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/execute-api/\
         aws4_request, SignedHeaders=host, Signature=not-verified"
    )
}

/// The `execute-api` resource ARN of one route of `api_id`: the form AWS publishes for an
/// `execute-api` resource, `{api-id}/{stage}/{method}/{path}` after the account field, which
/// is what a statement about one route of an api names.
fn route_arn(api_id: &str, stage: &str, method: &str, path: &str) -> String {
    format!(
        "arn:aws:execute-api:{REGION}:{}:{api_id}/{stage}/{method}{path}",
        ::engine::emulator_account_id()
    )
}

/// A statement allowing or denying `action` on `resources`.
fn statement(effect: &str, action: &str, resources: &[String]) -> Value {
    json!({ "Effect": effect, "Action": action, "Resource": resources })
}

/// An api carrying ONE `SQS-SendMessage` route per entry of `routes`, each performed under
/// `credentials_arn` against the queue at `queue_url` with the request's own `message` member
/// as the body, deployed to [`STAGE`] with auto-deploy on.
///
/// Answers `(ApiId, the address its ApiEndpoint announces)`.
async fn deploy(
    emulator: &Emulator,
    case: &str,
    queue_url: &str,
    credentials_arn: &str,
    routes: &[(&str, &str)],
    authorization_type: &str,
) -> (String, String) {
    let (status, api) = emulator
        .control(
            "POST",
            "/v2/apis",
            Some(json!({ "name": "iam-scoped-api", "protocolType": "HTTP" })),
        )
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let announced = api["apiEndpoint"].as_str().unwrap_or_default().to_string();
    for (route_key, path) in routes {
        let (status, created) = emulator
            .control(
                "POST",
                &format!("/v2/apis/{api_id}/integrations"),
                Some(subtype_integration(
                    SEND_MESSAGE_SUBTYPE,
                    Some(credentials_arn),
                    json!({
                        "QueueUrl": queue_url,
                        // The body names the route that delivered it, so what the queue holds
                        // says WHICH route ran.
                        "MessageBody": format!("delivered by {path}"),
                    }),
                )),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateIntegration answered {status} {created}"
        );
        let integration_id = created["integrationId"].as_str().unwrap_or_default();
        let (status, route) = emulator
            .control(
                "POST",
                &format!("/v2/apis/{api_id}/routes"),
                Some(json!({
                    "routeKey": route_key,
                    "authorizationType": authorization_type,
                    "target": format!("integrations/{integration_id}"),
                })),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute({route_key}) answered {status} {route}"
        );
    }
    let (status, stage) = emulator
        .control(
            "POST",
            &format!("/v2/apis/{api_id}/stages"),
            Some(json!({ "stageName": STAGE, "autoDeploy": true })),
        )
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage answered {status} {stage}"
    );
    (api_id, announced)
}

/// The queue once it reports `expected` messages waiting: the backlog is re-read until that
/// holds, or until a deadline far beyond any span this emulator owes has passed.
async fn until_waiting(emulator: &Emulator, case: &str, url: &str, expected: i64) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let waiting = emulator.waiting(case, url).await;
        if waiting == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {expected} message(s) waiting on the queue, got {waiting}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE 1: the invoke of an `AWS_IAM` route is authorized against THAT ROUTE's own
/// `execute-api` ARN for the principal the presented credential speaks for — so a caller
/// whose policies name one route is served that route, refused `403`
/// `{"message":"Forbidden"}` on every sibling, and the refused route's integration delivers
/// nothing.
#[tokio::test]
async fn an_aws_iam_route_serves_only_the_invoke_its_callers_policies_allow() {
    let case = "an AWS_IAM route scoped by its caller's policies";
    let emulator = Emulator::new();
    // The integration's own role: assumable by the gateway and allowed the send, so the only
    // decision a row below turns on is the CALLER's.
    let role = emulator.role(case, Some(grant(SEND_MESSAGE_ACTION))).await;
    let url = emulator
        .queue_without_a_visibility_window(case, "scoped-route-queue")
        .await;
    let (api_id, announced) = deploy(
        &emulator,
        case,
        &url,
        &role,
        &[FIRST_ROUTE, SECOND_ROUTE],
        "AWS_IAM",
    )
    .await;
    let first = route_arn(&api_id, STAGE, "POST", FIRST_ROUTE.1);
    let second = route_arn(&api_id, STAGE, "POST", SECOND_ROUTE.1);
    // Every route of the api, as a statement names them with the any-run wildcard AWS
    // documents for an `execute-api` resource.
    let every_route = format!(
        "arn:aws:execute-api:{REGION}:{}:{api_id}/*",
        ::engine::emulator_account_id()
    );
    // The same route with the STAGE left to a wildcard, which is how a policy written for an
    // api whose stages are not fixed names one route of it.
    let first_on_any_stage = route_arn(&api_id, "*", "POST", FIRST_ROUTE.1);

    /// One row: the identity policy the caller carries, and the answer each of the two routes
    /// then owes it.
    struct Row {
        case: &'static str,
        user: &'static str,
        /// The statements of the caller's inline policy, and `None` for a principal carrying
        /// no policy at all. Built where the row is, because every one of them names an ARN
        /// of the api this test created.
        statements: Option<Value>,
        /// The status the first route answers, and the status the second route answers.
        first: u16,
        second: u16,
    }
    // The rows differ along what the rule generalises over: WHICH resource form the grant
    // names (one route's own ARN, every route of the api, the route on any stage, another
    // route's ARN), WHICH action it names, the EFFECT it states (an allow, an allow beside an
    // explicit deny), and a principal carrying no policy at all.
    let rows: Vec<Row> = vec![
        Row {
            case: "an Allow naming the first route's own ARN",
            user: "names-the-first-route",
            statements: Some(json!([statement(
                "Allow",
                INVOKE_ACTION,
                ::std::slice::from_ref(&first)
            )])),
            first: PERFORMED,
            second: FORBIDDEN,
        },
        Row {
            case: "an Allow naming every route of the api",
            user: "names-every-route",
            statements: Some(json!([statement(
                "Allow",
                INVOKE_ACTION,
                ::std::slice::from_ref(&every_route)
            )])),
            first: PERFORMED,
            second: PERFORMED,
        },
        Row {
            case: "an Allow naming the first route on any stage",
            user: "names-the-route-on-any-stage",
            statements: Some(json!([statement(
                "Allow",
                INVOKE_ACTION,
                ::std::slice::from_ref(&first_on_any_stage)
            )])),
            first: PERFORMED,
            second: FORBIDDEN,
        },
        Row {
            case: "an Allow naming the second route's own ARN",
            user: "names-the-second-route",
            statements: Some(json!([statement(
                "Allow",
                INVOKE_ACTION,
                ::std::slice::from_ref(&second)
            )])),
            first: FORBIDDEN,
            second: PERFORMED,
        },
        Row {
            case: "an Allow of another action of this service on every route",
            user: "names-another-action",
            statements: Some(json!([statement(
                "Allow",
                MANAGE_CONNECTIONS_ACTION,
                ::std::slice::from_ref(&every_route)
            )])),
            first: FORBIDDEN,
            second: FORBIDDEN,
        },
        Row {
            case: "an Allow of both routes beside an explicit Deny of the first",
            user: "denied-the-first-route",
            statements: Some(json!([
                statement("Allow", INVOKE_ACTION, &[first.clone(), second.clone()]),
                statement("Deny", INVOKE_ACTION, ::std::slice::from_ref(&first)),
            ])),
            first: FORBIDDEN,
            second: PERFORMED,
        },
        Row {
            case: "a principal carrying no policy at all",
            user: "carries-no-policy",
            statements: None,
            first: FORBIDDEN,
            second: FORBIDDEN,
        },
    ];

    let mut waiting = 0;
    let mut delivered: Vec<String> = Vec::new();
    for row in rows {
        let access_key = principal(&emulator, row.case, row.user, row.statements).await;
        let credential = presenting(&access_key);
        for ((route_key, path), expected) in [(FIRST_ROUTE, row.first), (SECOND_ROUTE, row.second)]
        {
            let (status, _media_type, answered) = emulator
                .answered(
                    &announced,
                    path,
                    &[("authorization", credential.as_str())],
                    "",
                )
                .await;
            assert_eq!(
                status, expected,
                "case {:?} [{route_key}]: expected {expected}, got {status} {answered}",
                row.case
            );
            if status == FORBIDDEN {
                assert_eq!(
                    answered["message"],
                    json!(FORBIDDEN_MESSAGE),
                    "case {:?} [{route_key}]: expected the endpoint's own refusal, got \
                     {answered}",
                    row.case
                );
            } else {
                waiting += 1;
                delivered.push(format!("delivered by {path}"));
            }
            // Whether the route's integration RAN at all, read off the queue that service
            // holds: a refused invoke delivers nothing, so the backlog only grows for the
            // invokes the caller's policies allowed.
            until_waiting(&emulator, row.case, &url, waiting).await;
        }
    }
    // And what the queue holds at the end is exactly the sends the admitted invokes made.
    let mut bodies: Vec<String> = emulator
        .drained(case, &url)
        .await
        .iter()
        .map(|body| body.as_str().unwrap_or_default().to_string())
        .collect();
    bodies.sort();
    delivered.sort();
    assert_eq!(
        bodies, delivered,
        "case {case:?}: expected the queue to hold exactly what the admitted invokes sent"
    );
}

/// RULE 2: the call an integration makes is a session of the role its `CredentialsArn` names,
/// which exists only where that role's trust policy lets the API Gateway service principal
/// assume it — so a role this account's IAM holds and the gateway may not assume performs
/// nothing and the request is the gateway's own `500`, while a role nothing can be shown
/// about is not refused on.
#[tokio::test]
async fn an_integration_performs_nothing_under_a_role_api_gateway_may_not_assume() {
    /// One row: the trust document the integration's role carries, and what the route then
    /// answers.
    struct Row {
        case: &'static str,
        role: &'static str,
        /// The role's trust document, and `None` for a `CredentialsArn` naming a role this
        /// account's IAM holds nothing under.
        trust: Option<String>,
        status: u16,
        message: &'static str,
        /// How many messages the queue holds afterwards.
        waiting: i64,
    }
    // The rows differ along what the rule generalises over: WHICH principal the trust document
    // names, WHICH action it names (the assume itself, a wildcard covering it, another STS
    // action), the EFFECT it states, a document that is no policy at all, and a role this
    // emulator's IAM holds nothing under — the one case that is evidence of nothing and so
    // refuses nothing.
    let rows: &[Row] = &[
        Row {
            case: "a role whose trust policy names this gateway and the assume",
            role: "assumable-by-the-gateway",
            trust: Some(gateway_trust()),
            status: PERFORMED,
            message: "",
            waiting: 1,
        },
        Row {
            case: "a role whose trust policy names this gateway under a service wildcard",
            role: "assumable-by-wildcard",
            trust: Some(trust_document("Allow", "sts:*", GATEWAY_PRINCIPAL)),
            status: PERFORMED,
            message: "",
            waiting: 1,
        },
        Row {
            case: "a role whose trust policy names another service's principal",
            role: "trusts-another-service",
            trust: Some(trust_document(
                "Allow",
                ASSUME_ROLE_ACTION,
                "lambda.amazonaws.com",
            )),
            status: INTEGRATION_FAULT,
            message: INTEGRATION_FAULT_MESSAGE,
            waiting: 0,
        },
        Row {
            case: "a role whose trust policy names this gateway for another STS action",
            role: "trusts-the-tag-session",
            trust: Some(trust_document(
                "Allow",
                "sts:TagSession",
                GATEWAY_PRINCIPAL,
            )),
            status: INTEGRATION_FAULT,
            message: INTEGRATION_FAULT_MESSAGE,
            waiting: 0,
        },
        Row {
            case: "a role whose trust policy denies this gateway the assume outright",
            role: "denies-the-gateway",
            trust: Some(trust_document(
                "Deny",
                ASSUME_ROLE_ACTION,
                GATEWAY_PRINCIPAL,
            )),
            status: INTEGRATION_FAULT,
            message: INTEGRATION_FAULT_MESSAGE,
            waiting: 0,
        },
        Row {
            case: "a CredentialsArn naming a role this account's IAM holds nothing under",
            role: "nothing-holds-this-role",
            trust: None,
            status: PERFORMED,
            message: "",
            waiting: 1,
        },
    ];
    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let url = emulator
            .queue_without_a_visibility_window(case, "integration-role-queue")
            .await;
        let credentials_arn = match &row.trust {
            Some(trust) => role_trusting(&emulator, case, row.role, trust).await,
            None => format!(
                "arn:aws:iam::{}:role/{}",
                ::engine::emulator_account_id(),
                row.role
            ),
        };
        // The route is open to everyone, so what each row turns on is the INTEGRATION's role
        // alone.
        let (_api_id, announced) = deploy(
            &emulator,
            case,
            &url,
            &credentials_arn,
            &[FIRST_ROUTE],
            "NONE",
        )
        .await;
        let (status, _media_type, answered) = emulator
            .answered(&announced, FIRST_ROUTE.1, &[], "")
            .await;
        assert_eq!(
            status, row.status,
            "case {case:?}: expected {}, got {status} {answered}",
            row.status
        );
        if !row.message.is_empty() {
            assert_eq!(
                answered["message"],
                json!(row.message),
                "case {case:?}: expected the gateway's own sentence, got {answered}"
            );
        }
        until_waiting(&emulator, case, &url, row.waiting).await;
    }
}

/// RULE 1 and RULE 2 are decided in that ORDER, which is what keeps them observable
/// separately: a caller the route's own authorization refuses never reaches the integration,
/// so the role behind it is never assumed and nothing is delivered — whatever that role's
/// trust policy says.
#[tokio::test]
async fn a_refused_caller_never_reaches_the_integrations_role() {
    let case = "a caller refused before the integration's role is assumed";
    let emulator = Emulator::new();
    // A role the gateway COULD assume, so nothing but the caller's own authorization can
    // withhold the delivery.
    let role = emulator.role(case, Some(grant(SEND_MESSAGE_ACTION))).await;
    let url = emulator
        .queue_without_a_visibility_window(case, "unreached-queue")
        .await;
    let (_api_id, announced) = deploy(
        &emulator,
        case,
        &url,
        &role,
        &[FIRST_ROUTE],
        "AWS_IAM",
    )
    .await;
    let access_key = principal(
        &emulator,
        case,
        "allowed-nothing",
        Some(json!([statement(
            "Allow",
            INVOKE_ACTION,
            &["arn:aws:execute-api:*:*:anotherapi/*".to_string()]
        )])),
    )
    .await;
    let (status, _media_type, answered) = emulator
        .answered(
            &announced,
            FIRST_ROUTE.1,
            &[("authorization", presenting(&access_key).as_str())],
            "",
        )
        .await;
    assert_eq!(
        status, FORBIDDEN,
        "case {case:?}: expected {FORBIDDEN}, got {status} {answered}"
    );
    assert_eq!(
        answered["message"],
        json!(FORBIDDEN_MESSAGE),
        "case {case:?}: expected the endpoint's own refusal, got {answered}"
    );
    // The account's own credential, which this gate does not bound, reaches the same route and
    // delivers — so what the row above observed is the refusal and not a route nothing serves.
    let (status, _media_type, served) = emulator
        .answered(
            &announced,
            FIRST_ROUTE.1,
            &[("authorization", presenting(UNHELD_KEY).as_str())],
            "",
        )
        .await;
    assert_eq!(
        status, PERFORMED,
        "case {case:?}: expected the account's own credential to be served, got {status} \
         {served}"
    );
    until_waiting(&emulator, case, &url, 1).await;
}
