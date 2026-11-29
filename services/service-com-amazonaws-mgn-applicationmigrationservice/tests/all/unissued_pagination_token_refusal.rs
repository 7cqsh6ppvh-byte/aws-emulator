// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a `nextToken` it never issued, end to end over HTTP.
//!
//! THE RULE UNDER TEST: a pagination token this service cannot resume from — a string it
//! never issued, whatever form that string takes — is refused with HTTP 400, the error code
//! `ValidationException` and the message `Validation failed`: WHOLLY fixed text, carrying no
//! part of the request, so the same refusal reads the same for every paginated operation and
//! for every token, and the offending value is never echoed back. An EMPTY `nextToken` is not
//! such a token: the modelled `PaginationToken` is `@length 0..2048`, and a request carrying
//! no cursor lists the first page.
//!
//! The rows differ along what the rule generalises over: WHICH paginated operation resolves
//! the token (one per resource family of this service, including the ones whose own model
//! declares `ValidationException` and the ones whose does not), and WHAT the token is — a
//! plain string, well-formed base64, a very long value inside the modelled length, one
//! character, and the page-token marker of ANOTHER operation of the same service.
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives. The harness (`Mgn`, `error_code`,
//! the account constants) is the one `application_lifecycle.rs` defines; the
//! network-migration operations are reached under `/network-migration/<Operation>`.

use serde_json::{json, Value};

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT};

/// The refusal a token this service cannot resume from is answered with: the status, the
/// error code and the message, every part of it fixed.
const REFUSAL_STATUS: u16 = 400;
const REFUSAL_CODE: &str = "ValidationException";
const REFUSAL_MESSAGE: &str = "Validation failed";

/// The tokens this suite spans: none of them is a string this service issued, so each must be
/// refused the same way. The recorded pair (a plain marker and a well-formed base64 page
/// token) is the first two rows.
///
/// The third element says whether the token is DISTINCTIVE enough for the no-echo assertion:
/// a one-character token occurs inside any sentence by chance, so the rule that the refusal
/// quotes no part of the request is checked on the rows a chance match cannot explain.
fn unissued_tokens() -> Vec<(&'static str, String, bool)> {
    vec![
        (
            "a plain string",
            "sim2real-unissued-page-marker".to_string(),
            true,
        ),
        ("well-formed base64", "eyJwYWdlIjogMn0=".to_string(), true),
        ("one character", "x".to_string(), false),
        (
            // Inside the modelled `PaginationToken` @length 0..2048, so the boundary
            // validator passes it and the handler is what refuses it.
            "a 2048-character value, the modelled maximum length",
            "t".repeat(2048),
            true,
        ),
        (
            // A marker another operation of this service issues its own cursors with: a
            // token for a different selection is still not one this operation issued.
            "another operation's page-token marker",
            "mgn-source-servers-s-00000000000000000".to_string(),
            true,
        ),
    ]
}

/// The paginated operations this suite spans: the URI path each is bound to (without the
/// leading slash the harness adds) and the members a well-formed request of it carries
/// besides the token. Source: `smithy_query(query="operation",operation="...")`.
fn paginated_calls() -> Vec<(&'static str, Value)> {
    vec![
        ("ListWaves", json!({})),
        ("ListApplications", json!({})),
        ("DescribeSourceServers", json!({})),
        ("DescribeReplicationConfigurationTemplates", json!({})),
        ("ListConnectors", json!({})),
        ("ListRemoteSourceActions", json!({})),
        ("ListRemoteSourceActionJobs", json!({})),
        ("network-migration/ListNetworkMigrationDefinitions", json!({})),
    ]
}

/// A `nextToken` this service never issued is refused with 400 `ValidationException` and
/// AWS's fixed sentence, by every paginated operation and for every form of token — and the
/// refusal carries no part of the request.
#[tokio::test]
async fn an_unissued_next_token_is_refused_with_the_services_fixed_sentence() {
    let mgn = Mgn::new();
    // The rule under test is about the TOKEN, so the account gate every paginated operation
    // of this service reads ahead of its own cursor is opened first: an account nothing has
    // initialized is told about the account instead, whatever the request's token is.
    mgn.initialize().await;
    for (operation, members) in paginated_calls() {
        for (token_case, token, distinctive) in unissued_tokens() {
            let mut request = members.clone();
            request["nextToken"] = json!(token);
            let (status, answer) = mgn.call(operation, &request).await;
            assert_eq!(
                (status, error_code(&answer)),
                (REFUSAL_STATUS, REFUSAL_CODE),
                "case {operation:?} with {token_case:?}: expected {REFUSAL_STATUS} \
                 {REFUSAL_CODE}, got {status} with {answer:?}"
            );
            assert_eq!(
                answer["message"].as_str(),
                Some(REFUSAL_MESSAGE),
                "case {operation:?} with {token_case:?}: expected the fixed message \
                 {REFUSAL_MESSAGE:?}, got {:?}",
                answer["message"]
            );
            let rendered = answer.to_string();
            assert!(
                !distinctive || !rendered.contains(token.as_str()),
                "case {operation:?} with {token_case:?}: the refusal must echo no part of the \
                 request, got {rendered:?}"
            );
        }
    }
}

/// The token the executions listing of a definition's staged run is refused with is that same
/// sentence — the operation the recorded check drives, reached through its own definition so
/// the account's selection is not empty.
#[tokio::test]
async fn the_execution_listing_refuses_an_unissued_token_the_same_way() {
    let mgn = Mgn::new();
    let definition_id = create_definition(&mgn, "token-refusal-plan").await;

    // The positive control: no cursor and an empty one both list the definition's one staged
    // execution, so the refusals below are about the token rather than about the selection.
    for (case, request) in [
        (
            "no nextToken",
            json!({"networkMigrationDefinitionID": definition_id}),
        ),
        (
            "an empty nextToken",
            json!({"networkMigrationDefinitionID": definition_id, "nextToken": ""}),
        ),
    ] {
        let (status, listed) = mgn.call(LIST_EXECUTIONS, &request).await;
        assert_eq!(
            (status, listed["items"].as_array().map(Vec::len)),
            (200, Some(1)),
            "case {case:?}: the definition's staged execution must be listed, got {status} with \
             {listed:?}"
        );
    }

    for (token_case, token, _) in unissued_tokens() {
        let (status, answer) = mgn
            .call(
                LIST_EXECUTIONS,
                &json!({
                    "networkMigrationDefinitionID": definition_id,
                    "nextToken": token,
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&answer), answer["message"].as_str()),
            (REFUSAL_STATUS, REFUSAL_CODE, Some(REFUSAL_MESSAGE)),
            "case {token_case:?}: expected {REFUSAL_STATUS} {REFUSAL_CODE} \
             {REFUSAL_MESSAGE:?}, got {status} with {answer:?}"
        );
    }
}

/// The modelled `http.uri` of `ListNetworkMigrationExecutions`, without the leading slash the
/// harness adds.
const LIST_EXECUTIONS: &str = "network-migration/ListNetworkMigrationExecutions";

/// The modelled `http.uri` of `CreateNetworkMigrationDefinition`, likewise.
const CREATE_DEFINITION: &str = "network-migration/CreateNetworkMigrationDefinition";

/// Create one network migration definition named `name`, answering its
/// `networkMigrationDefinitionID`.
async fn create_definition(mgn: &Mgn, name: &str) -> String {
    let request = json!({
        "name": name,
        "targetS3Configuration": {
            "s3Bucket": "migration-artifacts",
            "s3BucketOwner": EMULATOR_ACCOUNT,
        },
        "targetNetwork": {"topology": "ISOLATED_VPC"},
    });
    let (status, body) = mgn.call(CREATE_DEFINITION, &request).await;
    assert_eq!(
        status, 201,
        "CreateNetworkMigrationDefinition expected 201, got {status} with {body:?}"
    );
    body["networkMigrationDefinitionID"]
        .as_str()
        .unwrap_or_else(|| panic!("the create answers an id, got {body:?}"))
        .to_string()
}
