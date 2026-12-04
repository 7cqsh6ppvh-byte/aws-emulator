// SPDX-License-Identifier: CC0-1.0

//! The authorization an IMPORTED method carries when the definition states API Gateway's own
//! authorization extension, and what the deployed stage then does with an unsigned request.
//!
//! The rules under test, each one level above any one document:
//!
//! > 1. An imported operation is created under the authorization the definition states for it,
//! >    where that authorization needs nothing created for it. The caller's own SigV4
//! >    credential is such an authorization, and a definition states it two ways: as a security
//! >    requirement naming a scheme whose `x-amazon-apigateway-authtype` is `awsSigv4`, and as
//! >    API Gateway's OWN authorization extension, `"x-amazon-apigateway-auth": {"type":
//! >    "aws_iam"}`, on the operation. Either way the method is created with `authorizationType`
//! >    `AWS_IAM` and no authorizer, and `GetMethod` reports it.
//! > 2. That authorization is enforced by the deployed stage like any other: an `AWS_IAM`
//! >    method reached with NO SigV4 credential is refused `403` with the fixed body
//! >    `{"message":"Missing Authentication Token"}` and the integration is never performed,
//! >    while a request that carries one is served.
//!
//! Why they matter: a definition is what an api is created FROM — a CloudFormation or AWS SAM
//! deployment imports one — so an import that drops the authorization the document states
//! deploys that route OPEN to anonymous callers, which is an authorization bypass rather than a
//! reporting difference. The second rule is what makes the first observable on the wire.
//!
//! `imported_sigv4_security_requirement.rs` owns the SECURITY-REQUIREMENT spelling of rule 1;
//! this suite owns the extension spelling and the enforcement.
//!
//! The rows differ along what the rule generalises over: the definition version (Swagger 2.0
//! and OpenAPI 3), the case the extension's value is written in, the verb and path the
//! operation is declared on (including the `ANY` catch-all), an extension naming another
//! authorization, and an operation carrying none.

use serde_json::{json, Value};

use crate::execute_api_data_plane::invoke;
use crate::rest_api_lifecycle::{page_items, string_member, Gateway};

/// The `authorizationType` values this suite is stated about: the one whose caller signs the
/// request, and the open one (`Method$authorizationType`).
const AWS_IAM: &str = "AWS_IAM";
const NONE: &str = "NONE";

/// API Gateway's own authorization extension, and the value of its `type` member that names
/// IAM's authorization.
const AUTH_EXTENSION: &str = "x-amazon-apigateway-auth";
const AUTHORIZATION_IAM: &str = "aws_iam";

/// The stage an imported api is deployed to.
const STAGE: &str = "live";

/// The body API Gateway refuses a request that presented no credential with, and the class it
/// reports that refusal under.
const MISSING_TOKEN: &str = "Missing Authentication Token";

/// A SigV4 credential scope, as a signed SDK request carries it. The harness runs the router
/// with request authentication off, so only its PRESENCE is what a case varies.
const SIGNED: &str = "AWS4-HMAC-SHA256 \
                      Credential=AKIDEXAMPLE/20260101/us-east-1/execute-api/aws4_request, \
                      SignedHeaders=host, Signature=0123456789abcdef";

/// One row: the definition an import is given, and the authorization the method it creates must
/// carry.
struct Row {
    case: &'static str,
    /// Swagger 2.0 when true, OpenAPI 3 when false.
    swagger: bool,
    /// The `type` the operation's authorization extension states, or `None` for an operation
    /// carrying no extension at all.
    stated: Option<&'static str>,
    path: &'static str,
    operation_key: &'static str,
    verb: &'static str,
    authorization_type: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the authorization extension on a swagger operation",
        swagger: true,
        stated: Some(AUTHORIZATION_IAM),
        path: "/orders",
        operation_key: "post",
        verb: "POST",
        authorization_type: AWS_IAM,
    },
    Row {
        case: "the same extension on an openapi operation",
        swagger: false,
        stated: Some(AUTHORIZATION_IAM),
        path: "/items/{id}",
        operation_key: "get",
        verb: "GET",
        authorization_type: AWS_IAM,
    },
    Row {
        case: "the extension's value in upper case, which names the same authorization",
        swagger: false,
        stated: Some("AWS_IAM"),
        path: "/any",
        operation_key: "x-amazon-apigateway-any-method",
        verb: "ANY",
        authorization_type: AWS_IAM,
    },
    Row {
        case: "an extension naming an authorization the import creates nothing for",
        swagger: true,
        stated: Some("custom"),
        path: "/gated",
        operation_key: "delete",
        verb: "DELETE",
        authorization_type: NONE,
    },
    Row {
        case: "an operation stating no authorization at all",
        swagger: true,
        stated: None,
        path: "/open",
        operation_key: "put",
        verb: "PUT",
        authorization_type: NONE,
    },
];

/// The definition document a row is imported from. Every operation carries the same `MOCK`
/// integration extension, so what the rows vary is the authorization alone — and the method is
/// one a deployed stage can answer from the api's own records.
fn definition(row: &Row) -> String {
    let mut operation = json!({
        "responses": { "200": { "description": "ok" } },
        "x-amazon-apigateway-integration": {
            "type": "mock",
            "requestTemplates": { "application/json": "{\"statusCode\": 200}" },
            "responses": {
                "default": {
                    "statusCode": "200",
                    "responseTemplates": { "application/json": "{\"served\":true}" },
                },
            },
        },
    });
    if let Some(stated) = row.stated {
        operation[AUTH_EXTENSION] = json!({ "type": stated });
    }
    let mut document = if row.swagger {
        json!({ "swagger": "2.0", "info": { "title": row.case, "version": "2026-01-01" } })
    } else {
        json!({ "openapi": "3.0.1", "info": { "title": row.case, "version": "2026-01-01" } })
    };
    document["paths"] = json!({ row.path: { row.operation_key: operation } });
    document.to_string()
}

/// The resource of `api` whose full path is `path`.
async fn resource_id(gateway: &Gateway, api: &str, path: &str, case: &str) -> String {
    let answer = gateway
        .call("GET", &format!("/restapis/{api}/resources"), None)
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: GetResources expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    let item = page_items(&answer.body, case)
        .into_iter()
        .find(|item| item["path"].as_str() == Some(path))
        .unwrap_or_else(|| panic!("case {case:?}: expected an imported resource at {path:?}"));
    string_member(&item, "id", case)
}

/// The method `verb` of the resource at `path` of `api`, read back through that service's own
/// read.
async fn imported_method(gateway: &Gateway, api: &str, path: &str, verb: &str, case: &str) -> Value {
    let resource = resource_id(gateway, api, path, case).await;
    let read = gateway
        .call(
            "GET",
            &format!("/restapis/{api}/resources/{resource}/methods/{verb}"),
            None,
        )
        .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: GetMethod({verb}) expected 200, got {} with {:?}",
        read.status, read.body
    );
    read.body
}

#[tokio::test]
async fn an_imported_operation_carries_the_authorization_the_extension_states() {
    let gateway = Gateway::new();
    for row in ROWS {
        let answer = gateway
            .call_raw("POST", "/restapis?mode=import", &definition(row))
            .await;
        assert_eq!(
            answer.status, 201,
            "case {:?}: ImportRestApi expected 201, got {} with {:?}",
            row.case, answer.status, answer.body
        );
        let api = string_member(&answer.body, "id", row.case);

        // ROUND TRIP: the authorization is read back through the service's own read, which is
        // what a client and the api's data plane go on.
        let method = imported_method(&gateway, &api, row.path, row.verb, row.case).await;
        assert_eq!(
            method["authorizationType"].as_str(),
            Some(row.authorization_type),
            "case {:?}: expected {} on the imported method, got {:?}",
            row.case,
            row.authorization_type,
            method["authorizationType"]
        );
        // The authorization the extension states needs no authorizer: nothing was created for
        // it, and nothing is referenced.
        assert!(
            method["authorizerId"].is_null(),
            "case {:?}: expected no authorizer on the imported method, got {:?}",
            row.case,
            method["authorizerId"]
        );
    }
}

#[tokio::test]
async fn the_imported_authorization_is_enforced_by_the_deployed_stage() {
    let gateway = Gateway::new();
    // One document carrying both an `AWS_IAM` operation and an open one, so the two legs below
    // differ in the authorization the DOCUMENT stated and in nothing else.
    let document = json!({
        "swagger": "2.0",
        "info": { "title": "imported-iam-enforcement", "version": "2026-01-01" },
        "paths": {
            "/guarded": { "get": {
                "responses": { "200": { "description": "ok" } },
                AUTH_EXTENSION: { "type": AUTHORIZATION_IAM },
                "x-amazon-apigateway-integration": {
                    "type": "mock",
                    "requestTemplates": { "application/json": "{\"statusCode\": 200}" },
                    "responses": { "default": {
                        "statusCode": "200",
                        "responseTemplates": { "application/json": "{\"served\":\"guarded\"}" },
                    } },
                },
            } },
            "/open": { "get": {
                "responses": { "200": { "description": "ok" } },
                "x-amazon-apigateway-integration": {
                    "type": "mock",
                    "requestTemplates": { "application/json": "{\"statusCode\": 200}" },
                    "responses": { "default": {
                        "statusCode": "200",
                        "responseTemplates": { "application/json": "{\"served\":\"open\"}" },
                    } },
                },
            } },
        },
    })
    .to_string();
    let imported = gateway
        .call_raw("POST", "/restapis?mode=import", &document)
        .await;
    assert_eq!(
        imported.status, 201,
        "setup ImportRestApi: expected 201, got {} with {:?}",
        imported.status, imported.body
    );
    let api = string_member(&imported.body, "id", "ImportRestApi");
    let deployed = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/deployments"),
            Some(json!({ "stageName": STAGE })),
        )
        .await;
    assert_eq!(
        deployed.status, 201,
        "setup CreateDeployment: expected 201, got {} with {:?}",
        deployed.status, deployed.body
    );

    /// One leg: the path reached, the credential the request carries, and the answer the
    /// imported authorization earns it.
    struct Leg {
        case: &'static str,
        path: &'static str,
        headers: &'static [(&'static str, &'static str)],
        status: u16,
        body: &'static str,
    }
    let legs: &[Leg] = &[
        Leg {
            case: "the IAM-authorized method reached with no credential at all",
            path: "/guarded",
            headers: &[],
            status: 403,
            body: r#"{"message":"Missing Authentication Token"}"#,
        },
        Leg {
            case: "the same method reached with a SigV4 credential",
            path: "/guarded",
            headers: &[("authorization", SIGNED)],
            status: 200,
            body: r#"{"served":"guarded"}"#,
        },
        Leg {
            case: "the open method of the same document, reached with no credential",
            path: "/open",
            headers: &[],
            status: 200,
            body: r#"{"served":"open"}"#,
        },
    ];
    for leg in legs {
        let answered = invoke(
            &gateway,
            &api,
            "GET",
            &format!("/{STAGE}{}", leg.path),
            leg.headers,
        )
        .await;
        assert_eq!(
            answered.status, leg.status,
            "case {:?}: expected HTTP {}, got {} with {:?}",
            leg.case, leg.status, answered.status, answered.body
        );
        assert_eq!(
            answered.body, leg.body,
            "case {:?}: expected the body {:?}, got {:?}",
            leg.case, leg.body, answered.body
        );
        if leg.status == 403 {
            // The sentence is FIXED text: a client that reads it is told it presented no
            // credential, not that the resource does not exist.
            assert_eq!(
                answered.message().as_deref(),
                Some(MISSING_TOKEN),
                "case {:?}: expected the message {MISSING_TOKEN:?}, got {:?}",
                leg.case,
                answered.body
            );
        }
    }
}
