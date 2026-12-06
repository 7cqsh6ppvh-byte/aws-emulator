// SPDX-License-Identifier: CC0-1.0

//! What a session start accepts ABOUT THE DOCUMENT it was asked to run, end to end.
//!
//! RULE 1: a start runs a document of the SESSION type. `StartSessionRequest$DocumentName`
//! is "the name of the SSM document you want to use to define the type of session, input
//! parameters, or preferences for the session", and a document is of one type, so a name
//! that resolves to a document of any OTHER type names no session document at all: the start
//! is refused `InvalidDocument` ("The specified SSM document doesn't exist", HTTP 400) and no
//! session exists afterwards.
//!
//! RULE 2: the values a start supplies are the resolved document's own. `Parameters` is "the
//! values you want to specify for the parameters defined in the Session document", and "you
//! must specify values for all required parameters … You can only supply values to parameters
//! defined in the SSM document" (`InvalidParameters`), so a key that document declares no
//! parameter of, a parameter it gives no default for that the start left out, and a value its
//! declaration does not admit are each refused `InvalidParameters` (HTTP 400) — the first in
//! that refusal's own sentence naming the key, the rest in the sentence the error class
//! carries — and no session exists afterwards; the values it DOES declare are served, with
//! its own defaults filling in for the ones the start omitted. A start that names no document
//! resolves none, so it has no declaration to be read against.
//!
//! Every call goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`call_in_region`], [`error_code`], [`error_message`],
//! [`router_with_engine`]) dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router. The ONE thing seeded through the engine is a registered
//! managed node ([`crate::custom_inventory::register`]), because no call of this service
//! registers one; every document is created through `CreateDocument` itself or is one the
//! catalogue publishes.
//!
//! The rows span what each rule generalises over: for rule 1 every `DocumentType` a create
//! takes a simple body for plus three types the catalogue publishes, named by name and by
//! ARN; for rule 2 how the values miss the declaration (a key nothing declares, one beside a
//! declared key, one differing only in case, one with no values under it, a required
//! parameter omitted, a value outside the declared expression, more values than the declared
//! type takes), on a document the account created AND on published session documents the
//! issue did not cite.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::custom_inventory::register;
use crate::parameter_store::{
    call_in_region, error_code, error_message, router_with_engine, ACCOUNT, REGION,
};

/// The managed node every start below is addressed to: registered, so a start that is
/// refused can only be refused about its document or its parameters.
const NODE: &str = "i-0abcdef0123456789";

/// A session document of the account's own whose every parameter carries a default — so a
/// start that names none of them is complete.
const SESSION_WITH_DEFAULTS: &str = "SessionWithDefaults";

/// A session document of the account's own that declares a parameter with NO default, which
/// is what makes that parameter required.
const SESSION_WITH_REQUIRED: &str = "SessionWithRequired";

/// A session document Systems Manager publishes that declares one parameter, with a default
/// and an expression its values have to match.
const PUBLISHED_SSH: &str = "AWS-StartSSHSession";

/// A session document Systems Manager publishes that declares a parameter with no default.
const PUBLISHED_REMOTE_HOST: &str = "AWS-StartPortForwardingSessionToRemoteHost";

/// The body of [`SESSION_WITH_DEFAULTS`]: a schema 1.0 session document declaring two
/// parameters, one of them with an expression its values have to match.
const SESSION_WITH_DEFAULTS_CONTENT: &str = r#"{
  "schemaVersion": "1.0",
  "description": "A session with preferences of its own",
  "sessionType": "Standard_Stream",
  "parameters": {
    "shellProfile": { "type": "String", "default": "bash" },
    "portNumber": { "type": "String", "default": "22", "allowedPattern": "^[0-9]{1,5}$" }
  }
}"#;

/// The body of [`SESSION_WITH_REQUIRED`]: one parameter, declared without a default.
const SESSION_WITH_REQUIRED_CONTENT: &str = r#"{
  "schemaVersion": "1.0",
  "description": "A session that runs the command it is given",
  "sessionType": "InteractiveCommands",
  "parameters": {
    "command": { "type": "String", "description": "the command the session runs" }
  }
}"#;

/// A router with just this service mounted, and the engine a case seeds the node through.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    router_with_engine()
}

/// The smallest body a document of `document_type` is accepted with, per the document
/// schemas of the AWS Systems Manager User Guide ("Systems Manager document schemas and
/// features"): the schema version its type supports
/// (`service_com_amazonaws_ssm_amazonssm::state::supported_schema_versions`), plus the steps
/// member a type that declares what Systems Manager runs has to carry.
fn body_of_type(document_type: &str) -> String {
    let (schema_version, steps) = match document_type {
        "Command" => ("2.2", ", \"mainSteps\": []"),
        "Policy" => ("2.0", ", \"mainSteps\": []"),
        "Automation" | "Automation.ChangeTemplate" => ("0.3", ", \"mainSteps\": []"),
        "Package" => ("2.0", ""),
        // A type whose content carries no Systems Manager schema at all.
        _ => ("1.0", ""),
    };
    format!("{{\"schemaVersion\": \"{schema_version}\"{steps}}}")
}

/// Create one document and assert the create was served.
async fn create_document(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    document_type: &str,
    content: &str,
) {
    let (status, body) = call_in_region(
        router,
        REGION,
        "CreateDocument",
        &json!({ "Name": name, "DocumentType": document_type, "Content": content }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateDocument({name}) must be served, got {status} with {body}"
    );
}

/// `StartSession` as a client calls it.
async fn start(router: &MultiServiceRouter, request: &Value) -> (u16, Value) {
    call_in_region(router, REGION, "StartSession", request).await
}

/// Every session this endpoint reports in `state`.
async fn sessions(router: &MultiServiceRouter, state: &str) -> Vec<Value> {
    let (status, body) = call_in_region(
        router,
        REGION,
        "DescribeSessions",
        &json!({ "State": state }),
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeSessions({state}) must be served, got {status} with {body}"
    );
    body["Sessions"].as_array().cloned().unwrap_or_default()
}

/// The sentence this service states a document of the wrong TYPE in
/// (`service_com_amazonaws_ssm_amazonssm::state::not_of_document_type_message`), over the
/// type a session needs — the same sentence a Change Calendar read states it in.
fn not_a_session_document(name: &str) -> String {
    format!("A document exists with the name '{name}', but it is not of type 'Session'.")
}

/// The sentence a start states every OTHER way the values are not the document's in: the
/// one the `InvalidParameters` class carries
/// (`service_com_amazonaws_ssm_amazonssm::state::commands::INVALID_PARAMETERS`).
const INVALID_PARAMETERS: &str = "Parameters provided in document are invalid or not supported.";

/// The sentence a start states a `Parameters` key the resolved document declares no
/// parameter of in.
fn not_defined(parameter: &str) -> String {
    format!("Parameter \"{parameter}\" is not defined in the document.")
}

/// The ARN a document of this account is also addressable by — "the name can be an Amazon
/// Resource Name (ARN)".
fn document_arn(name: &str) -> String {
    format!("arn:aws:ssm:{REGION}:{ACCOUNT}:document/{name}")
}

/// RULE 1: a start refuses every document that is not of the session type, whichever
/// spelling named it, and records no session.
#[tokio::test]
async fn a_start_runs_only_a_session_document() {
    let (router, engine) = service();
    register(&engine, REGION, NODE);

    // One row per `DocumentType` a create takes a simple body for — every modelled type
    // (`crate::ops::types::DOCUMENT_TYPE_VALUES`) other than `Session` itself that this
    // service accepts content for without a body of its own shape.
    let created_types = [
        "Command",
        "Policy",
        "Package",
        "Automation",
        "Automation.ChangeTemplate",
        "CloudFormation",
    ];
    let mut rows: Vec<(String, String)> = Vec::new();
    for document_type in created_types {
        let name = format!("NotASession{}", document_type.replace('.', ""));
        let case = format!("a created {document_type} document");
        create_document(
            &router,
            &case,
            &name,
            document_type,
            &body_of_type(document_type),
        )
        .await;
        rows.push((case, name));
    }
    // The same rule on documents nobody created: the catalogue publishes documents of other
    // types, and one of them is no more a session document than a created one is.
    for (published, document_type) in [
        ("AWS-RunShellScript", "Command"),
        ("AWS-GatherSoftwareInventory", "Policy"),
        ("AWS-StartEC2Instance", "Automation"),
    ] {
        rows.push((
            format!("the published {document_type} document {published}"),
            published.to_string(),
        ));
    }
    // And the other spelling of one of them: a document named by ARN resolves to the same
    // document, so it is refused for the same reason.
    rows.push((
        "a created Command document named by its ARN".to_string(),
        document_arn("NotASessionCommand"),
    ));

    for (case, named) in &rows {
        let (status, body) = start(&router, &json!({ "Target": NODE, "DocumentName": named })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidDocument",
            "case {case:?}: expected InvalidDocument, got {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            not_a_session_document(named),
            "case {case:?}: expected {:?}, got {message:?}",
            not_a_session_document(named)
        );
    }

    // No refused start left a session behind, in either set the report has.
    for state in ["Active", "History"] {
        let reported = sessions(&router, state).await;
        assert!(
            reported.is_empty(),
            "a refused start records no session, got {reported:?} under {state}"
        );
    }

    // The other direction: a document that IS of the session type is served — the account's
    // own, by name and by ARN, and one the catalogue publishes.
    create_document(
        &router,
        "the positive control",
        SESSION_WITH_DEFAULTS,
        "Session",
        SESSION_WITH_DEFAULTS_CONTENT,
    )
    .await;
    let served: Vec<(&str, String)> = vec![
        ("the account's own session document", SESSION_WITH_DEFAULTS.to_string()),
        (
            "the same document named by its ARN",
            document_arn(SESSION_WITH_DEFAULTS),
        ),
        ("a published session document", PUBLISHED_SSH.to_string()),
    ];
    for (case, named) in &served {
        let (status, body) = start(&router, &json!({ "Target": NODE, "DocumentName": named })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a session document must be served, got {status} with {body}"
        );
        assert!(
            body["SessionId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: expected the session the start minted, got {body}"
        );
    }
    let active = sessions(&router, "Active").await;
    assert_eq!(
        active.len(),
        served.len(),
        "every served start is reported as an active session, got {active:?}"
    );
}

/// RULE 2: the values a start supplies are held to the resolved document's declared
/// parameters, and a start it refuses records no session.
#[tokio::test]
async fn a_start_holds_its_parameters_to_the_session_document_it_resolved() {
    let (router, engine) = service();
    register(&engine, REGION, NODE);
    create_document(
        &router,
        "the document with defaults",
        SESSION_WITH_DEFAULTS,
        "Session",
        SESSION_WITH_DEFAULTS_CONTENT,
    )
    .await;
    create_document(
        &router,
        "the document with a required parameter",
        SESSION_WITH_REQUIRED,
        "Session",
        SESSION_WITH_REQUIRED_CONTENT,
    )
    .await;

    // (case, the document, the parameters, the sentence the refusal states)
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a key the document declares no parameter of",
            SESSION_WITH_DEFAULTS,
            json!({ "undeclared": ["x"] }),
            not_defined("undeclared"),
        ),
        (
            "an undeclared key beside a declared one",
            SESSION_WITH_DEFAULTS,
            json!({ "portNumber": ["22"], "typo": ["x"] }),
            not_defined("typo"),
        ),
        (
            "a key that differs from a declared one only in case",
            SESSION_WITH_DEFAULTS,
            json!({ "PortNumber": ["22"] }),
            not_defined("PortNumber"),
        ),
        (
            "a key with no values under it at all",
            SESSION_WITH_DEFAULTS,
            json!({ "alsoUndeclared": [] }),
            not_defined("alsoUndeclared"),
        ),
        (
            "a key the OTHER document of the account declares none of",
            SESSION_WITH_REQUIRED,
            json!({ "command": ["uptime"], "shellProfile": ["sh"] }),
            not_defined("shellProfile"),
        ),
        (
            "a key a published session document declares none of",
            PUBLISHED_SSH,
            json!({ "undeclared": ["x"] }),
            not_defined("undeclared"),
        ),
        (
            "a key another published session document declares none of",
            PUBLISHED_REMOTE_HOST,
            json!({ "host": ["10.0.0.7"], "remotePort": ["80"] }),
            not_defined("remotePort"),
        ),
        (
            "a declared parameter with no default left without a value",
            SESSION_WITH_REQUIRED,
            json!({}),
            INVALID_PARAMETERS.to_string(),
        ),
        (
            "a required parameter of a published session document left out",
            PUBLISHED_REMOTE_HOST,
            json!({ "portNumber": ["80"] }),
            INVALID_PARAMETERS.to_string(),
        ),
        (
            "a value outside the expression the declaration states",
            SESSION_WITH_DEFAULTS,
            json!({ "portNumber": ["not-a-port"] }),
            INVALID_PARAMETERS.to_string(),
        ),
        (
            "two values for a parameter whose declared type takes one",
            SESSION_WITH_DEFAULTS,
            json!({ "portNumber": ["22", "2222"] }),
            INVALID_PARAMETERS.to_string(),
        ),
        (
            "a value outside a published declaration's own expression",
            PUBLISHED_SSH,
            json!({ "portNumber": ["70000"] }),
            INVALID_PARAMETERS.to_string(),
        ),
    ];

    for (case, document, parameters, expected) in &rows {
        let mut request = json!({ "Target": NODE, "DocumentName": document });
        if parameters.as_object().is_some_and(|map| !map.is_empty()) {
            request["Parameters"] = parameters.clone();
        }
        let (status, body) = start(&router, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameters",
            "case {case:?}: expected the refusal to be about the parameters, got {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            &message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
    for state in ["Active", "History"] {
        let reported = sessions(&router, state).await;
        assert!(
            reported.is_empty(),
            "a refused start records no session, got {reported:?} under {state}"
        );
    }

    // The other direction: the values each document DOES declare are served, its defaults
    // fill in for the ones the start omitted, and a start that names no document has no
    // declaration to be read against.
    let served: Vec<(&str, Value)> = vec![
        (
            "no parameters at all, every declared one defaulted",
            json!({ "Target": NODE, "DocumentName": SESSION_WITH_DEFAULTS }),
        ),
        (
            "every declared parameter, each with a value its declaration admits",
            json!({
                "Target": NODE,
                "DocumentName": SESSION_WITH_DEFAULTS,
                "Parameters": { "shellProfile": ["sh"], "portNumber": ["8022"] },
            }),
        ),
        (
            "one declared parameter, the other defaulted",
            json!({
                "Target": NODE,
                "DocumentName": SESSION_WITH_DEFAULTS,
                "Parameters": { "portNumber": ["2222"] },
            }),
        ),
        (
            "the required parameter supplied",
            json!({
                "Target": NODE,
                "DocumentName": SESSION_WITH_REQUIRED,
                "Parameters": { "command": ["uptime"] },
            }),
        ),
        (
            "a published session document's own parameter",
            json!({
                "Target": NODE,
                "DocumentName": PUBLISHED_SSH,
                "Parameters": { "portNumber": ["22"] },
            }),
        ),
        (
            "a published session document with every parameter defaulted",
            json!({ "Target": NODE, "DocumentName": PUBLISHED_SSH }),
        ),
        (
            "every declared key of another published session document",
            json!({
                "Target": NODE,
                "DocumentName": PUBLISHED_REMOTE_HOST,
                "Parameters": {
                    "host": ["10.0.0.7"],
                    "portNumber": ["80"],
                    "localPortNumber": ["8080"],
                },
            }),
        ),
        (
            "parameters with no document named, so nothing to read them against",
            json!({
                "Target": NODE,
                "Parameters": { "whateverTheShellTakes": ["x"] },
            }),
        ),
    ];
    for (case, request) in &served {
        let (status, body) = start(&router, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the start must be served, got {status} with {body}"
        );
        assert!(
            body["SessionId"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: expected the session the start minted, got {body}"
        );
    }
    let active = sessions(&router, "Active").await;
    assert_eq!(
        active.len(),
        served.len(),
        "every served start is reported as an active session, got {active:?}"
    );
}
