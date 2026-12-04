// SPDX-License-Identifier: CC0-1.0

//! WHEN a gate whose verdict depends on the STORED rule is judged, relative to
//! the lookup of the rule the request names.
//!
//! The rule under test: a gate whose verdict is read off the stored resource is
//! judged only on a resource that is there, so a request naming a rule the store
//! does not hold is answered by the rule's absence — 404
//! `ResourceNotFoundException` naming the ARN it was sent, the wording every
//! mutation of a rule reports an absence with
//! ([`crate::not_found_wording`]) — whatever members the body carries, and never
//! by a gate judging a rule that does not exist. This is where every other
//! resource-scoped call of this service judges standing: `StartAutomationEvent`
//! and `RollbackAutomationEvent` resolve the recommended action and the event
//! first and answer 403 only for a resource they found.
//!
//! The table below drives that over what the rule generalises over: WHICH
//! members the body carries (the ones that decide where the rule's actions land —
//! the `ruleType` and the `organizationConfiguration` whose `accountIds` are that
//! scope — each alone and together, plus members that decide nothing), whether
//! the scope they would put into effect is one the caller may automate in, the
//! FORM the absent ARN takes, whether that ARN belonged to a rule that was
//! deleted, the revision sent, and whether the request carries a client token.
//!
//! The converse half asserts the gate is still the gate: the same bodies against
//! a rule that IS stored keep their 403 (and the merged-pair refusal keeps its
//! 400), so the only thing the ordering changes is the answer for a rule that is
//! not there.
//!
//! Every call goes over the wire — an awsJson1_0 `POST /` through the same
//! router the emulator binary mounts — through the harness
//! `automation_rule_lifecycle` owns, so nothing reaches into the store.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;

use crate::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator, error_code, member, minimal_rule, string_member,
};
use crate::error_payloads::error_message;
use crate::member_account_association_gate::assert_access_denied;
// The account lists and the configuration form are the ones the suite about the
// scope gate itself already builds, rather than a second copy of them.
use crate::organization_rule_scope_gate::{
    member_ids, organization_rule, rule_count, scope_configuration,
};

/// An organizational unit id in the form `OrganizationalUnitId` admits
/// (`^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`, from
/// `smithy_query(query="shape",shape="OrganizationalUnitId")`). No enrollment
/// configuration puts it in the `AnyAllowed` organization rule mode, so a
/// configuration including it names a scope the caller may not automate in.
const ORGANIZATIONAL_UNIT_ID: &str = "ou-ab12-11111111";

/// Rule ids spanning the forms the model's `RuleArn` admits after
/// `automation-rule/` (`[a-zA-Z0-9_-]+`, from
/// `smithy_query(query="shape",shape="RuleArn")`): the 16-hex-character shape a
/// created rule carries, a one-character id, the punctuation the class allows,
/// and a long mixed-case id. None of them is ever created.
const ABSENT_RULE_IDS: [&str; 4] = [
    "0123456789abcdef",
    "z",
    "never_created-rule",
    "MixedCase9_id-0",
];

/// The message a mutation's not-found carries: the ARN the request supplied, and
/// nothing else from the request.
fn expected_absence_message(rule_arn: &str) -> String {
    format!("Rule with ARN {rule_arn} does not exist")
}

/// Assert a call was answered by the rule's absence, with the wording a mutation
/// of a rule reports an absence with.
fn assert_absent(response: &(u16, Value), rule_arn: &str, case: &str) {
    let (status, body) = response;
    assert_eq!(
        *status, 404,
        "case {case:?}: expected HTTP 404 for an ARN no rule has, got {status} and {body}"
    );
    assert_eq!(
        error_code(body),
        "ResourceNotFoundException",
        "case {case:?}: expected error code ResourceNotFoundException, got {body}"
    );
    let expected = expected_absence_message(rule_arn);
    assert_eq!(
        error_message(body),
        expected,
        "case {case:?}: expected message {expected:?}, got {:?}",
        error_message(body)
    );
}

/// The members an update's body can carry besides the ARN and the revision, as
/// `(case, body)`.
///
/// The scope-deciding members are `ruleType` and `organizationConfiguration`
/// (`smithy_query(query="operation",operation="UpdateAutomationRule")`), so the
/// rows cross them: each alone, both together, both values of `RuleType`, a
/// scope the caller may automate in (its own account) and several it may not
/// (accounts no `AssociateAccounts` ever named, and an organizational unit in no
/// `AnyAllowed` mode), beside bodies whose members decide no scope at all.
fn update_bodies() -> Vec<(String, Value)> {
    let caller = state::caller_account_id();
    let one_unservable = member_ids(1301, 1);
    let several_unservable = member_ids(1401, 3);
    let mut bodies = vec![
        (
            "a description only".to_string(),
            json!({"description": "must not be applied"}),
        ),
        ("a status only".to_string(), json!({"status": "Inactive"})),
        ("a name only".to_string(), json!({"name": "renamed"})),
        (
            "the account rule type".to_string(),
            json!({"ruleType": "AccountRule"}),
        ),
        (
            "the organization rule type and no configuration".to_string(),
            json!({"ruleType": "OrganizationRule"}),
        ),
        (
            "the organization rule type over one never-associated account".to_string(),
            json!({
                "ruleType": "OrganizationRule",
                "organizationConfiguration":
                    scope_configuration("BeforeAccountRules", Some(&one_unservable)),
            }),
        ),
        (
            "the organization rule type over several never-associated accounts".to_string(),
            json!({
                "ruleType": "OrganizationRule",
                "organizationConfiguration":
                    scope_configuration("AfterAccountRules", Some(&several_unservable)),
            }),
        ),
        (
            "a configuration over a never-associated account and no rule type".to_string(),
            json!({
                "organizationConfiguration":
                    scope_configuration("BeforeAccountRules", Some(&one_unservable)),
            }),
        ),
        (
            "a configuration over an organizational unit and no rule type".to_string(),
            json!({
                "organizationConfiguration": {
                    "ruleApplyOrder": "BeforeAccountRules",
                    "organizationalUnitIds": [ORGANIZATIONAL_UNIT_ID],
                },
            }),
        ),
        (
            "the organization rule type over the caller's own account".to_string(),
            json!({
                "ruleType": "OrganizationRule",
                "organizationConfiguration":
                    scope_configuration("BeforeAccountRules", Some(std::slice::from_ref(&caller))),
            }),
        ),
        (
            "the account rule type with a configuration".to_string(),
            json!({
                "ruleType": "AccountRule",
                "organizationConfiguration":
                    scope_configuration("BeforeAccountRules", Some(&one_unservable)),
            }),
        ),
    ];
    // The same scope-deciding body once more carrying a client token, because a
    // body that is refused must be refused the same way whether or not it asks
    // for idempotency.
    bodies.push((
        "the organization rule type over a never-associated account, with a client token"
            .to_string(),
        json!({
            "ruleType": "OrganizationRule",
            "organizationConfiguration":
                scope_configuration("BeforeAccountRules", Some(&one_unservable)),
            "clientToken": "absent-rule-token",
        }),
    ));
    bodies
}

/// A request for `rule_arn` at `revision`, carrying `body`'s members.
fn request_for(body: &Value, rule_arn: &str, revision: i64) -> Value {
    let mut request = body.clone();
    request["ruleArn"] = json!(rule_arn);
    request["ruleRevision"] = json!(revision);
    request
}

/// An update naming a rule the store does not hold is answered by that rule's
/// absence, whatever members the body carries — including the members that
/// decide where an organization rule's actions land, and a scope the caller may
/// not automate in — for every form the ARN can take, including the ARN of a
/// rule that existed and was deleted, and for a revision no rule ever had.
#[tokio::test]
async fn an_absent_rule_is_reported_absent_whatever_the_body_carries() {
    let router = emulator();

    // The ARN of a rule that DID exist: created and deleted over the wire, so
    // the store's own ARN form is one of the cases (the retry a client makes
    // after losing a race).
    let created = call_ok(&router, "CreateAutomationRule", &minimal_rule("gone"), "setup").await;
    let deleted_arn = string_member(&created, "ruleArn");
    let deleted_revision = member(&created, "ruleRevision")
        .as_i64()
        .expect("the created rule carries a revision");
    call_ok(
        &router,
        "DeleteAutomationRule",
        &json!({"ruleArn": deleted_arn, "ruleRevision": deleted_revision}),
        "setup",
    )
    .await;

    let mut arns = vec![("a deleted rule".to_string(), deleted_arn)];
    arns.extend(
        ABSENT_RULE_IDS
            .iter()
            .map(|id| ((*id).to_string(), state::rule_arn(id))),
    );

    for (body_case, body) in update_bodies() {
        for (arn_case, rule_arn) in &arns {
            // The revision is the rule's concurrency token, which an absent rule
            // has no value of: the one the deleted rule carried, and one no rule
            // ever had, must both be answered by the absence.
            for revision in [deleted_revision, deleted_revision + 41] {
                let case = format!("{body_case} on {arn_case} at revision {revision}");
                let response = call(
                    &router,
                    "UpdateAutomationRule",
                    &request_for(&body, rule_arn, revision),
                )
                .await;
                assert_absent(&response, rule_arn, &case);
                let message = error_message(&response.1);
                assert!(
                    message.contains(rule_arn),
                    "case {case:?}: the refusal must name the ARN the request sent, \
                     got {message:?}"
                );
            }
        }
    }

    // A refusal for an absent rule creates nothing: the store still holds no
    // rule after every row above.
    let remaining = rule_count(&router, "after-the-refusals").await;
    assert_eq!(
        remaining, 0,
        "case \"after-the-refusals\": an update of an absent rule must store no rule, \
         got {remaining}"
    );
}

/// What a stored rule the row is judged against starts life as.
#[derive(Debug)]
enum Stored {
    /// An `AccountRule`, which carries no organization configuration.
    AccountRule,
    /// An `OrganizationRule` scoped to the caller's own account, a scope every
    /// caller may automate in.
    OrganizationRuleOverTheCaller,
}

/// The answer a row expects from the rule that IS stored.
#[derive(Debug)]
enum Answer {
    Served,
    /// The standing gate's refusal: HTTP 403 `AccessDeniedException`.
    AccessDenied,
    /// The merged-pair refusal: HTTP 400 `InvalidParameterValueException`.
    InapplicableMember,
}

/// The converse half of the rule: the lookup moving ahead of the gate changes
/// nothing about a rule that IS stored. The same bodies that are answered 404
/// above keep the gate's 403 when the ARN names a rule — including the body that
/// writes a configuration and no rule type, whose verdict is read off the STORED
/// rule type — and the merged-pair refusal keeps its 400. Each row sends the very
/// same body at an absent ARN too, so the only difference between the two
/// answers is whether the rule exists.
#[tokio::test]
async fn the_same_body_keeps_the_gates_verdict_once_the_rule_exists() {
    let caller = state::caller_account_id();
    let unservable = member_ids(1501, 2);

    let rows: Vec<(&str, Stored, Value, Answer)> = vec![
        (
            "turn an account rule into an organization rule over never-associated accounts",
            Stored::AccountRule,
            json!({
                "ruleType": "OrganizationRule",
                "organizationConfiguration":
                    scope_configuration("BeforeAccountRules", Some(&unservable)),
            }),
            Answer::AccessDenied,
        ),
        (
            "re-scope a stored organization rule to never-associated accounts",
            Stored::OrganizationRuleOverTheCaller,
            json!({
                "organizationConfiguration":
                    scope_configuration("AfterAccountRules", Some(&unservable)),
            }),
            Answer::AccessDenied,
        ),
        (
            "re-scope a stored organization rule to an organizational unit",
            Stored::OrganizationRuleOverTheCaller,
            json!({
                "organizationConfiguration": {
                    "ruleApplyOrder": "BeforeAccountRules",
                    "organizationalUnitIds": [ORGANIZATIONAL_UNIT_ID],
                },
            }),
            Answer::AccessDenied,
        ),
        (
            "re-assert the organization type of a stored organization rule",
            Stored::OrganizationRuleOverTheCaller,
            json!({"ruleType": "OrganizationRule"}),
            Answer::Served,
        ),
        (
            "turn an account rule into an organization rule over the caller's own account",
            Stored::AccountRule,
            json!({
                "ruleType": "OrganizationRule",
                "organizationConfiguration":
                    scope_configuration("BeforeAccountRules", Some(std::slice::from_ref(&caller))),
            }),
            Answer::Served,
        ),
        (
            "write a configuration onto a rule that stays an account rule",
            Stored::AccountRule,
            json!({
                "organizationConfiguration":
                    scope_configuration("BeforeAccountRules", Some(&unservable)),
            }),
            Answer::InapplicableMember,
        ),
    ];

    for (case, stored, body, answer) in rows {
        let router = emulator();
        let create = match stored {
            Stored::AccountRule => minimal_rule("stored"),
            Stored::OrganizationRuleOverTheCaller => {
                organization_rule("stored", Some(std::slice::from_ref(&caller)))
            }
        };
        let created = call_ok(&router, "CreateAutomationRule", &create, case).await;
        let rule_arn = string_member(&created, "ruleArn");
        let revision = member(&created, "ruleRevision")
            .as_i64()
            .expect("the created rule carries a revision");

        let present = call(
            &router,
            "UpdateAutomationRule",
            &request_for(&body, &rule_arn, revision),
        )
        .await;
        match answer {
            Answer::Served => {
                let (status, serve_body) = &present;
                assert_eq!(
                    *status, 200,
                    "case {case:?}: a body the gates admit must be served, got {status} \
                     and {serve_body}"
                );
                assert_eq!(
                    member(serve_body, "ruleRevision").as_i64(),
                    Some(revision + 1),
                    "case {case:?}: a served update must bump the revision, got {serve_body}"
                );
            }
            Answer::AccessDenied => assert_access_denied(present.clone(), case),
            Answer::InapplicableMember => assert_refused(
                present.clone(),
                400,
                "InvalidParameterValueException",
                case,
            ),
        }

        // The SAME body at an ARN no rule has: the rule's absence, not the gate's
        // verdict.
        let absent_arn = state::rule_arn("0123456789abcdef");
        let absent = call(
            &router,
            "UpdateAutomationRule",
            &request_for(&body, &absent_arn, revision),
        )
        .await;
        assert_absent(&absent, &absent_arn, &format!("{case}: at an absent ARN"));
    }
}

/// A refusal for an absent rule records no client token: the token the refused
/// request carried is still fresh, so a later, different update of a rule that
/// does exist is served under it rather than refused as a mismatch or answered
/// as a replay.
#[tokio::test]
async fn an_absent_rule_refusal_records_no_client_token() {
    let router = emulator();
    let case = "token-after-an-absence";
    let token = "absent-rule-token-1";

    let created = call_ok(&router, "CreateAutomationRule", &minimal_rule("stored"), case).await;
    let rule_arn = string_member(&created, "ruleArn");
    let revision = member(&created, "ruleRevision")
        .as_i64()
        .expect("the created rule carries a revision");

    let absent_arn = state::rule_arn("never_created-rule");
    let mut refused = json!({
        "ruleType": "OrganizationRule",
        "organizationConfiguration":
            scope_configuration("BeforeAccountRules", Some(&member_ids(1601, 1))),
        "clientToken": token,
    });
    refused["ruleArn"] = json!(absent_arn);
    refused["ruleRevision"] = json!(revision);
    assert_absent(
        &call(&router, "UpdateAutomationRule", &refused).await,
        &absent_arn,
        case,
    );

    // The same token, now on a rule that exists and with different members: it
    // is served, which it could not be had the refusal spent the token.
    let served = call_ok(
        &router,
        "UpdateAutomationRule",
        &json!({
            "ruleArn": rule_arn,
            "ruleRevision": revision,
            "description": "applied under the token the absence left unspent",
            "clientToken": token,
        }),
        case,
    )
    .await;
    assert_eq!(
        member(&served, "description").as_str(),
        Some("applied under the token the absence left unspent"),
        "case {case:?}: the update must apply the description it carried, got {served}"
    );
    assert_eq!(
        member(&served, "ruleRevision").as_i64(),
        Some(revision + 1),
        "case {case:?}: the served update must bump the revision, got {served}"
    );

    // Read back through the implemented reader: the merged rule a later reader
    // sees is the one the served update wrote, and the refused one applied
    // nothing — the rule is still an account rule with no configuration.
    let read_back = call_ok(
        &router,
        "GetAutomationRule",
        &json!({"ruleArn": rule_arn}),
        case,
    )
    .await;
    assert_eq!(
        member(&read_back, "description").as_str(),
        Some("applied under the token the absence left unspent"),
        "case {case:?}: the update must be what a later read sees, got {read_back}"
    );
    assert_eq!(
        member(&read_back, "ruleType").as_str(),
        Some("AccountRule"),
        "case {case:?}: the refused update must have applied no member, got {read_back}"
    );
    assert!(
        member(&read_back, "organizationConfiguration").is_null(),
        "case {case:?}: the refused update must have written no configuration, got {read_back}"
    );
}
