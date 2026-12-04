// SPDX-License-Identifier: CC0-1.0

//! What a `CUSTOM` Lambda authorizer PUBLISHES for the call it decided, as the integration
//! REQUEST template of that call reads it.
//!
//! THE RULE UNDER TEST, one level above the recorded case (one template, one caller):
//!
//! > What a Lambda authorizer published for a call — the `principalId` it named and every entry
//! > of the `context` map it returned — is a MAP of that call under `$context.authorizer`. So a
//! > template reaches an entry either way the language reaches a map's member: by the entry's
//! > own member path (`$context.authorizer.<key>`), or by binding the MAP once
//! > (`#set($auth = $context.authorizer)`) and reading `$auth.<key>` and `$auth.get('<key>')`
//! > off the binding. Every entry is the TEXT it spells whatever JSON type the function
//! > returned — a number arrives as its digits and a boolean as `true`/`false`, each with the
//! > length of that text — and a key the authorizer published nothing under is an absent value
//! > that renders as nothing. The map is bound BEFORE the integration is performed, so a `MOCK`
//! > whose request template branches on those values answers the status that branch names, with
//! > the body the matching integration response renders.
//!
//! The rows differ along what the rule generalises over: HOW the template reaches the value
//! (the entry's member path, a `#set` binding of the whole map read member by member, the same
//! binding read by the `get` method a map documents), the TYPE the authorizer returned for the
//! entry (a string, a number, a boolean), what is asserted about it (its text, its length), and
//! WHICH branch of a multi-branch template the caller takes — including the recorded template's
//! own shape, a conjunction over all of them written over several lines, driven by two callers
//! so a second branch of one template is taken too.
//!
//! Only a suite mounting both services can pin this: the authorizer's decision is AWS Lambda's
//! return value and the api, the stage, the authorizer record and the method are API Gateway's.
//! The sibling `authorizer_context_in_a_request_template` suite pins that the publication
//! reaches the request template at all, through both authorizer types; this one is the reading
//! of the MAP it publishes.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for and every ARN names.
const REGION: &str = "us-east-1";

/// The stage the api is deployed to.
const STAGE: &str = "live";

/// The function the authorizer names, and the handler its package declares.
const FUNCTION: &str = "tiered-request-authorizer";
const HANDLER: &str = "lambda_function.lambda_handler";

/// The role the created function names. No IAM store is mounted here, so it is a value the
/// create carries rather than a record this suite relies on.
const ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";

/// The header the authorizer declares as its identity source, and so the one that decides what
/// it publishes for a caller.
const IDENTITY_HEADER: &str = "x-tier";

/// How long this suite waits for the clock-owed transition Lambda owes a created function, and
/// how often it looks. Generous on purpose, so a loaded host never decides the outcome.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// The authorizer's function: it allows the invoked method and publishes what it read about the
/// caller in the `context` map of its result — the tier as TEXT, a status code as a NUMBER and
/// a flag as a BOOLEAN, so one caller's publication covers all three JSON types a `context`
/// entry may carry.
const HANDLER_SOURCE: &str = r#"
def lambda_handler(event, context):
    headers = {name.lower(): value for name, value in (event.get("headers") or {}).items()}
    tier = headers.get("x-tier", "none")
    return {
        "principalId": "caller-" + tier,
        "policyDocument": {
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Action": "execute-api:Invoke",
                    "Effect": "Allow",
                    "Resource": event["methodArn"],
                }
            ],
        },
        "context": {
            "tier": tier,
            "code": 202 if tier == "gold" else 203,
            "vip": tier == "gold",
        },
    }
"#;

/// The three integration responses every row carries, and the body each renders: which one
/// answers is what the row's request template decided.
const LABELS: [(&str, &str); 3] = [
    ("200", "context-unmatched"),
    ("202", "gold-context"),
    ("203", "silver-context"),
];

/// The branch a row's request template names for a caller it matches, and the one for every
/// other caller: a `MOCK` answers the status its rendered request template carries.
const MATCHED: &str = "{\"statusCode\": 202}";
const UNMATCHED: &str = "{\"statusCode\": 200}";

/// One row: the condition its request template branches on, and what the caller it is about
/// must be answered.
struct Row {
    case: &'static str,
    path_part: &'static str,
    /// The integration's own request template, or empty for a row that is another CALLER of
    /// the template a row before it configured.
    template: String,
    /// The template the `202` integration response renders, where the row reads the
    /// publication through the RESPONSE direction too; otherwise the label.
    answered_202: Option<&'static str>,
    /// The identity source the row's caller presents, which is what the authorizer publishes
    /// from.
    tier: &'static str,
    /// What that caller is answered: the status, and the body verbatim.
    expected: (u16, &'static str),
}

/// A row whose request template is `#if(<condition>)` over the published map, answering the
/// gold caller the `202` branch's label. `preamble` is the text the template opens with — the
/// `#set` that binds the map, for the rows that read it through a binding.
fn branching(
    case: &'static str,
    path_part: &'static str,
    preamble: &str,
    condition: &str,
) -> Row {
    Row {
        case,
        path_part,
        template: format!("{preamble}#if({condition}){MATCHED}#{{else}}{UNMATCHED}#end"),
        answered_202: None,
        tier: "gold",
        expected: (202, "gold-context"),
    }
}

/// The preamble a template binds the whole published map with, which is how a template that
/// reads several of its entries reads them.
const BINDING: &str = "#set($auth = $context.authorizer)";

/// Every row of the table; see the module docs for what they span.
fn rows() -> Vec<Row> {
    let mut rows = vec![
        branching(
            "one entry by its own member path",
            "path",
            "",
            "$context.authorizer.tier == 'gold'",
        ),
        branching(
            "the principal the authorizer named, beside the entries it published",
            "principal",
            "",
            "$context.authorizer.principalId == 'caller-gold'",
        ),
        branching(
            "the whole map bound once, read member by member",
            "bound",
            BINDING,
            "$auth.tier == 'gold'",
        ),
        branching(
            "the bound map read by the method a map documents",
            "getter",
            BINDING,
            "$auth.get('tier') == 'gold'",
        ),
        branching(
            "a NUMBER the authorizer published, as the text it spells and that text's length",
            "number",
            BINDING,
            "$auth.code == '202' && $auth.code.length() == 3",
        ),
        branching(
            "a BOOLEAN the authorizer published, as the text it spells and that text's length",
            "boolean",
            BINDING,
            "$auth.vip == 'true' && $auth.vip.length() == 4",
        ),
        // The recorded template's own shape: the map bound once and every published value
        // weighed together, over several lines, with a branch for each caller.
        Row {
            case: "every published value together, in the recorded template's own shape",
            path_part: "tiered",
            template: format!(
                "{BINDING}\n\
                 #if($auth.principalId == \"caller-gold\" && $auth.tier == \"gold\" \
                 && $auth.code == \"202\" && $auth.code.length() == 3 \
                 && $auth.vip == \"true\" && $auth.vip.length() == 4)\n\
                 {MATCHED}\n\
                 #elseif($auth.principalId == \"caller-silver\" && $auth.tier == \"silver\" \
                 && $auth.code == \"203\" && $auth.code.length() == 3 \
                 && $auth.vip == \"false\" && $auth.vip.length() == 5)\n\
                 {{\"statusCode\": 203}}\n\
                 #else\n\
                 {UNMATCHED}\n\
                 #end"
            ),
            answered_202: None,
            tier: "gold",
            expected: (202, "gold-context"),
        },
        // The RESPONSE direction reads the same map, and a key the authorizer published
        // nothing under is an absent value of the call: it renders as nothing.
        Row {
            case: "the bound map read by the response template, and a key nothing published",
            path_part: "rendered",
            template: format!(
                "#if($context.authorizer.tier == 'gold'){MATCHED}#{{else}}{UNMATCHED}#end"
            ),
            answered_202: Some(
                "#set($auth = $context.authorizer)\
                 {\"tier\":\"$auth.tier\",\"code\":\"$auth.code\",\"vip\":\"$auth.vip\",\
                 \"principal\":\"$auth.principalId\",\"absent\":\"$auth.unpublished\"}",
            ),
            tier: "gold",
            expected: (
                202,
                "{\"tier\":\"gold\",\"code\":\"202\",\"vip\":\"true\",\
                 \"principal\":\"caller-gold\",\"absent\":\"\"}",
            ),
        },
    ];
    // A caller the recorded template's SILVER branch names, so one template's second branch is
    // taken by a second caller rather than only its first.
    rows.push(Row {
        case: "the silver caller, whom the recorded template's second branch names",
        path_part: "tiered",
        template: String::new(),
        answered_202: None,
        tier: "silver",
        expected: (203, "silver-context"),
    });
    rows
}

/// One answered request: its status and its body verbatim.
struct Answered {
    status: u16,
    body: Bytes,
}

impl Answered {
    /// The body as text.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// The body as JSON, `Null` when it is not JSON at all.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The two services this rule spans, over ONE engine, as `core/router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: the control-plane calls carry a credential
    // scope so the router can name the target service, and the invokes carry no credential at
    // all, as a client of a published invoke URL sends none.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. The signature itself is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// Dispatch one request as it arrives on the wire.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Bytes,
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = router
        .dispatch(builder.body(body).expect("a well-formed request"))
        .await;
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        body,
    }
}

/// One API Gateway control-plane call that has to be accepted with `expected`.
async fn apigw(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Value {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answered = dispatch(
        router,
        method,
        &format!("apigateway.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("apigateway")),
        ],
        Bytes::from(payload),
    )
    .await;
    assert_eq!(
        answered.status, expected,
        "setup {case:?}: expected HTTP {expected} from {method} {path}, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()
}

/// One AWS Lambda call over its `restJson1` wire.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let answered = dispatch(
        router,
        method,
        &format!("lambda.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("lambda")),
        ],
        Bytes::from(payload),
    )
    .await;
    (answered.status, answered.json())
}

/// One request to the api's own invoke endpoint, carrying `tier` as the identity source the
/// authorizer declares and no credential at all.
async fn invoke_as(router: &MultiServiceRouter, api: &str, route: &str, tier: &str) -> Answered {
    dispatch(
        router,
        "GET",
        &format!("{api}.execute-api.{REGION}.amazonaws.com"),
        &format!("/{STAGE}/{route}"),
        &[(IDENTITY_HEADER, tier)],
        Bytes::new(),
    )
    .await
}

/// A .zip deployment package holding `source` as the module the handler names, written in
/// memory the way a caller uploads one.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// A required string member of a response body.
fn as_str(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| panic!("setup {case:?}: expected a {member:?} in {body}"))
}

/// Look until Lambda first reports the function `Active`, which is that service's own
/// clock-owed transition.
async fn wait_until_active(router: &MultiServiceRouter) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (_, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            None,
        )
        .await;
        if configuration.get("State").and_then(Value::as_str) == Some("Active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup CreateFunction: expected Lambda to report {FUNCTION:?} Active, got \
             {configuration}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Stand the authorizer's function and one method per row up, and deploy the api to [`STAGE`];
/// answers the api's id.
async fn deployed(router: &MultiServiceRouter, rows: &[Row]) -> String {
    let (status, function) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(HANDLER_SOURCE)),
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateFunction: expected HTTP 201, got {status} with {function}"
    );
    let function_arn = as_str("CreateFunction", &function, "FunctionArn");

    let api = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "authorizer-context-map" })),
        201,
    )
    .await;
    let api = as_str("CreateRestApi", &api, "id");
    let resources = apigw(
        router,
        "GetResources",
        "GET",
        &format!("/restapis/{api}/resources"),
        None,
        200,
    )
    .await;
    let root = resources
        .get("item")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .map(|item| as_str("GetResources", item, "id"))
        .expect("the api's root resource");

    let authorizer = apigw(
        router,
        "CreateAuthorizer",
        "POST",
        &format!("/restapis/{api}/authorizers"),
        Some(json!({
            "name": "tiered-request-authorizer",
            "type": "REQUEST",
            "authorizerUri": format!(
                "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/\
                 {function_arn}/invocations"
            ),
            "identitySource": format!("method.request.header.{IDENTITY_HEADER}"),
            // No result is held, so every row's caller is decided by its own invocation.
            "authorizerResultTtlInSeconds": 0,
        })),
        201,
    )
    .await;
    let authorizer = as_str("CreateAuthorizer", &authorizer, "id");
    // "Grants a principal permission to use a function", scoped by `SourceArn` to the
    // authorizer whose function the stage invokes.
    let (status, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        Some(json!({
            "StatementId": "apigateway-invoke-tiered",
            "Action": "lambda:InvokeFunction",
            "Principal": "apigateway.amazonaws.com",
            "SourceArn": format!(
                "arn:aws:execute-api:{REGION}:{account}:{api}/authorizers/{authorizer}",
                account = engine::emulator_account_id(),
            ),
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup AddPermission: expected HTTP 201, got {status} with {granted}"
    );

    for row in rows {
        // The two rows that share one route share one method: the second is another caller of
        // the template the first configured.
        if row.template.is_empty() {
            continue;
        }
        let created = apigw(
            router,
            "CreateResource",
            "POST",
            &format!("/restapis/{api}/resources/{root}"),
            Some(json!({ "pathPart": row.path_part })),
            201,
        )
        .await;
        let resource = as_str("CreateResource", &created, "id");
        apigw(
            router,
            "PutMethod",
            "PUT",
            &format!("/restapis/{api}/resources/{resource}/methods/GET"),
            Some(json!({ "authorizationType": "CUSTOM", "authorizerId": authorizer })),
            201,
        )
        .await;
        apigw(
            router,
            "PutIntegration",
            "PUT",
            &format!("/restapis/{api}/resources/{resource}/methods/GET/integration"),
            Some(json!({
                "type": "MOCK",
                "requestTemplates": { "application/json": row.template },
                "passthroughBehavior": "NEVER",
            })),
            201,
        )
        .await;
        for (status, label) in LABELS {
            apigw(
                router,
                "PutMethodResponse",
                "PUT",
                &format!("/restapis/{api}/resources/{resource}/methods/GET/responses/{status}"),
                Some(json!({})),
                201,
            )
            .await;
            let template = match (status, row.answered_202) {
                ("202", Some(template)) => template.to_string(),
                _ => label.to_string(),
            };
            apigw(
                router,
                "PutIntegrationResponse",
                "PUT",
                &format!(
                    "/restapis/{api}/resources/{resource}/methods/GET/integration/responses/\
                     {status}"
                ),
                Some(json!({
                    "statusCode": status,
                    "responseTemplates": { "application/json": template },
                })),
                201,
            )
            .await;
        }
    }
    let deployment = apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({ "stageName": STAGE })),
        201,
    )
    .await;
    let _ = as_str("CreateDeployment", &deployment, "id");
    wait_until_active(router).await;
    api
}

/// RULE: see the module docs — what an authorizer published is a MAP of the call under
/// `$context.authorizer`, reachable by an entry's member path and through a `#set` binding of
/// the map itself, with every entry the text it spells.
#[tokio::test]
async fn a_request_template_reads_the_map_the_authorizer_published() {
    let router = emulator();
    let rows = rows();
    let api = deployed(&router, &rows).await;

    for row in &rows {
        let case = row.case;
        let answered = invoke_as(&router, &api, row.path_part, row.tier).await;
        assert_eq!(
            (answered.status, answered.text().as_str()),
            (row.expected.0, row.expected.1),
            "case {case:?}: expected HTTP {} with {:?}, got {} with {:?}",
            row.expected.0,
            row.expected.1,
            answered.status,
            answered.text()
        );
    }
}
