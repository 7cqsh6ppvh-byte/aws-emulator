// SPDX-License-Identifier: CC0-1.0

//! A Chime SDK Identity endpoint register that the Amazon PINPOINT APPLICATION its
//! `ResourceArn` addresses does not resolve for materialises NOTHING.
//!
//! RULE: the register resolves that application against the service that owns applications
//! BEFORE it writes anything, so a register Pinpoint answers it holds no such application for
//! is refused (HTTP 403 `ForbiddenException`, the fixed sentence "You are not authorized to
//! perform this action.") and leaves the account exactly as it was: no endpoint under the
//! user, no `ClientRequestToken` bound to a request that was never served, and not one of the
//! user's endpoint slots spent.
//!
//! The sibling suite
//! [`super::chime_identity_endpoint_resolves_its_pinpoint_application`] pins the DECISION —
//! which registers are refused, with what status, code and sentence — and that the refused
//! ones leave no endpoint behind. What it does not reach is the rest of the account state a
//! served register writes, which is what this suite is about, because an effect a refusal
//! leaves behind diverges from AWS just as a refusal that never happens does:
//!
//! * the token: `ClientRequestToken` is `@idempotencyToken`, so a token this service has
//!   recorded decides the answer to the next register carrying it — the endpoint it stood for
//!   when the request matches, and the modelled `ConflictException` when it does not. A token
//!   a REFUSED register had recorded would therefore answer, or refuse, a later register the
//!   caller is entitled to have served; a token the refusal left unused is free to carry the
//!   corrected request, and only the SERVED register binds it from then on.
//! * the quota: a user holds at most
//!   `MAX_APP_INSTANCE_USER_ENDPOINTS` endpoints, so a slot spent on a refused register would
//!   cost the caller an endpoint AWS never charged it for, and would make the user report
//!   itself full one register early.
//!
//! The rows differ along what the rule generalises over: whether the application the ARN
//! addresses was never created or was created and then deleted through Pinpoint's own
//! `DeleteApp`, the form of the application id (the 32-hexadecimal-character form Pinpoint
//! mints and two forms it never would), and — for the token half — the endpoint `Type` the
//! register carries, every value of `AppInstanceUserEndpointType`.
//!
//! This suite lives beside the router because the applications are Pinpoint's: the
//! application every served register below resolves is one Pinpoint's own `CreateApp` minted
//! on the SAME engine that serves Chime SDK Identity, and every refusal is grounded in what
//! Pinpoint actually answered.
//!
//! Sources: `smithy_query(query="operation",operation="RegisterAppInstanceUserEndpoint")` —
//! success `code: 201`, `ForbiddenException` at 403, `ConflictException` at 409,
//! `ResourceLimitExceededException` at 400, and `ClientRequestToken` carrying
//! `@idempotencyToken`; `smithy_query(query="shape",shape="AppInstanceUserEndpointType")` for
//! the endpoint types. The listing every case reads the account state back through is the
//! sibling suite's `registered_endpoint_ids`, which follows `NextToken` to the end.

use service_com_amazonaws_chimesdkidentity_chimeidentityservice::state::MAX_APP_INSTANCE_USER_ENDPOINTS;

use crate::chime_identity_endpoint_resolves_its_pinpoint_application::{
    app_instance_user, create_application, delete_application, endpoint_state, pinpoint_arn,
    register, registered_endpoint_ids, router, Reply, ENDPOINT_TYPES,
};

/// The sentence the refusal carries, verbatim as the recording has it: the whole of it is fixed
/// text, with nothing of the request interpolated.
const UNAUTHORIZED_ACTION: &str = "You are not authorized to perform this action.";

/// Assert `answer` is the modelled refusal a register earns when the application its
/// `ResourceArn` addresses does not resolve: 403 `ForbiddenException` carrying the fixed
/// sentence.
fn assert_refused(case: &str, answer: &Reply) {
    assert_eq!(
        (answer.status, answer.error_code().as_str()),
        (403, "ForbiddenException"),
        "case {case:?}: expected the modelled 403 refusal, got {} {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.message(),
        UNAUTHORIZED_ACTION,
        "case {case:?}: expected the fixed refusal sentence, got {:?}",
        answer.body
    );
}

/// Assert `answer` is a served register, and answer the `EndpointId` it minted.
fn served_endpoint_id(case: &str, answer: &Reply) -> String {
    assert_eq!(
        answer.status, 201,
        "case {case:?}: expected the register to be served 201, got {} {:?}",
        answer.status, answer.body
    );
    let endpoint_id = answer.string("EndpointId").to_string();
    assert!(
        !endpoint_id.is_empty(),
        "case {case:?}: a served register answers with an EndpointId, got {:?}",
        answer.body
    );
    endpoint_id
}

/// The application ids a register cannot resolve, against the one application Pinpoint holds:
/// an id of the form Pinpoint mints that was never created, one Pinpoint minted and has since
/// deleted, and two ids outside that form it holds no application under either. `withdrawn`
/// is the deleted one, so the row set is built where that id is known.
fn unresolvable_ids(withdrawn: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "an application of the minted form that was never created",
            format!("{:032x}", 0x7a57u128),
        ),
        (
            "an application Pinpoint held and has deleted",
            withdrawn.to_string(),
        ),
        (
            "an id shorter than the minted form that names no application",
            "abc123".to_string(),
        ),
        (
            "an id outside the minted alphabet that names no application",
            "not-an-app-id".to_string(),
        ),
    ]
}

/// RULE: a register refused because its `ResourceArn`'s application does not resolve records
/// nothing for its `ClientRequestToken`, so the SAME token presented again — now addressing
/// an application Pinpoint does hold, which is a different request — is served rather than
/// answered as a retry of, or refused as a mismatched reuse of, a register that never
/// happened. The token is bound by the register that WAS served: presented a third time with
/// that same request it answers with the endpoint that register minted and mints no second
/// one.
#[tokio::test]
async fn a_refused_register_leaves_its_client_request_token_unused() {
    let router = router();
    let user = app_instance_user(&router, "token-owner").await;
    let held = create_application(&router, "token-held").await;
    let withdrawn = create_application(&router, "token-withdrawn").await;
    delete_application(&router, &withdrawn).await;

    let mut served = Vec::new();
    for (row, (label, application_id)) in unresolvable_ids(&withdrawn).into_iter().enumerate() {
        for endpoint_type in ENDPOINT_TYPES {
            let case = format!("{label} ({endpoint_type})");
            // `ClientRequestToken` is `^[-_a-zA-Z0-9]*$`, so the row index names the token.
            let token = format!("token-{row}-{endpoint_type}");

            let refused = register(
                &router,
                &user,
                &token,
                endpoint_type,
                &pinpoint_arn(&application_id),
            )
            .await;
            assert_refused(&case, &refused);

            // The same token, now carrying the corrected request. A token the refusal had
            // recorded would answer about the endpoint it stood for, or be refused 409 as a
            // reuse with different parameters; a served 201 is what shows the refusal wrote
            // nothing for it.
            let corrected = register(
                &router,
                &user,
                &token,
                endpoint_type,
                &pinpoint_arn(&held),
            )
            .await;
            let endpoint_id = served_endpoint_id(&case, &corrected);
            let state = endpoint_state(&router, &user, &endpoint_id).await;
            assert_eq!(
                (state.0.as_str(), state.1.as_deref()),
                ("ACTIVE", None),
                "case {case:?}: an endpoint whose application resolves is ACTIVE with no \
                 reason, got {state:?}"
            );

            // The SERVED register is what binds the token from here on.
            let retried = register(
                &router,
                &user,
                &token,
                endpoint_type,
                &pinpoint_arn(&held),
            )
            .await;
            assert_eq!(
                (retried.status, retried.string("EndpointId")),
                (201, endpoint_id.as_str()),
                "case {case:?}: expected the retry to answer with the endpoint the served \
                 register minted ({endpoint_id}), got {} {:?}",
                retried.status,
                retried.body
            );
            served.push(endpoint_id);
        }
    }

    // Exactly one endpoint per served register, and nothing for any refusal or retry.
    let listed = registered_endpoint_ids(&router, &user).await;
    assert_eq!(
        listed.len(),
        served.len(),
        "expected only the served registers to leave an endpoint, got {listed:?} against \
         {served:?}"
    );
    for endpoint_id in &served {
        assert!(
            listed.contains(endpoint_id),
            "expected the listing to report the served endpoint {endpoint_id}, got {listed:?}"
        );
    }
}

/// RULE: a refused register spends none of the user's endpoint capacity, so a user one slot
/// short of `MAX_APP_INSTANCE_USER_ENDPOINTS` still has that slot after any number of
/// registers refused for an application that does not resolve — the next register addressing
/// an application Pinpoint holds is served — and only the one AFTER it, with every slot
/// filled by a SERVED register, earns the modelled capacity refusal.
#[tokio::test]
async fn refused_registers_spend_none_of_the_users_endpoint_capacity() {
    let router = router();
    let user = app_instance_user(&router, "quota-owner").await;
    let held = create_application(&router, "quota-held").await;
    let withdrawn = create_application(&router, "quota-withdrawn").await;
    delete_application(&router, &withdrawn).await;

    // Fill every slot but the last with served registers, so what the last one answers is
    // decided by whether the refusals below spent it.
    let resolving = pinpoint_arn(&held);
    for slot in 0..MAX_APP_INSTANCE_USER_ENDPOINTS - 1 {
        let answer = register(
            &router,
            &user,
            &format!("quota-fill-{slot}"),
            "GCM",
            &resolving,
        )
        .await;
        served_endpoint_id(&format!("filling slot {slot}"), &answer);
    }

    for (row, (label, application_id)) in unresolvable_ids(&withdrawn).into_iter().enumerate() {
        let case = format!("{label} against a nearly full user");
        let answer = register(
            &router,
            &user,
            &format!("quota-refused-{row}"),
            "APNS",
            &pinpoint_arn(&application_id),
        )
        .await;
        assert_refused(&case, &answer);
    }

    // The last slot is still the caller's: the refusals charged it nothing.
    let last = register(&router, &user, "quota-last-slot", "APNS_SANDBOX", &resolving).await;
    served_endpoint_id("the last free slot", &last);

    // And only now, with every slot held by a served endpoint, is the user full.
    let over = register(&router, &user, "quota-over", "GCM", &resolving).await;
    assert_eq!(
        (over.status, over.error_code().as_str()),
        (400, "ResourceLimitExceededException"),
        "case \"a full user\": expected the modelled capacity refusal, got {} {:?}",
        over.status,
        over.body
    );

    let listed = registered_endpoint_ids(&router, &user).await;
    assert_eq!(
        listed.len(),
        MAX_APP_INSTANCE_USER_ENDPOINTS,
        "expected the user to hold exactly the {MAX_APP_INSTANCE_USER_ENDPOINTS} endpoints \
         its served registers minted, got {}",
        listed.len()
    );
}
