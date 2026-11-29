// SPDX-License-Identifier: CC0-1.0

//! What `AddLayerVersionPermission` refuses a grant naming an `OrganizationId` beside a
//! principal other than `*` with.
//!
//! RULE: the member states the rule it is part of — "with the principal set to *, grant
//! permission to all accounts in the specified organization" — so an organization is a
//! NARROWING of the wildcard principal and has no meaning beside a single account: a grant
//! naming one with any other principal is refused `400 InvalidParameterValueException` with
//! the fixed sentence `If organization id is specified then principal should be *`, which
//! states the rule and quotes nothing of the request.
//!
//! A refusal that interpolated the submitted principal would be a sentence AWS never emits,
//! so a client matching the wording does not match and a caller is shown text the service
//! does not produce.
//!
//! The rows differ along what the rule generalises over: the PRINCIPAL the grant names —
//! every form the member's own pattern admits besides the wildcard (an account id, this
//! account's id, an IAM root ARN) — and the organization id, over the shortest and the
//! longest the member's pattern admits (`^o-[a-z0-9]{10,32}$`). Each is refused with the one
//! sentence, and nothing is written: the version's policy is still absent afterwards. The
//! control row is the wildcard principal with the same organization id, which is served.
//!
//! The harness (`Answer`, `json_call`, `router_on`) is the one `function_lifecycle.rs`
//! publishes.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{
    json_call, package_bytes, router_on, zip_file, Answer, ACCOUNT,
};

/// The only action a layer-version grant can name (`LayerPermissionAllowedAction` is
/// constrained to `^lambda:GetLayerVersion$`).
const ACTION: &str = "lambda:GetLayerVersion";

/// The sentence a grant naming an organization id beside another principal is refused with.
const ORGANIZATION_SENTENCE: &str = "If organization id is specified then principal should be *";

/// The refusal's code and status.
const INVALID_PARAMETER: &str = "InvalidParameterValueException";
const REFUSAL_STATUS: u16 = 400;

/// The layer this suite publishes one version of.
const LAYER: &str = "organization-grant-layer";

/// The body of an answer, for a failing assertion to report.
fn body_of(answer: &Answer) -> String {
    String::from_utf8_lossy(&answer.body).to_string()
}

/// An emulator holding one published version of [`LAYER`].
async fn emulator_holding_a_layer_version() -> MultiServiceRouter {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let published = json_call(
        &router,
        "POST",
        &format!("/2018-10-31/layers/{LAYER}/versions"),
        &json!({ "Content": { "ZipFile": zip_file(&package_bytes(64)) } }),
    )
    .await;
    assert_eq!(
        published.status,
        201,
        "the layer version under test must be published, got {} {}",
        published.status,
        body_of(&published)
    );
    router
}

/// `AddLayerVersionPermission` on version 1 of [`LAYER`].
async fn add_permission(router: &MultiServiceRouter, body: &Value) -> Answer {
    let uri = format!("/2018-10-31/layers/{LAYER}/versions/1/policy");
    json_call(router, "POST", &uri, body).await
}

/// `GetLayerVersionPolicy` on version 1 of [`LAYER`], which is what says whether a refused
/// grant wrote anything.
async fn get_policy(router: &MultiServiceRouter) -> Answer {
    let uri = format!("/2018-10-31/layers/{LAYER}/versions/1/policy");
    json_call(router, "GET", &uri, &Value::Null).await
}

/// RULE (above): an organization id beside a principal other than `*` is refused with the one
/// fixed sentence, and nothing is written.
#[tokio::test]
async fn an_organization_id_beside_another_principal_is_refused_with_the_one_sentence() {
    let router = emulator_holding_a_layer_version().await;

    // The organization ids the member's pattern admits, at both ends of its length
    // (`^o-[a-z0-9]{10,32}$`).
    let organizations = [
        ("the shortest organization id", format!("o-{}", "a".repeat(10))),
        ("the longest organization id", format!("o-{}", "b9".repeat(16))),
    ];
    // Every principal form the member's pattern admits besides the wildcard
    // (`^\d{12}|\*|arn:(aws[a-zA-Z-]*):iam::\d{12}:root$`).
    let principals = [
        ("another account's id", "123456789012".to_string()),
        ("this account's own id", ACCOUNT.to_string()),
        (
            "an IAM root ARN",
            format!("arn:aws:iam::{ACCOUNT}:root"),
        ),
    ];

    let mut statement = 0;
    for (organization_case, organization) in &organizations {
        for (principal_case, principal) in &principals {
            statement += 1;
            let case = format!("{principal_case} with {organization_case}");
            let answer = add_permission(
                &router,
                &json!({
                    "StatementId": format!("refused-{statement}"),
                    "Action": ACTION,
                    "Principal": principal,
                    "OrganizationId": organization,
                }),
            )
            .await;
            assert_eq!(
                answer.status,
                REFUSAL_STATUS,
                "case {case:?}: expected {REFUSAL_STATUS}, got {} {}",
                answer.status,
                body_of(&answer)
            );
            assert!(
                answer.error_code().contains(INVALID_PARAMETER),
                "case {case:?}: expected {INVALID_PARAMETER}, got {}",
                answer.error_code()
            );
            let worded = answer.string("message").or_else(|| answer.string("Message"));
            assert_eq!(
                worded.as_deref(),
                Some(ORGANIZATION_SENTENCE),
                "case {case:?}: expected {ORGANIZATION_SENTENCE:?}, got {worded:?}"
            );
            // The sentence quotes nothing of the request: not the principal, not the
            // organization.
            assert!(
                !worded.as_deref().unwrap_or_default().contains(principal.as_str())
                    && !worded.as_deref().unwrap_or_default().contains(organization.as_str()),
                "case {case:?}: the sentence must carry nothing of the request, got {worded:?}"
            );
            // A refused grant writes nothing, so the version still holds no policy at all.
            let policy = get_policy(&router).await;
            assert_eq!(
                policy.status,
                404,
                "case {case:?}: a refused grant must leave the version without a policy, got \
                 {} {}",
                policy.status,
                body_of(&policy)
            );
        }
    }

    // The control: the same organization id with the wildcard principal is the grant the
    // member documents, and it is served.
    let granted = add_permission(
        &router,
        &json!({
            "StatementId": "served",
            "Action": ACTION,
            "Principal": "*",
            "OrganizationId": organizations[0].1,
        }),
    )
    .await;
    assert_eq!(
        granted.status,
        201,
        "the wildcard principal must be served, got {} {}",
        granted.status,
        body_of(&granted)
    );
    let policy = get_policy(&router).await;
    assert_eq!(
        policy.status,
        200,
        "the granted statement must be readable, got {} {}",
        policy.status,
        body_of(&policy)
    );
    assert!(
        policy
            .string("Policy")
            .unwrap_or_default()
            .contains(&organizations[0].1),
        "the stored statement must carry the organization the grant named, got {}",
        body_of(&policy)
    );
}
