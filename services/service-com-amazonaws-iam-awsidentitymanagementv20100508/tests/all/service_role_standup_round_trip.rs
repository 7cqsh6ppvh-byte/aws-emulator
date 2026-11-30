// SPDX-License-Identifier: CC0-1.0

//! Standing a role up for a service, end to end over the awsQuery wire: the create IAM
//! refuses, and the read of the role it did mint.
//!
//! Two rules meet in the one workflow a client runs them in, so they are pinned together
//! here:
//!
//! * a trust policy's `Service` value names the principal a service's roles are ASSUMED
//!   under, so a value naming a service that assumes its roles under another service's
//!   principal resolves to nobody at all: the write is refused with the modelled
//!   `MalformedPolicyDocumentException` (HTTP 400, awsQuery code `MalformedPolicyDocument`)
//!   and IAM's invalid-principal sentence naming the rejected value, and nothing is stored —
//!   the role name is still free afterwards, and a read of it answers `NoSuchEntity`;
//! * a reader of a role reports `RoleLastUsed`, the detail of that role's last use, as an
//!   element whatever the account knows about it — EMPTY for a role nothing has used, since
//!   a client tells "never used" from "used at T" by READING the member, not by its absence.
//!
//! The rows are read from the catalog of services that assume their roles under another
//! service's principal (`state::UNASSUMABLE_SERVICE_PRINCIPALS`) rather than retyped, so a
//! service filed in it later is exercised here too, and they differ along what the rules
//! generalise over: which service is named, the FORM the rejected value is written in (one
//! string, the only element of a list, the second element of a list beside a principal that
//! can assume the role), and — for the last-use detail — which READER of the role answers
//! (the create, `GetRole`, and the whole-configuration report, the three readers that carry
//! a `Role`'s own members).
//!
//! The awsQuery harness (router, call, element, error_code) is the one
//! `tests/all/user_lifecycle.rs` owns, the report reader is
//! `tests/all/account_authorization_details.rs`'s, and the refusal sentence is written out
//! here as a TEMPLATE over the rejected value rather than read from the service, so what is
//! asserted is AWS's wording.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::account_authorization_details::{detail_block, report};
use crate::role_lifecycle::optional;
use crate::user_lifecycle::{call, document_element, element, error_code, router};

/// A trust policy whose single statement names `principal` — written as the JSON the row
/// supplies, so a row states one string or a list of them.
fn trust(principal: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Principal":{{"Service":{principal}}},"Action":"sts:AssumeRole"}}]}}"#
    )
}

/// One `CreateRole` call carrying `document`.
async fn create_role(
    router: &MultiServiceRouter,
    role_name: &str,
    document: &str,
) -> (u16, String) {
    call(
        router,
        "CreateRole",
        &[
            ("RoleName", role_name),
            ("AssumeRolePolicyDocument", document),
        ],
    )
    .await
}

/// The forms one catalog entry's rejected value is written in, each with the JSON that
/// carries it: the plainest one, the value alone in a list, and the value beside the
/// principal the service's roles ARE assumed under — one bad value refuses the whole
/// document whichever of its elements it is.
fn rejected_forms(entry: &state::UnassumableServicePrincipal) -> Vec<(String, String)> {
    vec![
        (
            format!("{} as one string", entry.principal),
            trust(&format!("\"{}\"", entry.principal)),
        ),
        (
            format!("{} as the only element of a list", entry.principal),
            trust(&format!("[\"{}\"]", entry.principal)),
        ),
        (
            format!(
                "{} beside {}, the principal its roles are assumed under",
                entry.principal, entry.assumed_under
            ),
            trust(&format!(
                "[\"{}\",\"{}\"]",
                entry.assumed_under, entry.principal
            )),
        ),
    ]
}

/// IAM's invalid-principal sentence, as a template rather than as one recorded instance: the
/// fixed text, the principal TYPE the rejected value sat under in upper case, and the value
/// exactly as the request wrote it.
///
/// Written out here rather than read from the service, so the wording is asserted against
/// AWS's own and not against whatever this crate happens to format.
fn invalid_principal_sentence(rejected: &str) -> String {
    format!("Invalid principal in policy: \"SERVICE\":\"{rejected}\"")
}

/// Assert that `body` is the invalid-principal refusal naming `rejected`, under the status
/// and the awsQuery code the model gives the shape.
fn assert_invalid_principal(case: &str, status: u16, body: &str, rejected: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected the malformed-document status 400, got {status}: {body}"
    );
    assert_eq!(
        error_code(body),
        "MalformedPolicyDocument",
        "case {case:?}: expected the modelled malformed-document code, got {body}"
    );
    let reported = element(body, "Message");
    assert_eq!(
        reported,
        invalid_principal_sentence(rejected),
        "case {case:?}: expected IAM's invalid-principal sentence naming {rejected:?}, got \
         {reported:?}"
    );
}

/// Assert that `body` reports the last-use detail of a role nothing has used: the element is
/// there and it is empty, carrying neither of the two members the detail has.
fn assert_never_used_detail(case: &str, reader: &str, body: &str) {
    let detail = optional(body, "RoleLastUsed");
    assert_eq!(
        detail.as_deref(),
        Some(""),
        "case {case:?}: {reader} must report an empty <RoleLastUsed> for a role nothing has \
         used, got {detail:?}: {body}"
    );
    for withheld in ["LastUsedDate", "Region"] {
        let invented = body.matches(&format!("<{withheld}>")).count();
        assert_eq!(
            invented, 0,
            "case {case:?}: {reader} must invent no {withheld} for a role nothing has used, \
             got {invented}: {body}"
        );
    }
}

/// RULE: a `CreateRole` whose trust policy names a service that assumes its roles under
/// another service's principal is refused with `MalformedPolicyDocument` and IAM's
/// invalid-principal sentence, and stores nothing — the name is free for the create that
/// names the assuming principal, whose role every reader then reports with an EMPTY
/// `RoleLastUsed`.
#[tokio::test]
async fn a_refused_service_principal_mints_nothing_and_the_stored_role_reports_its_last_use() {
    let router = router();
    let mut created: Vec<String> = Vec::new();

    for (entry_index, entry) in state::UNASSUMABLE_SERVICE_PRINCIPALS.iter().enumerate() {
        for (form_index, (case, document)) in rejected_forms(entry).into_iter().enumerate() {
            let role_name = format!("standup-{entry_index}-{form_index}");

            // The create AWS refuses: the sentence names the rejected value as the request
            // wrote it, and no role is minted.
            let (status, body) = create_role(&router, &role_name, &document).await;
            assert_invalid_principal(&case, status, &body, entry.principal);

            let (status, body) =
                call(&router, "GetRole", &[("RoleName", role_name.as_str())]).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a refused create must mint no role, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "NoSuchEntity",
                "case {case:?}: expected the modelled absence code, got {body}"
            );

            // The principal the refusal points the client at is stored under the very name
            // the refused create named, which is what "nothing was stored" means.
            let accepted = trust(&format!("\"{}\"", entry.assumed_under));
            let (status, created_body) = create_role(&router, &role_name, &accepted).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the principal {} assumes its roles under must be accepted, got \
                 {status}: {created_body}",
                entry.principal
            );
            assert_never_used_detail(&case, "CreateRole", &created_body);

            let (status, fetched) =
                call(&router, "GetRole", &[("RoleName", role_name.as_str())]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetRole must report the created role, got {status}: {fetched}"
            );
            assert_never_used_detail(&case, "GetRole", &fetched);
            let reported = document_element(&fetched, "AssumeRolePolicyDocument");
            assert_eq!(
                reported, accepted,
                "case {case:?}: GetRole must report the stored trust policy, got {reported:?}"
            );
            created.push(role_name);
        }
    }

    assert!(
        !created.is_empty(),
        "the catalog must carry at least one service for this suite to be about"
    );

    // The third reader of a role's own members answers for every one of them: the member is
    // a property of the role, so it is reported wherever the role is.
    let body = report(&router, "every created role", &[state::ENTITY_FILTER_ROLE]).await;
    for role_name in &created {
        let detail = detail_block(&body, "RoleDetailList", "RoleName", role_name);
        assert_never_used_detail(role_name, "GetAccountAuthorizationDetails", &detail);
    }
}
