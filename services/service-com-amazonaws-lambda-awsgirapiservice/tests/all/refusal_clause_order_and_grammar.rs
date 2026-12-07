// SPDX-License-Identifier: CC0-1.0

//! How this service states the clauses of ONE constraint refusal, and WHICH values a
//! member's modelled `@pattern` admits.
//!
//! Three rules are under test, each a property of the REFUSAL rather than of one operation:
//!
//! 1. the clauses about ONE member state that member's requirements in the order the
//!    service's validator evaluates them, which is a property of the SHAPE the member targets
//!    rather than a rule over the whole service: the `@length`/`@range` BOUND first for most
//!    shapes of this model, and the `@pattern` GRAMMAR first for the few whose recorded
//!    refusals state it there, so a client that reads the first reported constraint is told
//!    what AWS tells it for that member;
//! 2. a member's declared `@pattern` is applied to every value, whatever regular-expression
//!    constructs the expression is written with — a look-around included — so a value the
//!    expression does not admit is refused with the grammar clause rather than admitted;
//! 3. a value is held to that expression END TO END, the match AWS's own validator performs,
//!    so a value only a part of which the expression matches is refused too.
//!
//! Every row drives the real operations over HTTP and asserts on the wire answer (the
//! status, the error code and the whole `message`), so a clause assembled anywhere but from
//! the request fails here. The rows span what each rule generalises over: which operation
//! and which member carried the value, which binding it arrived in (a request BODY, a member
//! of a NESTED structure in the body, a URI LABEL, a QUERY parameter, a bound HEADER), which
//! requirements the value broke, and which end of the expression it fell outside.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, router_on, seed_access_point, zip_file,
    Answer, ACCOUNT, REGION, ROLE,
};

/// The error code AWS answers a broken input constraint with on this service's protocol.
///
/// `pub(crate)` because it is the service's answer rather than this suite's: the sibling
/// suites name it from here.
pub(crate) const VALIDATION_EXCEPTION: &str = "ValidationException";

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where the capacity-provider operations are bound.
const CAPACITY_PROVIDERS_URI: &str = "/2025-11-30/capacity-providers";

/// The `message` a refusal carries, under either casing the JSON envelope uses.
pub(crate) fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_else(|| String::from_utf8_lossy(&answer.body).to_string())
}

/// The whole body, for a failing assertion.
pub(crate) fn text(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// The envelope AWS states `clauses` in: the count, then one clause per broken requirement.
pub(crate) fn envelope(clauses: &[String]) -> String {
    let detected = if clauses.len() == 1 {
        "1 validation error detected".to_string()
    } else {
        format!("{} validation errors detected", clauses.len())
    };
    format!("{detected}: {}", clauses.join("; "))
}

/// One clause: the value the request carried, the member it carried it in, and the
/// requirement that value broke.
pub(crate) fn clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// The `@pattern` requirement quoting `expression`, as every clause of this service quotes
/// one: the model's text without the whole-value anchor pair.
pub(crate) fn grammar(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// Create one settled zip-package function named `name`, through the real `CreateFunction`.
pub(crate) async fn given_function(
    engine: &Arc<engine::InMemoryEngine>,
    router: &MultiServiceRouter,
    name: &str,
) {
    let created = create_function(
        router,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(b"def handler(event, context):\n    return event\n") },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "the function {name:?} must be created, got {} {}",
        created.status,
        text(&created)
    );
    make_activation_due(engine);
}

/// One row of the ordering table: how a failing assertion names it, the request (its method,
/// URI, body and any header the value is bound to), and the clauses the refusal must state
/// in that order.
struct OrderCase {
    label: &'static str,
    method: &'static str,
    uri: String,
    body: Value,
    headers: Vec<(&'static str, String)>,
    clauses: Vec<String>,
}

/// RULES 1 and 2 together: a value outside BOTH one of its member's bounds and that member's
/// grammar is refused with both clauses, in the order the service's validator evaluates that
/// member's SHAPE — the bound clause first for most shapes of this model and the grammar
/// clause first for the shapes whose recorded refusals state it there — and the grammar clause
/// is stated even where the expression carries a look-around, which is the construct the
/// boundary's own engine cannot compile.
///
/// The rows span the model's own surface: the member's binding (a request body member, a
/// member of a nested structure in the body, a URI label, a query parameter, a bound HEADER),
/// WHICH bound was broken (a `@length` maximum and a `@length` minimum), which order the
/// member's shape is evaluated in, and whether the expression carries a look-around — which
/// decides whether the grammar clause comes from the framework's walk or is merged in beside
/// it.
#[tokio::test]
async fn one_members_clauses_are_stated_in_the_order_its_shape_is_evaluated() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    given_function(&engine, &router, "clause-order").await;

    // The layer every layer-permission row is about, published through the real operation so
    // the refusals below are about the request and not about a missing resource.
    let published = json_call(
        &router,
        "POST",
        "/2018-10-31/layers/clause-order-layer/versions",
        &json!({ "Content": { "ZipFile": zip_file(b"layer") } }),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "the layer version must be published, got {} {}",
        published.status,
        text(&published)
    );

    let cases = vec![
        OrderCase {
            // `DurableExecutionName` is `@length(min: 1, max: 64)`,
            // `@pattern("^[a-zA-Z0-9-_]+$")`
            // (`smithy_query(query="operation", operation="Invoke")`), and it arrives in a
            // bound HEADER: the empty value breaks the minimum and the grammar both.
            label: "an invocation's durable-execution name, empty, in a bound header",
            method: "POST",
            uri: format!("{FUNCTIONS_URI}/clause-order/invocations"),
            body: json!({}),
            headers: vec![("x-amz-durable-execution-name", String::new())],
            clauses: vec![
                clause(
                    "",
                    "durableExecutionName",
                    "Member must have length greater than or equal to 1",
                ),
                clause("", "durableExecutionName", &grammar("[a-zA-Z0-9-_]+")),
            ],
        },
        OrderCase {
            // `LoggingConfig.LogGroup` is `@length(min: 1, max: 512)`,
            // `@pattern("^[\.\-_/#A-Za-z0-9]+$")`
            // (`smithy_query(query="shape", shape="LoggingConfig")`), and it sits inside a
            // NESTED structure of the body, so its clauses are stated at the dotted path.
            label: "a function's log group, empty, inside a nested structure of the body",
            method: "POST",
            uri: FUNCTIONS_URI.to_string(),
            body: json!({
                "FunctionName": "clause-order-log-group",
                "Role": ROLE,
                "Runtime": "python3.12",
                "Handler": "index.handler",
                "Code": { "ZipFile": zip_file(b"def handler(event, context):\n    return {}\n") },
                "LoggingConfig": { "LogFormat": "JSON", "LogGroup": "" },
            }),
            headers: Vec::new(),
            clauses: vec![
                clause(
                    "",
                    "loggingConfig.logGroup",
                    "Member must have length greater than or equal to 1",
                ),
                clause(
                    "",
                    "loggingConfig.logGroup",
                    &grammar(r"[\.\-_/#A-Za-z0-9]+"),
                ),
            ],
        },
        OrderCase {
            // `Action` is `@length(min: 0, max: 22)`, `@pattern("^lambda:GetLayerVersion$")`
            // (`smithy_query(query="operation", operation="AddLayerVersionPermission")`): a
            // value of 23 characters breaks both, and this shape's recorded refusal states
            // the grammar clause first.
            label: "a layer-permission action outside its grammar and past its maximum",
            method: "POST",
            uri: "/2018-10-31/layers/clause-order-layer/versions/1/policy".to_string(),
            body: json!({
                "StatementId": "share",
                "Action": "lambda:GetLayerVersions",
                "Principal": "000000000000",
            }),
            headers: Vec::new(),
            clauses: vec![
                clause(
                    "lambda:GetLayerVersions",
                    "action",
                    &grammar("lambda:GetLayerVersion"),
                ),
                clause(
                    "lambda:GetLayerVersions",
                    "action",
                    "Member must have length less than or equal to 22",
                ),
            ],
        },
        OrderCase {
            // `FunctionVersion` is `@length(min: 1, max: 1024)`,
            // `@pattern("^(\$LATEST(\.PUBLISHED)?|[0-9]+)$")`
            // (`smithy_query(query="operation", operation="ListAliases")`): the empty value
            // breaks both, it arrives as a QUERY parameter, and this shape's recorded refusal
            // states the grammar clause first.
            label: "an alias listing's function version, empty, in a query parameter",
            method: "GET",
            uri: format!("{FUNCTIONS_URI}/clause-order/aliases?FunctionVersion="),
            body: Value::Null,
            headers: Vec::new(),
            clauses: vec![
                clause(
                    "",
                    "functionVersion",
                    &grammar(r"(\$LATEST(\.PUBLISHED)?|[0-9]+)"),
                ),
                clause(
                    "",
                    "functionVersion",
                    "Member must have length greater than or equal to 1",
                ),
            ],
        },
        OrderCase {
            // `Qualifier` is `@length(min: 1, max: 128)`,
            // `@pattern("^((?!^\d+$)^[0-9a-zA-Z-_]+$)$")`
            // (`smithy_query(query="operation", operation="DeleteFunctionUrlConfig")`): the
            // expression carries a negative look-around, the empty value breaks the minimum
            // and the grammar both, and this shape's recorded refusal states the grammar
            // clause first.
            label: "a function-url qualifier, empty, against a look-around expression",
            method: "DELETE",
            uri: "/2021-10-31/functions/clause-order/url?Qualifier=".to_string(),
            body: Value::Null,
            headers: Vec::new(),
            clauses: vec![
                clause("", "qualifier", &grammar(r"((?!^\d+$)^[0-9a-zA-Z-_]+$)")),
                clause(
                    "",
                    "qualifier",
                    "Member must have length greater than or equal to 1",
                ),
            ],
        },
        OrderCase {
            // `RevisionId` is `@length(min: 36, max: 36)`,
            // `@pattern("^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")`
            // (`smithy_query(query="operation", operation="PutResourcePolicy")`): a value one
            // character short of the fixed length is outside the expression and under the
            // minimum both, and it arrives in the request BODY beside a URI label.
            label: "a resource policy's revision id, one character short, in the body",
            method: "PUT",
            uri: format!(
                "/2026-07-09/resource-policy/arn:aws:lambda:{REGION}:{ACCOUNT}:function:\
                 clause-order"
            ),
            body: json!({
                "Policy": r#"{"Version":"2012-10-17","Statement":[]}"#,
                "RevisionId": "0123abcd-4567-89ef-0123-456789abcde",
            }),
            headers: Vec::new(),
            clauses: vec![
                clause(
                    "0123abcd-4567-89ef-0123-456789abcde",
                    "revisionId",
                    "Member must have length greater than or equal to 36",
                ),
                clause(
                    "0123abcd-4567-89ef-0123-456789abcde",
                    "revisionId",
                    &grammar(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"),
                ),
            ],
        },
        OrderCase {
            // `Name` targets `Alias`, `@length(min: 1, max: 128)`,
            // `@pattern("^(?!^[0-9]+$)([a-zA-Z0-9-_]+)$")`
            // (`smithy_query(query="operation", operation="CreateAlias")`): an all-digit
            // name of 129 characters is past the maximum and outside the look-around, it
            // arrives in the request BODY, and this shape's recorded refusal states the
            // grammar clause first.
            label: "an alias name, all digits and one past its maximum, in the body",
            method: "POST",
            uri: format!("{FUNCTIONS_URI}/clause-order/aliases"),
            body: json!({ "Name": "9".repeat(129), "FunctionVersion": "$LATEST" }),
            headers: Vec::new(),
            clauses: vec![
                clause(
                    &"9".repeat(129),
                    "name",
                    &grammar(r"(?!^[0-9]+$)([a-zA-Z0-9-_]+)"),
                ),
                clause(
                    &"9".repeat(129),
                    "name",
                    "Member must have length less than or equal to 128",
                ),
            ],
        },
        OrderCase {
            // The same `Alias` shape under its OTHER bound: an EMPTY name is under the
            // minimum and outside the look-around, so the shape's two clauses are stated for
            // a value at the other end of its range, grammar clause first.
            label: "an alias name, empty, in the body",
            method: "POST",
            uri: format!("{FUNCTIONS_URI}/clause-order/aliases"),
            body: json!({ "Name": "", "FunctionVersion": "$LATEST" }),
            headers: Vec::new(),
            clauses: vec![
                clause("", "name", &grammar(r"(?!^[0-9]+$)([a-zA-Z0-9-_]+)")),
                clause(
                    "",
                    "name",
                    "Member must have length greater than or equal to 1",
                ),
            ],
        },
    ];

    for case in cases {
        let payload = if case.body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(&case.body).expect("the test request body must serialize")
        };
        let answer = crate::function_lifecycle::send(
            &router,
            case.method,
            &case.uri,
            "application/json",
            payload,
            &case.headers,
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, VALIDATION_EXCEPTION.to_string()),
            "case {:?}: expected 400 {VALIDATION_EXCEPTION}, got {} {}",
            case.label,
            answer.status,
            text(&answer)
        );
        let expected = envelope(&case.clauses);
        let reported = message(&answer);
        assert_eq!(
            reported, expected,
            "case {:?}: expected {expected:?}, got {reported:?}",
            case.label
        );
    }
}

/// One row of the grammar table: how a failing assertion names it, the value the request
/// carried, and whether the member's expression admits it end to end.
struct GrammarCase {
    label: &'static str,
    value: String,
    admitted: bool,
}

/// RULE 3: a `CapacityProviderName` is held to its member's expression END TO END — the
/// match AWS's validator performs — so a value only a TAIL of which one branch of the
/// expression matches is refused with the grammar clause, naming the member and quoting the
/// expression, rather than resolved against the store and reported as a missing provider.
///
/// The expression alternates a capacity-provider ARN with a bare name
/// (`smithy_query(query="operation", operation="DeleteCapacityProvider")` reports
/// `CapacityProviderName` with
/// `@pattern("^(arn:aws[a-zA-Z-]*:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:capacity-provider:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+$")`),
/// and the rows span the ways a value falls outside it while ending in something a branch
/// matches: a character outside the bare name's class, an ARN of another resource type, an
/// ARN of another vendor, and an ARN whose region and account fields the ARN branch does not
/// admit — beside the values both branches do admit.
#[tokio::test]
async fn a_capacity_provider_name_is_refused_unless_its_grammar_admits_the_whole_value() {
    const EXPRESSION: &str = r"(arn:aws[a-zA-Z-]*:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:capacity-provider:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+";

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    let held = "grammar-probe";
    let created = json_call(
        &router,
        "POST",
        CAPACITY_PROVIDERS_URI,
        &json!({
            "CapacityProviderName": held,
            "VpcConfig": { "SubnetIds": ["subnet-0123456789abcdef0"], "SecurityGroupIds": [] },
            "PermissionsConfig": { "CapacityProviderOperatorRoleArn": ROLE },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "the provider the admitted rows name must be created, got {} {}",
        created.status,
        text(&created)
    );

    let cases = vec![
        GrammarCase {
            label: "a bare name, which one branch admits whole",
            value: held.to_string(),
            admitted: true,
        },
        GrammarCase {
            label: "the provider's own ARN, which the other branch admits whole",
            value: format!("arn:aws:lambda:{REGION}:{ACCOUNT}:capacity-provider:{held}"),
            admitted: true,
        },
        GrammarCase {
            label: "a bare name carrying a dot, whose tail alone is a bare name",
            value: format!("{held}.v2"),
            admitted: false,
        },
        GrammarCase {
            label: "a bare name carrying a space",
            value: format!("{held} two"),
            admitted: false,
        },
        GrammarCase {
            label: "an ARN of another resource type of this service",
            value: format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{held}"),
            admitted: false,
        },
        GrammarCase {
            label: "an ARN of another vendor",
            value: format!("arn:aws:ec2:{REGION}:{ACCOUNT}:capacity-provider:{held}"),
            admitted: false,
        },
        GrammarCase {
            label: "an ARN with no region and no account, which the ARN branch requires",
            value: format!("arn:aws:lambda:::capacity-provider:{held}"),
            admitted: false,
        },
    ];

    for case in cases {
        let answer = json_call(
            &router,
            "GET",
            &format!("{CAPACITY_PROVIDERS_URI}/{}", case.value.replace(' ', "%20")),
            &Value::Null,
        )
        .await;
        if case.admitted {
            assert_eq!(
                answer.status,
                200,
                "case {:?}: a value the grammar admits whole must be served, got {} {}",
                case.label,
                answer.status,
                text(&answer)
            );
            continue;
        }
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, VALIDATION_EXCEPTION.to_string()),
            "case {:?}: expected 400 {VALIDATION_EXCEPTION}, got {} {}",
            case.label,
            answer.status,
            text(&answer)
        );
        let expected = envelope(&[clause(
            &case.value,
            "capacityProviderName",
            &grammar(EXPRESSION),
        )]);
        let reported = message(&answer);
        assert_eq!(
            reported, expected,
            "case {:?}: expected {expected:?}, got {reported:?}",
            case.label
        );
    }
}

/// RULE: a reference to ANOTHER service's resource is resolved against that service before
/// the referencing configuration's own prerequisites are judged, so a `FileSystemConfigs`
/// entry naming an access point Amazon EFS holds no record of is refused as the missing
/// reference it is — whatever else that configuration is short of.
///
/// The rows span what the rule generalises over: whether the request also attaches the
/// function to a VPC (the prerequisite a mount has, which AWS judges SECOND), and whether
/// the access point exists at all.
#[tokio::test]
async fn an_access_point_reference_is_resolved_before_the_vpc_prerequisite() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let network = crate::function_lifecycle::seed_network(&engine, "efs reference", 72, 1).await;
    let held = seed_access_point(&engine, "reference-order").await;
    let absent = "arn:aws:elasticfilesystem:us-east-1:000000000000:access-point/fsap-0123456789abcdef0";

    let attached = json!({
        "SubnetIds": [network.subnet_ids[0].clone()],
        "SecurityGroupIds": [network.group_id.clone()],
    });

    // (case, the function name, the access point it mounts, the VPC configuration it
    // installs, the message the refusal must state — `None` for a request that is served)
    let cases: Vec<(&str, &str, &str, Value, Option<String>)> = vec![
        (
            "an absent access point and no VPC configuration",
            "efs-absent-no-vpc",
            absent,
            Value::Null,
            Some(format!("Access point {absent} does not exist.")),
        ),
        (
            "an absent access point inside a VPC",
            "efs-absent-in-vpc",
            absent,
            attached.clone(),
            Some(format!("Access point {absent} does not exist.")),
        ),
        (
            "an access point that exists, outside a VPC",
            "efs-held-no-vpc",
            &held,
            Value::Null,
            Some(format!(
                "Function must be configured to execute in a VPC to reference access point \
                 {held}. Please update the function configuration to include VPC subnets and \
                 security groups."
            )),
        ),
        (
            "an access point that exists, inside a VPC",
            "efs-held-in-vpc",
            &held,
            attached,
            None,
        ),
    ];

    for (case, name, access_point, vpc_config, refusal) in cases {
        let mut body = json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": { "ZipFile": zip_file(b"def handler(event, context):\n    return {}\n") },
            "FileSystemConfigs": [{ "Arn": access_point, "LocalMountPath": "/mnt/shared" }],
        });
        if !vpc_config.is_null() {
            body["VpcConfig"] = vpc_config;
        }
        let answer = create_function(&router, &body).await;
        match refusal {
            Some(expected) => {
                assert_eq!(
                    (answer.status, answer.error_code()),
                    (400, "InvalidParameterValueException".to_string()),
                    "case {case:?}: expected 400 InvalidParameterValueException, got {} {}",
                    answer.status,
                    text(&answer)
                );
                let reported = message(&answer);
                assert_eq!(
                    reported, expected,
                    "case {case:?}: expected {expected:?}, got {reported:?}"
                );
            }
            None => assert_eq!(
                answer.status,
                201,
                "case {case:?}: a configuration whose reference resolves and whose \
                 prerequisite is met must be created, got {} {}",
                answer.status,
                text(&answer)
            ),
        }
    }
}

/// RULE: an invocation payload that is not JSON is refused with the parse diagnostic this
/// service's parser states — and where the parse stopped at a VALUE position, that
/// diagnostic says `expected a valid value (<classes>)`.
///
/// The rows span the characters a value may not begin with and where in the payload the
/// fault stands, so the sentence is pinned rather than one character's rendering of it.
#[tokio::test]
async fn an_unparseable_invocation_payload_states_what_a_value_position_expected() {
    const CLASSES: &str =
        "JSON String, Number, Array, Object or token 'null', 'true' or 'false'";
    const WITHHELD: &str =
        "REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled)";

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    given_function(&engine, &router, "payload-probe").await;

    // (case, the payload, the character and code the diagnostic names, the position)
    // One row: how a failing assertion names it, the payload, the character and code the
    // diagnostic names it by, and the line and column it stopped at.
    type PayloadRow = (&'static str, &'static [u8], &'static str, u32, usize, usize);
    let cases: &[PayloadRow] = &[
        ("a document opening with a tag", b"<html>", "<", 60, 1, 1),
        ("a character no value starts with", b"*", "*", 42, 1, 1),
        ("a value position inside an object", br#"{"k":*}"#, "*", 42, 1, 6),
        (
            "a value position on the second line",
            b"{\n  \"k\": *\n}",
            "*",
            42,
            2,
            8,
        ),
    ];

    for (case, payload, character, code, line, column) in cases {
        let answer = crate::function_lifecycle::send(
            &router,
            "POST",
            "/2015-03-31/functions/payload-probe/invocations",
            "application/json",
            payload.to_vec(),
            &[],
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, "InvalidRequestContentException".to_string()),
            "case {case:?}: expected 400 InvalidRequestContentException, got {} {}",
            answer.status,
            text(&answer)
        );
        let expected = format!(
            "Could not parse request body into json: Could not parse payload into json: \
             Unexpected character ('{character}' (code {code})): expected a valid value \
             ({CLASSES})\n at [Source: {WITHHELD}; line: {line}, column: {column}]"
        );
        let reported = message(&answer);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {expected:?}, got {reported:?}"
        );
    }
}
