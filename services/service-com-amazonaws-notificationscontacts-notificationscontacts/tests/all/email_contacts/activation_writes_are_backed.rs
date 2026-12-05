// SPDX-License-Identifier: CC0-1.0

//! What a SUCCESS of this service's activation slice means, driven end to end over HTTP.
//!
//! RULE: a state-changing call of this service answers success only when the writes it
//! reports have LANDED in the store, and a record it cannot resolve is the modelled 404
//! naming that resource — so no call of the slice can answer a success that wrote
//! nothing, nor report a comparison against a token whose attempt it never spent.
//!
//! The rows below span what the rule generalises over: how many attempts the activating
//! call is (the write it lands is the same whichever attempt it is), which of the two
//! mutating activation calls is made, and the ways an ARN comes to resolve to no stored
//! contact — never created, or removed at each stage of the activation it could be
//! removed at. Each case reads the writes back the two ways a caller can: through
//! `GetEmailContact` over the wire, and — for the activation token, which this service
//! never puts on the wire — out of the store the harness hands out.
//!
//! This suite is a child module of `tests/all/email_contacts.rs`, the suite that owns the
//! harness every case drives (the production `MultiServiceRouter`, restJson1
//! serialization and the modelled-constraint walk), so the wire path and the engine are
//! that one harness rather than a second copy of it.

use serde_json::Value;
use service_com_amazonaws_notificationscontacts_notificationscontacts::state::{
    ACTIVATION_TOKEN_RESOURCE_TITLE, ACTIVATION_TOKEN_RESOURCE_TYPE, CONTACT_RESOURCE_TITLE,
    CONTACT_RESOURCE_TYPE, MAX_ACTIVATION_ATTEMPTS, STATUS_ACTIVE, STATUS_INACTIVE,
};

use crate::activation_code_bounds::{status_of, token_attempts, wrong_codes};

use super::{
    activate, as_millis, create_ok, delete, emulator, error_code, get, get_ok, issued_code,
    send_code, unknown_arn, Emulator,
};

/// A well-formed activation code — seven lowercase alphanumerics, the modelled `Token` —
/// for a call whose contact does not exist, so the modelled walk admits the request and
/// only the store can refuse it.
const WELL_FORMED_CODE: &str = "abcdefg";

/// Assert that `body` is the modelled 404 for a resource this service could not resolve,
/// naming WHICH resource it was: the sentence, the `resourceId` and the `resourceType`
/// the shape carries are all checked, so a 404 about the wrong resource fails here.
fn assert_not_found(case: &str, status: u16, body: &Value, arn: &str, title: &str, kind: &str) {
    assert_eq!(
        status, 404,
        "case {case:?}: an unresolvable record must be the modelled 404, got {status} / {body:?}"
    );
    assert_eq!(
        error_code(body),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {body:?}"
    );
    for (member, expected) in [
        ("message", format!("{title} with arn {arn} not found")),
        ("resourceId", arn.to_string()),
        ("resourceType", kind.to_string()),
    ] {
        let actual = body.get(member).and_then(Value::as_str);
        assert_eq!(
            actual,
            Some(expected.as_str()),
            "case {case:?}: {member} must be {expected:?}, got {actual:?} in {body:?}"
        );
    }
}

/// A contact with an outstanding activation token, and the code that token holds.
async fn contact_awaiting_activation(em: &Emulator, name: &str) -> (String, String) {
    let arn = create_ok(em, name, &format!("{name}@example.com")).await;
    let (status, body) = send_code(em, &arn).await;
    assert_eq!(
        status, 200,
        "setup {name:?}: the send must mint an activation token, got {status} / {body:?}"
    );
    let code = issued_code(em, &arn).expect("the send must persist a code");
    (arn, code)
}

/// RULE: the 200 of an activation states that its writes landed — the status is `active`,
/// `updateTime` has moved, and the attempt the call made against the token is spent —
/// whichever attempt of the token's budget that call happens to be. Its idempotent
/// repeat, which activates nothing, writes nothing.
#[tokio::test]
async fn an_activation_that_answers_success_has_written_everything_it_reports() {
    let em = emulator();

    // Rows differ along the one thing the rule generalises over: how many attempts the
    // token has already taken when the activating call is made — the first attempt, a
    // middle one, and the last one its documented budget admits.
    let budget = MAX_ACTIVATION_ATTEMPTS as usize;
    for spent in [0usize, 1, budget - 1] {
        let case = format!("activated on attempt {}", spent + 1);
        let (arn, code) = contact_awaiting_activation(&em, &format!("backed-{spent}")).await;

        for (index, wrong) in wrong_codes(&code, spent).iter().enumerate() {
            let (status, body) = activate(&em, &arn, wrong).await;
            assert_eq!(
                status, 400,
                "case {case:?}: wrong code {} of {spent} must be the modelled 400, got \
                 {status} / {body:?}",
                index + 1
            );
        }

        let before = get_ok(&em, &arn).await;
        let created = as_millis(&before, "creationTime");
        let update_before = as_millis(&before, "updateTime");
        assert_eq!(
            status_of(&em, &arn).await,
            STATUS_INACTIVE,
            "case {case:?}: the contact must still be {STATUS_INACTIVE} before the \
             activating call"
        );

        let (status, body) = activate(&em, &arn, &code).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the outstanding code must activate the contact, got {status} \
             / {body:?}"
        );

        let after = get_ok(&em, &arn).await;
        let reported = after.get("status").and_then(Value::as_str);
        assert_eq!(
            reported,
            Some(STATUS_ACTIVE),
            "case {case:?}: the success says the status write landed, so the contact must \
             read back {STATUS_ACTIVE}, got {reported:?}"
        );
        let update_after = as_millis(&after, "updateTime");
        assert!(
            update_after > update_before && update_after > created,
            "case {case:?}: the activation must move updateTime past {update_before} \
             (creation {created}), got {update_after}"
        );
        assert_eq!(
            token_attempts(&em, &arn),
            Some(spent as u32 + 1),
            "case {case:?}: the activating call is an attempt against the token too, so \
             {} attempts must be spent",
            spent + 1
        );

        // The idempotent repeat activates nothing, so it writes nothing: neither the
        // instant the record reports nor the budget the token has left moves.
        let (status, body) = activate(&em, &arn, &code).await;
        assert_eq!(
            status, 200,
            "case {case:?}: repeating the activating call must stay 200, got {status} / \
             {body:?}"
        );
        let repeated = get_ok(&em, &arn).await;
        assert_eq!(
            as_millis(&repeated, "updateTime"),
            update_after,
            "case {case:?}: the no-op repeat changes nothing, so updateTime must stay at \
             {update_after}, got {repeated:?}"
        );
        assert_eq!(
            token_attempts(&em, &arn),
            Some(spent as u32 + 1),
            "case {case:?}: the no-op repeat spends no attempt"
        );
    }
}

/// RULE: a call of the activation slice that cannot resolve the contact its ARN names
/// answers the modelled 404 for that contact and writes nothing — it never answers a
/// success, whichever of the two mutating calls it is and however the ARN came to name
/// no stored record.
#[tokio::test]
async fn an_activation_call_whose_contact_cannot_be_resolved_refuses_rather_than_succeeds() {
    let em = emulator();

    // Rows: every way an ARN this service admits comes to resolve to no stored contact —
    // one that was never minted, and one removed at each stage of the activation a
    // contact can be removed at.
    for stage in [
        "never created",
        "deleted while inactive",
        "deleted after a code was sent",
        "deleted after it was activated",
    ] {
        let arn = match stage {
            "never created" => unknown_arn('q'),
            _ => {
                let name = format!("gone-{}", stage.replace(' ', "-"));
                let (arn, code) = contact_awaiting_activation(&em, &name).await;
                if stage == "deleted after it was activated" {
                    let (status, body) = activate(&em, &arn, &code).await;
                    assert_eq!(
                        status, 200,
                        "case {stage:?}: the setup activation must answer 200, got \
                         {status} / {body:?}"
                    );
                }
                let (status, body) = delete(&em, &arn).await;
                assert_eq!(
                    status, 200,
                    "case {stage:?}: the delete must answer 200, got {status} / {body:?}"
                );
                arn
            }
        };

        // Both mutating calls of the slice resolve the same record, so both owe the same
        // refusal for an ARN that names none.
        for call in ["SendActivationCode", "ActivateEmailContact"] {
            let case = format!("{call} against a contact {stage}");
            let (status, body) = if call == "SendActivationCode" {
                send_code(&em, &arn).await
            } else {
                activate(&em, &arn, WELL_FORMED_CODE).await
            };
            assert_not_found(
                &case,
                status,
                &body,
                &arn,
                CONTACT_RESOURCE_TITLE,
                CONTACT_RESOURCE_TYPE,
            );
            // Nothing was written: the refusal did not materialise a record, so the read
            // is still a 404 and no activation token exists for the ARN.
            let (read, read_body) = get(&em, &arn).await;
            assert_eq!(
                read, 404,
                "case {case:?}: the refusal must not materialise a record, got {read} / \
                 {read_body:?}"
            );
            let token = issued_code(&em, &arn);
            assert_eq!(
                token, None,
                "case {case:?}: the refusal must leave no activation token, got {token:?}"
            );
        }
    }
}

/// RULE: the 404 names the resource that could NOT be resolved — the contact when the
/// contact is missing, and the activation token when the contact is there but holds no
/// token for a code to be compared against.
#[tokio::test]
async fn the_refusal_names_whichever_of_the_two_resources_is_missing() {
    let em = emulator();

    // The contact exists and holds no token: the missing resource is the token, so the
    // same status carries the token's own name rather than the contact's.
    let arn = create_ok(&em, "never-sent", "never-sent@example.com").await;
    let (status, body) = activate(&em, &arn, WELL_FORMED_CODE).await;
    assert_not_found(
        "a contact that was never sent a code",
        status,
        &body,
        &arn,
        ACTIVATION_TOKEN_RESOURCE_TITLE,
        ACTIVATION_TOKEN_RESOURCE_TYPE,
    );
    assert_eq!(
        status_of(&em, &arn).await,
        STATUS_INACTIVE,
        "a refused activation must leave the contact {STATUS_INACTIVE}"
    );
    assert_eq!(
        token_attempts(&em, &arn),
        None,
        "a contact that was never sent a code holds no token to spend an attempt on"
    );

    // The contact does not exist at all: the missing resource is the contact.
    let missing = unknown_arn('r');
    let (status, body) = activate(&em, &missing, WELL_FORMED_CODE).await;
    assert_not_found(
        "an ARN naming no stored contact",
        status,
        &body,
        &missing,
        CONTACT_RESOURCE_TITLE,
        CONTACT_RESOURCE_TYPE,
    );
}
