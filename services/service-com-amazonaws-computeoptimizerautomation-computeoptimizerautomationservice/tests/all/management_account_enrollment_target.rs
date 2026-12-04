// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the MANAGEMENT-ACCOUNT target of the two operations that
//! carry an `OrganizationTarget` (`PutOrganizationEnrollmentConfiguration`,
//! `DeleteOrganizationEnrollmentConfiguration`).
//!
//! The rule under test: a target that names the organization's management
//! account is refused with the modelled 400 `InvalidParameterValueException`
//! naming that target — "Organization enrollment configurations can't be created
//! for the management account"
//! (`smithy_query(query="doc",shape="PutOrganizationEnrollmentConfiguration")`),
//! and the union itself states "The management account can't be specified as an
//! account target", whose `accountId` member adds "You can't specify the
//! management account"
//! (`smithy_query(query="shape",shape="OrganizationTarget")`). This emulator
//! serves ONE account, and this service serves every one of its operations as
//! that account's own management-account call — which is why none of them refuses
//! a caller for not being the management account — so that account is the
//! management account here, and a target naming it is refused whether or not an
//! organization has been recorded anywhere yet. The refusal happens before the
//! store and before the client-token ledger, so it stores nothing, removes
//! nothing and leaves the token it carried free.
//!
//! The rows span what the rule generalises over: both operations, both
//! `OrganizationRuleMode` values a put can store, both members of the
//! `OrganizationTarget` union, targets of every kind the union admits (the
//! account this emulator serves, other member accounts, the organization root, an
//! OU), and a request with and without a client token.
//!
//! No Organizations control plane is mounted here, which is exactly the state an
//! account that has never called `organizations:CreateOrganization` is in; the
//! cases where that store DOES record an organization are the cross-service
//! suite's (`compute_optimizer_enrollment_target_rejects_the_management_account`).
//!
//! Every case drives the service the way a client does — an awsJson1_0 `POST /`
//! through the same [`MultiServiceRouter`](smithy_server_runtime::MultiServiceRouter)
//! the emulator binary mounts — using the harness `automation_rule_lifecycle`
//! owns.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use super::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator_with_engine, member, string_member,
};
use super::organization_enrollment_configurations::listed_account;

/// Member account ids in the modelled `AccountId` form (`^[0-9]{12}$`) that are
/// not the account this emulator serves.
const MEMBER_A: &str = "111111111111";
const MEMBER_B: &str = "999999999999";

/// Target ids of the other `OrganizationTarget` member, each matching
/// `OrganizationalUnitId`'s modelled
/// `^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`: an organization root
/// and an OU.
const ROOT: &str = "r-abcd";
const OU: &str = "ou-abcd-11111111";

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`),
/// spelled out rather than imported so a wrong value in the implementation
/// cannot make this suite pass.
const CONFIGURATION_TYPE: &str = "OrganizationRuleMode";

/// The `OrganizationRuleMode` values, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")`.
const RULE_MODES: [&str; 2] = ["AnyAllowed", "NoneAllowed"];

/// The `OrganizationRuleModeSourceType` values this suite reads back, from
/// `smithy_query(query="shape",shape="OrganizationRuleModeSourceType")`.
const SOURCE_APPLIED: &str = "Applied";
const SOURCE_DEFAULT: &str = "Default";

/// The two operations whose input carries an `OrganizationTarget`.
const PUT: &str = "PutOrganizationEnrollmentConfiguration";
const DELETE: &str = "DeleteOrganizationEnrollmentConfiguration";

/// The modelled client-input error both of them declare, at HTTP 400.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The `accountId` member of the `OrganizationTarget` union.
fn account_target(account_id: &str) -> Value {
    json!({"accountId": account_id})
}

/// The `organizationalUnitId` member of the union.
fn organizational_unit_target(id: &str) -> Value {
    json!({"organizationalUnitId": id})
}

/// A put request for `target`, storing `mode`, under `client_token` when one is
/// given.
fn put_request(target: &Value, mode: &str, client_token: Option<&str>) -> Value {
    let mut body = json!({"target": target.clone(), "organizationRuleMode": mode});
    if let Some(token) = client_token {
        body["clientToken"] = json!(token);
    }
    body
}

/// A delete request for `target`, removing the one configuration type the model
/// declares, under `client_token` when one is given.
fn delete_request(target: &Value, client_token: Option<&str>) -> Value {
    let mut body = json!({
        "target": target.clone(),
        "configurationTypes": [CONFIGURATION_TYPE],
    });
    if let Some(token) = client_token {
        body["clientToken"] = json!(token);
    }
    body
}

/// The `message` an error body carries.
fn message_of(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The target ids `ListOrganizationEnrollmentConfigurations` reports as stored,
/// in ascending order so no case depends on the store's iteration order.
async fn stored_target_ids(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let listed = call_ok(
        router,
        "ListOrganizationEnrollmentConfigurations",
        &json!({"maxResults": 100}),
        case,
    )
    .await;
    let mut ids: Vec<String> = member(&listed, "organizationEnrollmentConfigurations")
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| string_member(row, "targetId"))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// The answer must be the modelled refusal of a target: HTTP 400,
/// `InvalidParameterValueException`, and a message stating the rule and naming
/// the target the caller has to replace.
fn assert_target_refused(answer: (u16, Value), target_id: &str, case: &str) {
    let message = message_of(&answer.1);
    assert_refused(answer, 400, INVALID_PARAMETER_VALUE, case);
    assert!(
        message.contains(target_id),
        "case {case:?}: the refusal must name the target {target_id} it is about, got {message:?}"
    );
    assert!(
        message.to_lowercase().contains("management account"),
        "case {case:?}: the refusal must state the rule it is about, got {message:?}"
    );
}

/// One row: the case name, the target, the id inside it, and whether the rule
/// refuses it.
type Row = (&'static str, Value, &'static str, bool);

/// The rows every case of this suite runs: the account this emulator serves is
/// refused, every other target the union admits is served.
fn rows() -> Vec<Row> {
    vec![
        (
            "the-account-this-emulator-serves",
            account_target(engine::EMULATOR_ACCOUNT_ID),
            engine::EMULATOR_ACCOUNT_ID,
            true,
        ),
        ("a-member-account", account_target(MEMBER_A), MEMBER_A, false),
        (
            "another-member-account",
            account_target(MEMBER_B),
            MEMBER_B,
            false,
        ),
        (
            "the-organization-root",
            organizational_unit_target(ROOT),
            ROOT,
            false,
        ),
        (
            "an-organizational-unit",
            organizational_unit_target(OU),
            OU,
            false,
        ),
    ]
}

/// Both operations refuse a target naming the account this emulator serves and
/// serve every other target, whichever rule mode the put names and whether or not
/// the request carries a client token — with no organization recorded anywhere.
#[tokio::test]
async fn the_management_account_is_refused_as_a_target_by_both_operations() {
    for mode in RULE_MODES {
        for client_token in [None, Some("target-token")] {
            for (case_name, target, target_id, refused) in rows() {
                let case = format!(
                    "{case_name}/{mode}/{}",
                    if client_token.is_some() {
                        "with-a-client-token"
                    } else {
                        "without-a-client-token"
                    }
                );
                // One fresh store per case, so each is judged on the state its
                // own calls put there.
                let (router, _engine) = emulator_with_engine();

                let put = call(&router, PUT, &put_request(&target, mode, client_token)).await;
                // A delete under the same token would be a different request, so
                // each operation gets its own token spelling.
                let delete_token = client_token.map(|_| "target-token-delete");
                let delete = call(&router, DELETE, &delete_request(&target, delete_token)).await;

                if refused {
                    assert_target_refused(put, target_id, &format!("{PUT}/{case}"));
                    assert_target_refused(delete, target_id, &format!("{DELETE}/{case}"));
                    assert!(
                        stored_target_ids(&router, &case).await.is_empty(),
                        "case {case:?}: the refused put must store no configuration"
                    );
                } else {
                    assert_eq!(
                        put.0, 200,
                        "case {case:?}: expected {PUT} to be served, got {} and {}",
                        put.0, put.1
                    );
                    assert_eq!(
                        delete.0, 200,
                        "case {case:?}: expected {DELETE} to be served, got {} and {}",
                        delete.0, delete.1
                    );
                    // The put stored the configuration and the delete removed it
                    // again, so the served pair is observable in the store.
                    assert!(
                        stored_target_ids(&router, &case).await.is_empty(),
                        "case {case:?}: the served delete must remove what the served put stored"
                    );
                }
            }
        }
    }
}

/// What the refused put did NOT do: no reader reports a configuration for the
/// management account, the mode it would have stored never becomes that account's
/// effective one, and the client token the refused call carried is still free for
/// another request.
#[tokio::test]
async fn a_refused_target_stores_nothing_and_consumes_no_client_token() {
    let (router, _engine) = emulator_with_engine();
    let management = state::caller_account_id();
    let token = "shared-client-token";

    // A configuration the store DOES hold, so the assertions below are about the
    // refused target rather than about an empty store.
    call_ok(
        &router,
        PUT,
        &put_request(&account_target(MEMBER_A), RULE_MODES[0], None),
        "arrange",
    )
    .await;

    assert_target_refused(
        call(
            &router,
            PUT,
            &put_request(&account_target(&management), RULE_MODES[1], Some(token)),
        )
        .await,
        &management,
        "put-for-the-management-account",
    );

    assert_eq!(
        stored_target_ids(&router, "after-the-refused-put").await,
        vec![MEMBER_A.to_string()],
        "case \"after-the-refused-put\": the refused put stored nothing and touched no other \
         configuration"
    );

    // The caller's own effective mode is still the default one: nothing is
    // `Applied` to it, which is what the refused put would have made it. Read
    // through both readers of that fact, so neither can report it alone.
    let own = call_ok(&router, "GetEnrollmentConfiguration", &json!({}), "own-read").await;
    assert_eq!(
        string_member(&own, "organizationRuleMode"),
        state::ORGANIZATION_RULE_MODE_NONE_ALLOWED,
        "case \"own-read\": the refused put set no mode on the management account, got {own}"
    );
    let listed_own = listed_account(&router, &management, "own-listing").await;
    assert_eq!(
        string_member(&listed_own, "organizationRuleMode"),
        state::ORGANIZATION_RULE_MODE_NONE_ALLOWED,
        "case \"own-listing\": the refused put set no mode on the management account, got \
         {listed_own}"
    );
    let own_source = string_member(member(&listed_own, "organizationRuleModeSource"), "sourceType");
    assert_eq!(
        own_source, SOURCE_DEFAULT,
        "case \"own-listing\": no configuration is applied to the management account, got \
         {listed_own}"
    );
    assert_ne!(
        own_source, SOURCE_APPLIED,
        "case \"own-listing\": the refused put must not become the Applied source of the mode, \
         got {listed_own}"
    );

    // The token the refused put carried names no request yet, so another request
    // may use it; a token the refusal had recorded would answer the modelled 409
    // `IdempotentParameterMismatchException` for these different parameters.
    call_ok(
        &router,
        PUT,
        &put_request(&account_target(MEMBER_B), RULE_MODES[0], Some(token)),
        "the-token-is-still-free",
    )
    .await;
    assert_eq!(
        stored_target_ids(&router, "after-the-served-put").await,
        vec![MEMBER_A.to_string(), MEMBER_B.to_string()],
        "case \"after-the-served-put\": the refused call left its client token free"
    );

    // The same holds for the delete: the configuration it did not name survives,
    // and its token stays free.
    assert_target_refused(
        call(
            &router,
            DELETE,
            &delete_request(&account_target(&management), Some("delete-token")),
        )
        .await,
        &management,
        "delete-for-the-management-account",
    );
    call_ok(
        &router,
        DELETE,
        &delete_request(&account_target(MEMBER_A), Some("delete-token")),
        "the-delete-token-is-still-free",
    )
    .await;
    assert_eq!(
        stored_target_ids(&router, "after-the-served-delete").await,
        vec![MEMBER_B.to_string()],
        "case \"after-the-served-delete\": the refused delete removed nothing and the served one \
         removed exactly what it named"
    );
}
