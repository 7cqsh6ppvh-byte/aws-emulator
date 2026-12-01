// SPDX-License-Identifier: CC0-1.0

//! The endpoint the AWS Parameters and Secrets Lambda Extension serves INSIDE the execution
//! environment of a function that mounts it: Lambda, Secrets Manager, Systems Manager, IAM and
//! the token service over ONE engine, a `python3.x` function whose `Layers` carry the extension
//! version AWS advertises, and a handler that reads a secret and a parameter the documented way
//! — by `GET`ting `localhost:2773` with the environment's own session token in a header.
//!
//! RULE: an execution environment whose mounted layers include the version Lambda publishes
//! that extension as serves the extension's HTTP endpoint on the sandbox's loopback port 2773,
//! where each read is performed by calling the service that holds the value AS the function's
//! execution role — so a read that role is granted answers that value's own output document and
//! a read it is not is refused with the status and the error class THAT service named, beside
//! the extension's one fixed sentence; an environment that mounts no such layer runs no such
//! server and serves nothing there.
//!
//! What grounds it: the extension is a layer, documented in the AWS Secrets Manager User Guide
//! ("Use AWS Secrets Manager secrets in AWS Lambda functions": the layer's ARN is read from the
//! public parameter `/aws/service/aws-parameters-and-secrets-lambda-extension/<arch>/latest`,
//! and a handler reads a secret from
//! `http://localhost:2773/secretsmanager/get?secretId=<id>` presenting
//! `X-Aws-Parameters-Secrets-Token: $AWS_SESSION_TOKEN`) and in the Systems Manager User Guide
//! for `/systemsmanager/parameters/get?name=<name>` beside it. The reads it performs are
//! `GetSecretValue` (Secrets Manager's own model) and `GetParameter` (Systems Manager's own
//! model), each decided against the policies in force on the execution role, so a read nothing
//! allows is the AWS-common `AccessDeniedException` at HTTP 400 and a secret that does not
//! exist is `ResourceNotFoundException` (`GetSecretValue`'s errors) — which is how a caller of
//! the extension tells "not permitted" from "not found".
//!
//! The rows differ along what the rule generalises over: WHICH path of the interface is read
//! (the secret path, the parameter path, a path it serves nothing at), HOW the read names what
//! it wants (a secret by its complete ARN and by its name, a parameter by name), WHETHER the
//! execution role is granted that read, WHICH token the read presents (the environment's own,
//! another, none), and HOW the handler spelled the sandbox's loopback interface (`localhost`,
//! the address literal). The grant is then WIDENED through `PutRolePolicy` and the identical
//! reads are made again, so what decides a read is the policy in force at the time of it.
//!
//! The suite RUNS handlers, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::{given_role, iam};
use crate::event_source_mappings::{await_function_active, call, router_on};
use crate::handler_secret_relayed_to_queue::secrets;
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::synchronous_invoke_run::package;

/// The Region every request below is addressed to.
const REGION: &str = "us-east-1";

/// Where `CreateFunction`, `GetFunctionConfiguration` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The module and attribute every package below carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The runtime every function below is created with.
const RUNTIME: &str = "python3.12";

/// How long one invocation is given, as the function's own `Timeout`: well past what a run
/// needs on any host, because what is under test is what the environment serves and not how
/// fast an interpreter gets through the handler.
const FUNCTION_TIMEOUT: i64 = 120;

/// The public parameter the extension's 64-bit x86 layer version is advertised under, as the
/// guide section in this module's header spells it.
const EXTENSION_PARAMETER: &str = "/aws/service/aws-parameters-and-secrets-lambda-extension/x86/latest";

/// The two paths the extension serves, and one it serves nothing at.
const SECRET_PATH: &str = "/secretsmanager/get";
const PARAMETER_PATH: &str = "/systemsmanager/parameters/get";
const UNSERVED_PATH: &str = "/secretsmanager/list";

/// The ONE sentence the extension answers a request it does not serve with, written out here
/// rather than read off the implementation so the wording has something to be wrong about.
const UNSERVED_BODY: &str = "an unexpected error occurred while executing request";

/// The class a refusal of a caller the role does not permit — and of one the extension will not
/// authenticate — names, and the class a read of a secret that does not exist names.
const DENIED_CLASS: &str = "AccessDeniedException";
const ABSENT_CLASS: &str = "ResourceNotFoundException";

/// The statuses the interface answers with: the one a refused read carries (Secrets Manager and
/// Systems Manager both answer every client error of their `awsJson1_1` envelope there) and the
/// one a path it serves nothing at carries.
const REFUSED_STATUS: u16 = 400;
const NOT_ROUTED_STATUS: u16 = 404;

/// The secrets of the account: the one the role is granted from the start, the one it is
/// granted only after the widening, and a name no secret answers to.
const GRANTED_SECRET: &str = "ext-granted-secret";
const GRANTED_VALUE: &str = "{\"username\":\"granted\",\"password\":\"p4ssw0rd\"}";
const UNGRANTED_SECRET: &str = "ext-ungranted-secret";
const UNGRANTED_VALUE: &str = "the other secret's own value";
const ABSENT_SECRET: &str = "ext-absent-secret";

/// The parameters of the account: the one the role is granted and one it is not.
const GRANTED_PARAMETER: &str = "/ext/granted/parameter";
const GRANTED_PARAMETER_VALUE: &str = "the parameter the role may read";
const UNGRANTED_PARAMETER: &str = "/ext/ungranted/parameter";
const UNGRANTED_PARAMETER_VALUE: &str = "never read through the extension";

/// The actions the two reads perform, as a statement names them.
const SECRET_ACTION: &str = "secretsmanager:GetSecretValue";
const PARAMETER_ACTION: &str = "ssm:GetParameter";

/// The handler every row runs: it sends the ONE request the event names to the extension's own
/// endpoint — the host, port, path and query the event states, with the token the event says to
/// present — and reports what the client was answered, so what is asserted is what the
/// execution environment served the guest.
const HANDLER_SOURCE: &str = r#"
import os
import urllib.error
import urllib.parse
import urllib.request

TOKEN_HEADER = "X-Aws-Parameters-Secrets-Token"
ERROR_HEADER = "X-Amzn-Errortype"


def _headers(event):
    presented = event.get("token", "environment")
    if presented == "none":
        return {}
    if presented == "environment":
        presented = os.environ.get("AWS_SESSION_TOKEN", "")
    return {TOKEN_HEADER: presented}


def lambda_handler(event, context):
    url = "http://{}:{}{}".format(
        event.get("host", "localhost"), event.get("port", 2773), event["path"]
    )
    query = event.get("query") or {}
    if query:
        url = url + "?" + urllib.parse.urlencode(query)
    sent = urllib.request.Request(url, headers=_headers(event))
    answered = {"token_present": "AWS_SESSION_TOKEN" in os.environ, "url": url}
    try:
        with urllib.request.urlopen(sent) as answer:
            answered["served"] = True
            answered["status"] = answer.status
            answered["content_type"] = answer.headers.get("Content-Type")
            answered["body"] = answer.read().decode("utf-8")
    except urllib.error.HTTPError as refused:
        answered["served"] = False
        answered["status"] = refused.code
        answered["errortype"] = refused.headers.get(ERROR_HEADER)
        answered["body"] = refused.read().decode("utf-8")
    except Exception as failed:
        answered["served"] = False
        answered["error"] = type(failed).__name__
        answered["message"] = str(failed)
    return answered
"#;

/// What one row expects of the answer the extension gave.
#[derive(Debug)]
enum Expect {
    /// The read is SERVED: HTTP 200, and the member at this JSON pointer of the output
    /// document the extension answered carries this value.
    Served {
        member: &'static str,
        value: String,
    },
    /// The read is NOT served: this status, this class named in the error-type header (`None`
    /// where the failure names none), and the extension's one sentence as the body.
    Unserved {
        status: u16,
        class: Option<&'static str>,
    },
}

/// One row: the request the handler is told to make, and what the environment must answer it.
struct Row {
    case: &'static str,
    event: Value,
    expect: Expect,
}

/// Lambda over the SAME engine as Secrets Manager, Systems Manager, the IAM store the execution
/// role lives in and the token service its session is minted by — what `core/router` assembles.
/// The read the extension performs is dispatched back into this router, so the value it serves
/// is the one this suite wrote.
fn extension_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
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

/// One Systems Manager call over its `awsJson1_1` wire, made as the account's own credential.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let host = format!("ssm.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonSSM.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/ssm/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected Systems Manager {operation} to answer 200, got {status} with \
         {parsed}"
    );
    parsed
}

/// Create the secret `name` holding `value`, and answer the ARN Secrets Manager allocated.
async fn given_secret(router: &MultiServiceRouter, case: &str, name: &str, value: &str) -> String {
    let created = secrets(
        router,
        case,
        "CreateSecret",
        &json!({
            "Name": name,
            // "you must generate a ClientRequestToken and include it in the request"
            // (`CreateSecretRequest$ClientRequestToken`), inside its modelled 32..64 length.
            "ClientRequestToken": format!("{:0>36}", name.replace(['/', '-'], "")),
            "SecretString": value,
        }),
    )
    .await;
    created["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateSecret reported no ARN in {created}"))
        .to_string()
}

/// Write the parameter `name` holding `value`, and answer the ARN a statement names it by.
async fn given_parameter(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    value: &str,
) -> String {
    ssm(
        router,
        case,
        "PutParameter",
        &json!({"Name": name, "Value": value, "Type": "String"}),
    )
    .await;
    let read = ssm(router, case, "GetParameter", &json!({"Name": name})).await;
    read["Parameter"]["ARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetParameter reported no ARN in {read}"))
        .to_string()
}

/// The ARN of the layer version the public parameter advertises — the one a client resolves the
/// extension by, exactly as the documented procedure does.
async fn extension_layer_arn(router: &MultiServiceRouter, case: &str) -> String {
    let read = ssm(
        router,
        case,
        "GetParameter",
        &json!({"Name": EXTENSION_PARAMETER}),
    )
    .await;
    read["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: {EXTENSION_PARAMETER} advertised no layer ARN in {read}")
        })
        .to_string()
}

/// The statements the execution role carries: the reads it is granted, written against the
/// resources `secrets` and `parameters` name.
fn statements(secrets: Vec<String>, parameters: Vec<String>) -> Value {
    json!([
        {"Effect": "Allow", "Action": SECRET_ACTION, "Resource": secrets},
        {"Effect": "Allow", "Action": PARAMETER_ACTION, "Resource": parameters},
    ])
}

/// Replace the role's one inline policy with `statements`, which is how a client widens a
/// grant on a running function.
async fn widen(router: &MultiServiceRouter, case: &str, role: &str, statements: Value) {
    let document = json!({"Version": "2012-10-17", "Statement": statements}).to_string();
    let (status, written) = iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", role),
            ("PolicyName", "event-source-reads"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected PutRolePolicy on {role:?} to answer 200, got {status}: {written}"
    );
}

/// Create the function `name` running as `role_arn` with `layers` mounted, and wait until it is
/// `Active`.
async fn given_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    layers: &[String],
) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "Layers": layers,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(HANDLER_SOURCE)),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction {name:?} to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
}

/// Invoke `name` with `event` and answer the payload its handler returned, asserting the run
/// itself completed.
async fn invoked(router: &MultiServiceRouter, case: &str, name: &str, event: &Value) -> Value {
    let answered = call(
        router,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        event,
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
        answered.status,
        answered.text()
    );
    let signal = answered.header("x-amz-function-error");
    let payload = answered.json();
    assert_eq!(
        signal, None,
        "case {case:?}: the handler must run to completion, got the function error {signal:?} \
         with {payload}"
    );
    payload
}

/// Assert one row's answer against what the environment must have served it.
fn asserted(case: &str, answered: &Value, expect: &Expect) {
    match expect {
        Expect::Served { member, value } => {
            assert_eq!(
                answered["served"],
                json!(true),
                "case {case:?}: expected the extension to serve the read, got {answered}"
            );
            assert_eq!(
                answered["status"],
                json!(200),
                "case {case:?}: expected HTTP 200 from the extension, got {answered}"
            );
            let document: Value = serde_json::from_str(
                answered["body"].as_str().unwrap_or_default(),
            )
            .unwrap_or_else(|error| {
                panic!("case {case:?}: expected a JSON document, got {error}: {answered}")
            });
            let actual = document.pointer(member);
            assert_eq!(
                actual,
                Some(&json!(value)),
                "case {case:?}: expected {member} to carry {value:?}, got {actual:?} in \
                 {document}"
            );
        }
        Expect::Unserved { status, class } => {
            assert_eq!(
                answered["served"],
                json!(false),
                "case {case:?}: expected the extension not to serve the read, got {answered}"
            );
            assert_eq!(
                answered["status"],
                json!(status),
                "case {case:?}: expected HTTP {status}, got {answered}"
            );
            assert_eq!(
                answered["errortype"].as_str(),
                *class,
                "case {case:?}: expected the class {class:?} in the error-type header, got \
                 {answered}"
            );
            assert_eq!(
                answered["body"],
                json!(UNSERVED_BODY),
                "case {case:?}: expected the extension's one sentence, got {answered}"
            );
        }
    }
}

/// RULE: an environment that mounts the extension's layer serves its endpoint on the sandbox's
/// loopback port 2773, performing each read as the function's execution role — so what a read
/// answers is the output document of the operation it performed or the refusal the serving
/// service worded, and widening the role's grant changes what the identical read answers.
#[tokio::test]
async fn the_extension_endpoint_serves_the_reads_the_execution_role_is_granted() {
    let _stream = one_invocation_stream_at_a_time().await;
    let setup = "the secrets, the parameters, the role and the function of the extension table";
    let router = extension_router();

    let granted_arn = given_secret(&router, setup, GRANTED_SECRET, GRANTED_VALUE).await;
    let ungranted_arn = given_secret(&router, setup, UNGRANTED_SECRET, UNGRANTED_VALUE).await;
    let granted_parameter_arn =
        given_parameter(&router, setup, GRANTED_PARAMETER, GRANTED_PARAMETER_VALUE).await;
    given_parameter(&router, setup, UNGRANTED_PARAMETER, UNGRANTED_PARAMETER_VALUE).await;

    let role = "ext-endpoint-role";
    let function = "ext-endpoint-probe";
    let role_arn = given_role(
        &router,
        setup,
        role,
        Some(statements(
            vec![granted_arn.clone()],
            vec![granted_parameter_arn.clone()],
        )),
    )
    .await;

    // The layer is mounted by the ARN the public parameter advertises, which is how a client
    // attaches the extension without pinning a Region- and version-bound string.
    let layer_arn = extension_layer_arn(&router, setup).await;
    given_function(
        &router,
        setup,
        function,
        &role_arn,
        std::slice::from_ref(&layer_arn),
    )
    .await;
    let configuration = call(
        &router,
        "GET",
        &format!("{FUNCTIONS_URI}/{function}/configuration"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        configuration.json()["Layers"][0]["Arn"],
        json!(layer_arn),
        "case {setup:?}: expected the function to report the mounted extension version, got {}",
        configuration.text()
    );

    let rows: Vec<Row> = vec![
        Row {
            case: "the granted secret, by its complete ARN",
            event: json!({"path": SECRET_PATH, "query": {"secretId": granted_arn}}),
            expect: Expect::Served {
                member: "/SecretString",
                value: GRANTED_VALUE.to_string(),
            },
        },
        Row {
            case: "the granted secret, by its name",
            event: json!({"path": SECRET_PATH, "query": {"secretId": GRANTED_SECRET}}),
            expect: Expect::Served {
                member: "/SecretString",
                value: GRANTED_VALUE.to_string(),
            },
        },
        Row {
            case: "the granted secret, read on the loopback address literal",
            event: json!({
                "host": "127.0.0.1",
                "path": SECRET_PATH,
                "query": {"secretId": granted_arn},
            }),
            expect: Expect::Served {
                member: "/ARN",
                value: granted_arn.clone(),
            },
        },
        Row {
            case: "the granted parameter",
            event: json!({"path": PARAMETER_PATH, "query": {"name": GRANTED_PARAMETER}}),
            expect: Expect::Served {
                member: "/Parameter/Value",
                value: GRANTED_PARAMETER_VALUE.to_string(),
            },
        },
        Row {
            case: "the secret the role is not granted",
            event: json!({"path": SECRET_PATH, "query": {"secretId": ungranted_arn}}),
            expect: Expect::Unserved {
                status: REFUSED_STATUS,
                class: Some(DENIED_CLASS),
            },
        },
        Row {
            case: "the parameter the role is not granted",
            event: json!({"path": PARAMETER_PATH, "query": {"name": UNGRANTED_PARAMETER}}),
            expect: Expect::Unserved {
                status: REFUSED_STATUS,
                class: Some(DENIED_CLASS),
            },
        },
        Row {
            case: "a read presenting a token that is not the environment's",
            event: json!({
                "path": SECRET_PATH,
                "query": {"secretId": granted_arn},
                "token": "not-the-environments-token",
            }),
            expect: Expect::Unserved {
                status: REFUSED_STATUS,
                class: Some(DENIED_CLASS),
            },
        },
        Row {
            case: "a read presenting no token at all",
            event: json!({
                "path": SECRET_PATH,
                "query": {"secretId": granted_arn},
                "token": "none",
            }),
            expect: Expect::Unserved {
                status: REFUSED_STATUS,
                class: Some(DENIED_CLASS),
            },
        },
        Row {
            case: "a path the extension serves nothing at",
            event: json!({"path": UNSERVED_PATH, "query": {"secretId": granted_arn}}),
            expect: Expect::Unserved {
                status: NOT_ROUTED_STATUS,
                class: None,
            },
        },
    ];

    for Row {
        case,
        event,
        expect,
    } in &rows
    {
        let answered = invoked(&router, case, function, event).await;
        assert_eq!(
            answered["token_present"],
            json!(true),
            "case {case:?}: expected the run to be given the session token the read presents, \
             got {answered}"
        );
        asserted(case, &answered, expect);
    }

    // WIDENING the grant changes what the identical read answers: the second secret is now the
    // role's to read, and a secret that does not exist is reported as absent rather than as
    // not permitted — which is how a caller of the extension tells the two apart.
    // The ARN a secret of that name WOULD carry in this Region, which is the resource a read
    // naming it is judged against: a statement naming it grants the read, and what the read
    // then earns is the refusal for a secret that does not exist.
    let absent_scope = format!(
        "{}:secret:{ABSENT_SECRET}",
        granted_arn
            .rsplit_once(":secret:")
            .map(|(prefix, _name)| prefix)
            .unwrap_or_else(|| panic!("expected a secret ARN, got {granted_arn:?}"))
    );
    widen(
        &router,
        "the widened grant",
        role,
        statements(
            vec![
                granted_arn.clone(),
                ungranted_arn.clone(),
                absent_scope.clone(),
            ],
            vec![granted_parameter_arn.clone()],
        ),
    )
    .await;
    let widened: Vec<Row> = vec![
        Row {
            case: "the second secret, once the grant names it",
            event: json!({"path": SECRET_PATH, "query": {"secretId": ungranted_arn}}),
            expect: Expect::Served {
                member: "/SecretString",
                value: UNGRANTED_VALUE.to_string(),
            },
        },
        Row {
            case: "a secret the grant names that does not exist",
            event: json!({"path": SECRET_PATH, "query": {"secretId": ABSENT_SECRET}}),
            expect: Expect::Unserved {
                status: REFUSED_STATUS,
                class: Some(ABSENT_CLASS),
            },
        },
    ];
    for Row {
        case,
        event,
        expect,
    } in &widened
    {
        let answered = invoked(&router, case, function, event).await;
        asserted(case, &answered, expect);
    }

    // The reads changed nothing: each secret still holds its own value where its owner reads it.
    for (name, value) in [
        (&granted_arn, GRANTED_VALUE),
        (&ungranted_arn, UNGRANTED_VALUE),
    ] {
        let held = secrets(
            &router,
            "the secrets after the reads",
            "GetSecretValue",
            &json!({"SecretId": name}),
        )
        .await;
        assert_eq!(
            held["SecretString"],
            json!(value),
            "case \"the secrets after the reads\": expected {name} to be unchanged, got {held}"
        );
    }
}

/// RULE: the endpoint belongs to the EXTENSION, so an execution environment that mounts no such
/// layer runs no such server — the address is one nothing inside the sandbox answers, and the
/// read reaches no service at all.
#[tokio::test]
async fn a_function_that_mounts_no_extension_layer_serves_nothing_there() {
    let _stream = one_invocation_stream_at_a_time().await;
    let case = "a function that mounts no layer at all";
    let router = extension_router();

    let granted_arn = given_secret(&router, case, "ext-unmounted-secret", GRANTED_VALUE).await;
    let role_arn = given_role(
        &router,
        case,
        "ext-unmounted-role",
        Some(statements(vec![granted_arn.clone()], vec![])),
    )
    .await;
    let function = "ext-unmounted-probe";
    given_function(&router, case, function, &role_arn, &[]).await;

    let answered = invoked(
        &router,
        case,
        function,
        &json!({"path": SECRET_PATH, "query": {"secretId": granted_arn}}),
    )
    .await;
    assert_eq!(
        answered["served"],
        json!(false),
        "case {case:?}: expected no endpoint to serve the read, got {answered}"
    );
    assert_eq!(
        answered["status"],
        Value::Null,
        "case {case:?}: expected no HTTP answer at all, got {answered}"
    );
    assert!(
        answered["error"]
            .as_str()
            .is_some_and(|named| !named.is_empty()),
        "case {case:?}: expected the client to report that the address answered nothing, got \
         {answered}"
    );

    // And the secret the role IS granted is still there to be read by its owner, so nothing
    // about the unserved address touched it.
    let held = secrets(
        &router,
        case,
        "GetSecretValue",
        &json!({"SecretId": granted_arn}),
    )
    .await;
    assert_eq!(
        held["SecretString"],
        json!(GRANTED_VALUE),
        "case {case:?}: expected the secret to be unchanged, got {held}"
    );
}
