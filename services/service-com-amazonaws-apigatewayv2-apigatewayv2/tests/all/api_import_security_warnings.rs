// SPDX-License-Identifier: CC0-1.0

//! What `ImportApi` and `ReimportApi` report about a definition's SECURITY — the schemes it
//! declares and the methods that ask to be secured by them — and what `FailOnWarnings` turns
//! those reports into.
//!
//! The rule these cases assert:
//!
//! > **An import carries over only what it can create, and reports in `Warnings` whatever it
//! > could not: a security scheme whose OpenAPI `type` names no authorizer this control plane
//! > can build (`AuthorizerType` is `JWT | REQUEST`) is dropped with the scheme's kind and
//! > name, and a method that asked to be secured while the import created no authorizer is
//! > imported with nothing in front of it and reported with its own method and path — so a
//! > `FailOnWarnings` import of such a definition is refused `400 BadRequestException`
//! > carrying API Gateway's `Warnings found during import:` sentence and those lines, and
//! > persists nothing.**
//!
//! `ImportApi$FailOnWarnings` is "whether to rollback the API creation when a warning is
//! encountered", `ImportApi$Warnings` is "the warning messages reported when failonwarnings is
//! turned on", and `CreateAuthorizer$AuthorizerType` is the `JWT | REQUEST` catalogue a scheme
//! would have to become an authorizer of. The recorded case that filed this — an OpenAPI 3.0.1
//! document whose `GET /foo` declares `security` against a scheme of type `http` — is ONE row.
//!
//! The rows span what the rule generalises over: the scheme's `type` (one API Gateway can
//! build no authorizer from, one it can, and a scheme declaring no type at all), where the
//! document declares the catalogue (the OpenAPI 3 `components.securitySchemes` and the
//! Swagger 2.0 root `securityDefinitions`), where the security requirement is stated (on the
//! operation, on the document, and nowhere), the empty requirement list that states that
//! nothing secures a method, how many methods and paths ask for it, and the method they are
//! declared under.
//!
//! `ReimportApi` is driven over the same rows for the one reason the sibling suites give: the
//! two operations read ONE definition reader, so a document that warns on import warns on
//! reimport.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_import::{import, stored_routes};
use crate::api_lifecycle::{as_str, call, emulator, error_code};
use crate::api_reimport::reimport;

/// The extension an OpenAPI operation carries its API Gateway integration in, and the
/// integration every operation below declares through it: a `HTTP_PROXY` to an upstream, so no
/// row's warnings include the ones a missing or unreadable integration reports.
const INTEGRATION_EXTENSION: &str = "x-amazon-apigateway-integration";

/// The extension that configures a method's authorization directly, which the warning for an
/// unsecured method names.
const AUTH_EXTENSION: &str = "x-amazon-apigateway-auth";

/// One operation a row's document declares: the operation key as written, the path it is
/// declared under, and the `security` member it states — `None` for an operation that states
/// none, which leaves the document's own requirement in force.
type Operation = (&'static str, &'static str, Option<Value>);

/// The integration every declared operation carries, so each row's report is about its
/// security alone.
fn integration() -> Value {
    json!({
        "type": "http_proxy",
        "uri": "https://upstream.example.com",
        "payloadFormatVersion": "1.0",
    })
}

/// A document declaring `schemes` under the member `catalogue` names, the `security` the
/// document itself states, and one operation per entry of `operations`.
///
/// `catalogue` is the OpenAPI 3 pair (`components` / `securitySchemes`) or the Swagger 2.0 root
/// member (`securityDefinitions`), so the same table is submitted in both spellings of the one
/// catalogue.
fn definition(
    name: &str,
    version: Version,
    schemes: &[(&str, Value)],
    document_security: Option<Value>,
    operations: &[Operation],
) -> String {
    let mut paths = serde_json::Map::new();
    for (method, path, security) in operations {
        let mut operation = json!({ INTEGRATION_EXTENSION: integration() });
        if let Some(security) = security {
            operation["security"] = security.clone();
        }
        let item = paths
            .entry((*path).to_string())
            .or_insert_with(|| json!({}));
        item[*method] = operation;
    }
    let mut document = match version {
        Version::OpenApi3 => json!({
            "openapi": "3.0.1",
            "info": { "title": name, "version": "1.0" },
            "paths": Value::Object(paths),
        }),
        Version::Swagger2 => json!({
            "swagger": "2.0",
            "info": { "title": name, "version": "1.0" },
            "paths": Value::Object(paths),
        }),
    };
    if !schemes.is_empty() {
        let declared: serde_json::Map<String, Value> = schemes
            .iter()
            .map(|(name, scheme)| ((*name).to_string(), scheme.clone()))
            .collect();
        match version {
            Version::OpenApi3 => {
                document["components"] = json!({ "securitySchemes": Value::Object(declared) });
            }
            Version::Swagger2 => {
                document["securityDefinitions"] = Value::Object(declared);
            }
        }
    }
    if let Some(security) = document_security {
        document["security"] = security;
    }
    document.to_string()
}

/// Which version a row's document is written as, which is which member its scheme catalogue
/// lives under.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Version {
    OpenApi3,
    Swagger2,
}

/// The warning an import reports for a scheme it can build no authorizer from.
fn unsupported_scheme(scheme_type: &str, name: &str) -> String {
    format!("Unsupported Security Scheme type '{scheme_type}' for '{name}'. Ignoring.")
}

/// The warning an import reports for a method it imported with no authorizer in front of it.
fn unsecured_method(method: &str, path: &str) -> String {
    format!(
        "Method '{method}' on resource '{path}' specified security, but no custom authorizers \
         were created and the extension {AUTH_EXTENSION} was not properly set. This method will \
         be not be secured."
    )
}

/// The refusal `FailOnWarnings` turns an import's warnings into: the fixed sentence, then every
/// warning on its own indented line.
fn warnings_found(reported: &[String]) -> String {
    let mut message = String::from("Warnings found during import:");
    for warning in reported {
        message.push_str("\n\t");
        message.push_str(warning);
    }
    message
}

/// Every `Warnings` entry an answer reports, in order.
fn warnings(answer: &Value) -> Vec<String> {
    answer["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry.as_str().map(ToString::to_string))
        .collect()
}

/// How many apis the store holds, through `GetApis`.
async fn stored_api_count(router: &MultiServiceRouter) -> usize {
    let (status, body) = call(router, "GET", "/v2/apis", None).await;
    assert_eq!(status, 200, "expected 200 from GetApis, got {status} {body}");
    body["items"].as_array().map(Vec::len).unwrap_or_default()
}

/// One row: a definition, and the warnings it must report in the order it must report them.
struct Row {
    case: &'static str,
    definition: String,
    expected: Vec<String>,
}

/// The table. A document's members are read in the order the JSON reader visits them, which is
/// the order every expectation below is written in.
fn rows() -> Vec<Row> {
    let a_scheme = |kind: &str| json!({ "type": kind });
    vec![
        Row {
            // The recorded case: a scheme of a type no authorizer can be built from, named by
            // the one method the document declares.
            case: "an http scheme named by the one method the document declares",
            definition: definition(
                "recorded",
                Version::OpenApi3,
                &[("basicAuth", a_scheme("http"))],
                None,
                &[("get", "/foo", Some(json!([{ "basicAuth": [] }])))],
            ),
            expected: vec![
                unsupported_scheme("http", "basicAuth"),
                unsecured_method("GET", "/foo"),
            ],
        },
        Row {
            case: "a mutualTLS scheme, the other OpenAPI 3 type no authorizer carries",
            definition: definition(
                "mutual-tls",
                Version::OpenApi3,
                &[("clientCerts", a_scheme("mutualTLS"))],
                None,
                &[("post", "/orders", Some(json!([{ "clientCerts": [] }])))],
            ),
            expected: vec![
                unsupported_scheme("mutualTLS", "clientCerts"),
                unsecured_method("POST", "/orders"),
            ],
        },
        Row {
            // The same catalogue under the name Swagger 2.0 gives it, with that version's own
            // scheme type.
            case: "a Swagger 2.0 basic scheme declared under securityDefinitions",
            definition: definition(
                "swagger-basic",
                Version::Swagger2,
                &[("basic", a_scheme("basic"))],
                None,
                &[("get", "/legacy", Some(json!([{ "basic": [] }])))],
            ),
            expected: vec![
                unsupported_scheme("basic", "basic"),
                unsecured_method("GET", "/legacy"),
            ],
        },
        Row {
            case: "a scheme that declares no type at all",
            definition: definition(
                "typeless",
                Version::OpenApi3,
                &[("mystery", json!({ "description": "no type stated" }))],
                None,
                &[("patch", "/mystery", Some(json!([{ "mystery": [] }])))],
            ),
            expected: vec![
                unsupported_scheme("", "mystery"),
                unsecured_method("PATCH", "/mystery"),
            ],
        },
        Row {
            // A type an authorizer CAN be built from is not reported as unsupported; the
            // method is still reported, because this import created no authorizer for it.
            case: "an oauth2 scheme, a type an authorizer can be built from",
            definition: definition(
                "oauth2",
                Version::OpenApi3,
                &[(
                    "tokens",
                    json!({ "type": "oauth2", "flows": { "clientCredentials": {} } }),
                )],
                None,
                &[("get", "/secured", Some(json!([{ "tokens": ["read"] }])))],
            ),
            expected: vec![unsecured_method("GET", "/secured")],
        },
        Row {
            case: "an apiKey scheme, the type a REQUEST authorizer is built from",
            definition: definition(
                "api-key",
                Version::OpenApi3,
                &[(
                    "keys",
                    json!({ "type": "apiKey", "name": "x-api-key", "in": "header" }),
                )],
                None,
                &[("get", "/keyed", Some(json!([{ "keys": [] }])))],
            ),
            expected: vec![unsecured_method("GET", "/keyed")],
        },
        Row {
            // The DOCUMENT's own requirement covers every operation that states none of its
            // own, so both methods are reported — each under its own method and path, in the
            // order the document's members are read.
            case: "a document-wide requirement over two methods on two paths",
            definition: definition(
                "document-wide",
                Version::OpenApi3,
                &[("basicAuth", a_scheme("http"))],
                Some(json!([{ "basicAuth": [] }])),
                &[("get", "/alpha", None), ("post", "/beta", None)],
            ),
            expected: vec![
                unsupported_scheme("http", "basicAuth"),
                unsecured_method("GET", "/alpha"),
                unsecured_method("POST", "/beta"),
            ],
        },
        Row {
            // "An empty array can be used" to state that nothing secures the operation, so a
            // method that overrides the document's requirement with one asks for no security
            // and is reported as nothing.
            case: "an operation overriding the document's requirement with an empty list",
            definition: definition(
                "overridden",
                Version::OpenApi3,
                &[("tokens", json!({ "type": "oauth2", "flows": {} }))],
                Some(json!([{ "tokens": [] }])),
                &[("get", "/open", Some(json!([])))],
            ),
            expected: Vec::new(),
        },
        Row {
            case: "a catch-all method that asks to be secured",
            definition: definition(
                "catch-all",
                Version::OpenApi3,
                &[("tokens", json!({ "type": "oauth2", "flows": {} }))],
                None,
                &[(
                    "x-amazon-apigateway-any-method",
                    "/anything",
                    Some(json!([{ "tokens": [] }])),
                )],
            ),
            expected: vec![unsecured_method("ANY", "/anything")],
        },
        Row {
            case: "a definition that declares no security anywhere",
            definition: definition(
                "unsecured",
                Version::OpenApi3,
                &[],
                None,
                &[("get", "/public", None)],
            ),
            expected: Vec::new(),
        },
    ]
}

/// RULE: an import reports the schemes it could not carry over and the methods it could not
/// secure, and `FailOnWarnings` refuses the same definition with exactly those lines.
#[tokio::test]
async fn an_import_reports_the_security_it_could_not_carry_over() {
    let router = emulator();
    // An api to reimport over, from a definition that reports nothing: every entry a later
    // reimport reports is the reimported document's own.
    let seed = definition(
        "reimport-seed",
        Version::OpenApi3,
        &[],
        None,
        &[("get", "/seed", None)],
    );
    let (status, seeded) = import(&router, "", &seed).await;
    assert_eq!(
        status, 200,
        "expected 200 from ImportApi for the api to reimport over, got {status} {seeded}"
    );
    assert!(
        warnings(&seeded).is_empty(),
        "the seed definition must report nothing, got {seeded}"
    );
    let api_id = as_str(&seeded, "apiId");
    // The route KEYS the seed left on that api — a route's key is its name within the api, and
    // what a refused reimport must leave untouched is which routes the api holds.
    let seed_route_keys: Vec<String> = stored_routes(&router, &api_id)
        .await
        .into_keys()
        .collect();

    for row in rows() {
        let case = row.case;
        let (status, imported) = import(&router, "", &row.definition).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ImportApi, got {status} {imported}"
        );
        let reported = warnings(&imported);
        assert_eq!(
            reported, row.expected,
            "case {case:?}: expected the warnings {:?}, got {reported:?}",
            row.expected
        );

        // `ReimportApi` reads the same definition through the same reader, so it reports the
        // same lines.
        let (status, reimported) = reimport(&router, &api_id, "", &row.definition).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ReimportApi, got {status} {reimported}"
        );
        let reimported_warnings = warnings(&reimported);
        assert_eq!(
            reimported_warnings, row.expected,
            "case {case:?}: ReimportApi must report what ImportApi reports, got \
             {reimported_warnings:?}"
        );
        // ...and the api is put back to the seed, so the next row's reimport starts where this
        // one did.
        let (status, reseeded) = reimport(&router, &api_id, "", &seed).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ReimportApi for the seed, got {status} {reseeded}"
        );

        // What `FailOnWarnings` makes of the same definition: a refusal carrying exactly those
        // lines where there are any, and the import it would have made where there are none.
        let before = stored_api_count(&router).await;
        let (status, answered) = import(&router, "?failOnWarnings=true", &row.definition).await;
        if row.expected.is_empty() {
            assert_eq!(
                status, 200,
                "case {case:?}: a definition that warns about nothing must import with the flag \
                 set, got {status} {answered}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: FailOnWarnings must refuse the import, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {answered}"
        );
        assert_eq!(
            as_str(&answered, "message"),
            warnings_found(&row.expected),
            "case {case:?}: expected the warnings-found refusal, got {answered}"
        );
        assert_eq!(
            stored_api_count(&router).await,
            before,
            "case {case:?}: a refused import must persist nothing"
        );

        // And the same refusal from `ReimportApi`, which leaves the api it was called on with
        // the routes it had.
        let (status, refused) = reimport(&router, &api_id, "?failOnWarnings=true", &row.definition)
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: FailOnWarnings must refuse the reimport, got {status} {refused}"
        );
        assert_eq!(
            as_str(&refused, "message"),
            warnings_found(&row.expected),
            "case {case:?}: ReimportApi must refuse as ImportApi does, got {refused}"
        );
        let left_holding: Vec<String> = stored_routes(&router, &api_id)
            .await
            .into_keys()
            .collect();
        assert_eq!(
            left_holding, seed_route_keys,
            "case {case:?}: a refused reimport must leave the api's routes as they were"
        );
    }
}

/// RULE (the same one, read through the api the import MADE): a method the import could not
/// secure is imported, with no authorization in front of it — the warning reports what the api
/// really holds.
#[tokio::test]
async fn a_method_the_import_could_not_secure_is_imported_unsecured() {
    let router = emulator();
    let body = definition(
        "unsecured-method",
        Version::OpenApi3,
        &[("basicAuth", json!({ "type": "http", "scheme": "basic" }))],
        None,
        &[("get", "/foo", Some(json!([{ "basicAuth": [] }])))],
    );
    let case = "a method whose declared scheme became no authorizer";
    let (status, imported) = import(&router, "", &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ImportApi, got {status} {imported}"
    );
    let api_id = as_str(&imported, "apiId");

    // The api holds the route the document declared...
    let routes = stored_routes(&router, &api_id).await;
    assert!(
        routes.contains_key("GET /foo"),
        "case {case:?}: expected the declared route to be imported, got {routes:?}"
    );
    // ...and holds no authorizer at all, which is what the warning reported.
    let (status, authorizers) = call(
        &router,
        "GET",
        &format!("/v2/apis/{api_id}/authorizers"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetAuthorizers, got {status} {authorizers}"
    );
    assert_eq!(
        authorizers["items"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: the import must have created no authorizer, got {authorizers}"
    );
    // ...with the route reporting the authorization an unsecured method carries.
    let (status, listed) = call(&router, "GET", &format!("/v2/apis/{api_id}/routes"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetRoutes, got {status} {listed}"
    );
    let route = listed["items"]
        .as_array()
        .and_then(|items| items.first().cloned())
        .unwrap_or(Value::Null);
    assert_eq!(
        route.get("authorizationType").and_then(Value::as_str),
        Some("NONE"),
        "case {case:?}: an unsecured method's route carries no authorization, got {route}"
    );
    assert_eq!(
        route.get("authorizerId").and_then(Value::as_str),
        None,
        "case {case:?}: an unsecured method's route names no authorizer, got {route}"
    );
}
