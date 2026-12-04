// SPDX-License-Identifier: CC0-1.0

//! The expression a `@pattern` clause of this service QUOTES, end to end over HTTP.
//!
//! ## The rule
//!
//! A clause about a value outside its member's `@pattern` quotes the expression this service
//! PUBLISHES for that member's shape — what a caller lifts out of the message and compiles
//! locally is the grammar the service advertises. For most shapes of this model that text is
//! the model's own `@pattern` without the whole-value anchors Smithy writes a full-match
//! expression with; for the identifier grammar every `connectInstanceId` and every dial
//! request's `clientToken` is declared with, the published text differs from the model's
//! literal in more than that pair, so it is reference data about the shape
//! (`src/service/published_patterns.rs`, which owns its own unit rows).
//!
//! The rows below differ along what the rule generalises over rather than along the one
//! request that exposed it: the OPERATION refused, the BINDING the value arrived in (a path
//! label, a top-level body member, a member nested in a structure, a member nested in a list
//! of structures, an element of a list of strings), the offending CHARACTER, and the SHAPE —
//! so both shapes declared with the identifier grammar are covered, and a shape published as
//! the model declares it less the pair is covered beside them.
//!
//! Nothing here changes which values are refused: the constraint walk runs the model's
//! expression as written, which the second test asserts on the one value the two spellings
//! disagree about — the empty string, which the model's `*` admits and the published `+` does
//! not.
//!
//! The members and their shapes are this service's own model
//! (`smithy_query(query="operation", operation="StartInstanceOnboardingJob,\
//! GetInstanceOnboardingJobStatus,DeleteConnectInstanceConfig,CreateCampaign,ListCampaigns,\
//! PutDialRequestBatch,GetCampaignStateBatch")` and `smithy_query(query="shape",\
//! shape="InstanceId,ClientToken,CampaignId")`).

use serde_json::{json, Value};

use super::common::{call, router, Harness};

/// The region every case here signs for.
const REGION: &str = "us-east-1";

/// The expression a clause quotes for a member of either shape declared with this service's
/// identifier grammar — `InstanceId` and `ClientToken`, both modelled
/// `^[a-zA-Z0-9_\-.]*$` — which is what this service publishes for them: the same character
/// set with the hyphen written first and unescaped, no whole-value anchors, and the
/// quantifier that demands a character.
const IDENTIFIER_EXPRESSION: &str = "[-_.a-zA-Z0-9]+";

/// The expression a clause quotes for `CampaignId` (modelled `^[\S]*$`), a shape published
/// as the model declares it less the whole-value pair — the rendering every shape this
/// service publishes no other spelling of keeps.
const CAMPAIGN_ID_EXPRESSION: &str = r"[\S]*";

/// The model's own `@pattern` literal for the identifier grammar, which no clause may quote:
/// the regression this suite guards is a message rendering the modelled trait instead of the
/// published expression.
const IDENTIFIER_LITERAL: &str = r"[a-zA-Z0-9_\-.]";

/// The requirement clause stating that a value had to match `expression`.
fn must_match(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// A minimal `CreateCampaign` body for the instance `instance`: every member the model marks
/// required, and nothing else.
fn create_body(name: &str, instance: &str) -> Value {
    json!({
        "name": name,
        "connectInstanceId": instance,
        "dialerConfig": {"agentlessDialerConfig": {}},
        "outboundCallConfig": {"connectContactFlowId": "flow-1"},
    })
}

/// One `PutDialRequestBatch` body carrying a single dial request with `client_token`: the
/// four members `DialRequest` marks required, every other one inside its own constraints.
fn dial_request_body(client_token: &str) -> Value {
    json!({
        "dialRequests": [{
            "clientToken": client_token,
            "phoneNumber": "+15550100",
            "expirationTime": "2030-01-01T00:00:00Z",
            "attributes": {"campaign": "nightly"},
        }],
    })
}

/// One case: the request to refuse, the member path the clause names, and the expression it
/// quotes.
struct Row {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Value,
    member: &'static str,
    expression: &'static str,
}

#[tokio::test]
async fn a_pattern_clause_quotes_the_expression_the_service_publishes() {
    let router = router();

    let rows: Vec<Row> = vec![
        Row {
            case: "a path-label instance id, onboarding start",
            method: "PUT",
            path: "/connect-instance/start~id/onboarding".to_string(),
            body: json!({"encryptionConfig": {"enabled": false}}),
            member: "connectInstanceId",
            expression: IDENTIFIER_EXPRESSION,
        },
        Row {
            case: "a path-label instance id, onboarding status read",
            method: "GET",
            path: "/connect-instance/status!id/onboarding".to_string(),
            body: Value::Null,
            member: "connectInstanceId",
            expression: IDENTIFIER_EXPRESSION,
        },
        Row {
            case: "a path-label instance id, instance config delete",
            method: "DELETE",
            path: "/connect-instance/config*id/config".to_string(),
            body: Value::Null,
            member: "connectInstanceId",
            expression: IDENTIFIER_EXPRESSION,
        },
        Row {
            case: "a body instance id, campaign create",
            method: "PUT",
            path: "/campaigns".to_string(),
            body: create_body("fine", "create id"),
            member: "connectInstanceId",
            expression: IDENTIFIER_EXPRESSION,
        },
        Row {
            case: "an instance id nested in a filter, campaign list",
            method: "POST",
            path: "/campaigns-summary".to_string(),
            body: json!({"filters": {"instanceIdFilter": {"value": "filter id", "operator": "Eq"}}}),
            member: "filters.instanceIdFilter.value",
            expression: IDENTIFIER_EXPRESSION,
        },
        Row {
            case: "a client token nested in a list of structures, dial request batch",
            method: "PUT",
            path: "/campaigns/dial-target/dial-requests".to_string(),
            body: dial_request_body("token~1"),
            member: "dialRequests.1.member.clientToken",
            expression: IDENTIFIER_EXPRESSION,
        },
        Row {
            case: "a campaign id element of a list, batch state read",
            method: "POST",
            path: "/campaigns-state".to_string(),
            body: json!({"campaignIds": ["not an id"]}),
            member: "campaignIds.1.member",
            expression: CAMPAIGN_ID_EXPRESSION,
        },
    ];

    for row in rows {
        let case = row.case;
        let refused = call(&router, REGION, row.method, &row.path, &row.body).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400 for a value outside its pattern, got {} {}",
            refused.status, refused.body
        );
        assert!(
            refused.error_code.ends_with("ValidationException"),
            "case {case:?}: expected ValidationException, got {:?} on HTTP {}",
            refused.error_code,
            refused.status
        );
        let stated = refused.message().to_string();
        let clause = format!("Value at '{}' failed to satisfy constraint: {}", row.member, must_match(row.expression));
        assert!(
            stated.contains(&clause),
            "case {case:?}: expected the clause {clause:?}, got {stated:?}"
        );
        if row.expression == IDENTIFIER_EXPRESSION {
            assert!(
                !stated.contains(IDENTIFIER_LITERAL),
                "case {case:?}: expected no print of the modelled literal \
                 {IDENTIFIER_LITERAL:?}, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_published_expression_changes_no_value_the_check_admits() {
    let router = router();

    // The one value the two spellings disagree about: the model's `*` admits the empty
    // string where the published `+` would refuse it, and the CHECK is the model's
    // expression — so an empty instance id clears the pattern and whatever answer it gets
    // states no pattern requirement at all.
    let empty = call(
        &router,
        REGION,
        "PUT",
        "/campaigns",
        &create_body("fine", ""),
    )
    .await;
    assert!(
        !empty.message().contains("regular expression pattern"),
        "case \"an empty instance id\": expected no pattern requirement, got {} {}",
        empty.status,
        empty.body
    );

    // And a value made only of the grammar's characters — each of the four classes the
    // expression admits — is accepted end to end.
    let instance = "camp.inst_id-9";
    router.register_connect_instance(REGION, instance);
    let created = call(
        &router,
        REGION,
        "PUT",
        "/campaigns",
        &create_body("fine", instance),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"an instance id inside the grammar\": expected HTTP 200, got {} {}",
        created.status, created.body
    );
    let id = created.body["id"].as_str().unwrap_or_default().to_string();
    assert!(
        !id.is_empty(),
        "case \"an instance id inside the grammar\": expected a minted campaign id, got {}",
        created.body
    );

    // Read back through the reporting operation, so the accepted value is one the service
    // really holds and not just a 200.
    let described = call(
        &router,
        REGION,
        "GET",
        &format!("/campaigns/{id}"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        described.body.pointer("/campaign/connectInstanceId"),
        Some(&Value::String(instance.to_string())),
        "case \"an instance id inside the grammar\": expected the stored instance id back, \
         got {} {}",
        described.status,
        described.body
    );
}

/// A dial request batch whose token is INSIDE the grammar is not refused for its pattern
/// either: the same shape as the row above, with the one member it varies inside its
/// constraints, so the refusal a missing campaign earns is what comes back.
#[tokio::test]
async fn a_client_token_inside_the_grammar_states_no_pattern_requirement() {
    let router: Harness = router();
    let answered = call(
        &router,
        REGION,
        "PUT",
        "/campaigns/dial-target/dial-requests",
        &dial_request_body("token-1.9_a"),
    )
    .await;
    assert!(
        !answered.message().contains("regular expression pattern"),
        "case \"a client token inside the grammar\": expected no pattern requirement, got {} {}",
        answered.status,
        answered.body
    );
}
