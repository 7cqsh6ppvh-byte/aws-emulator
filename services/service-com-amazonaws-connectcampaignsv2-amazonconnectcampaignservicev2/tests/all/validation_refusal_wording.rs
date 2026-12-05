// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS a request it refused for failing the rules its model
//! declares, end to end over the wire.
//!
//! Every case drives real HTTP through the router the production entrypoint serves, so
//! each assertion exercises the restJson1 wire protocol, the modelled constraints and
//! the handlers together. Three rules, each held over a table of members and
//! operations rather than over the one request that showed it:
//!
//! * a `@pattern` is stated as the expression BODY — the `^`/`$` the model anchors it
//!   with are not part of what the refusal reports;
//! * the Amazon Connect instance id is never echoed: the member that carries one is
//!   named, its value is not;
//! * a violation of a constraint on an ELEMENT of a list of scalars is reported
//!   against the LIST member, with the list rendered in brackets and the element
//!   shape's whole constraint set stated as one composite requirement — whether the
//!   boundary walk weighed the element or a handler did, since the position an element
//!   is reported at is not part of the sentence either way;
//! * a parameter a request MUST name for the request it carries, and does not, is
//!   refused with the service's missing-parameter sentence — fixed text around the NAME
//!   of that parameter and nothing else, so neither the resource the call addresses nor
//!   the value that made the parameter required is echoed back.
//!
//! and one operation's refusal body is double-encoded: EVERY validation failure of
//! `PutOutboundRequestBatch` carries the clause nested in a `{ "message": … }` JSON
//! document — whichever member of that operation's input the clause names — while no
//! other operation's does, its sibling `PutProfileOutboundRequestBatch` and the other
//! calls on the same `/v2/campaigns/{id}` path family included.
//!
//! Every row is HTTP 400 `ValidationException`, and every expected message is spelled
//! out here rather than taken from the crate, so the assertions pin the wording and
//! not merely the fact that every refusal goes through one renderer.

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state::{
    campaign_arn, missing_required_parameter_message, CAMPAIGN_ID_MAX_LENGTH,
    CAMPAIGN_ID_MIN_LENGTH, TAG_KEY_MAX_LENGTH, TAG_KEY_MIN_LENGTH,
};

use super::common::{
    call, create_campaign, error_code, error_message, onboard_instance, onboarding_succeeded,
    router, untag_path, Harness,
};

/// The region every case here signs for: nothing in these rules is region-dependent.
const REGION: &str = "us-east-1";

/// `InstanceId`'s modelled `@pattern` body, without the anchors the model writes
/// around it — `^[-_.a-zA-Z0-9]+$` (source: `smithy_query(query="shape",
/// shape="InstanceId")`).
const INSTANCE_ID_PATTERN_BODY: &str = "[-_.a-zA-Z0-9]+";

/// `CampaignId`'s modelled `@pattern` body, from `^[-:/a-zA-Z0-9]+$`.
const CAMPAIGN_ID_PATTERN_BODY: &str = "[-:/a-zA-Z0-9]+";

/// `ClientToken`'s modelled `@pattern` body, from `^[a-zA-Z0-9_\-.]*$`.
const CLIENT_TOKEN_PATTERN_BODY: &str = r"[a-zA-Z0-9_\-.]*";

/// `Iso8601Duration`'s modelled `@pattern` body — the shape
/// `Schedule$refreshFrequency` targets.
const DURATION_PATTERN_BODY: &str =
    r"P(?:([-+]?[0-9]+)D)?(T(?:([-+]?[0-9]+)H)?(?:([-+]?[0-9]+)M)?(?:([-+]?[0-9]+)(?:[.,]([0-9]{0,9}))?S)?)?";

/// The instant an outbound request in these cases expires at — far enough ahead that
/// no row is about expiry.
const FAR_FUTURE: &str = "2099-01-01T00:00:00Z";

/// A telephony channel-subtype config, whose `outboundMode` and
/// `defaultOutboundConfig` the model both require.
fn telephony_config() -> Value {
    json!({"telephony": {
        "outboundMode": {"agentless": {}},
        "defaultOutboundConfig": {"connectContactFlowId": "flow-0001"},
    }})
}

/// The whole envelope one clause arrives in.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause a member at `path` holding `value` is refused with for failing
/// `requirement`.
fn clause(value: &str, path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{path}' failed to satisfy constraint: {requirement}")
}

/// The requirement a `@pattern` violation states: the expression body.
fn pattern_requirement(body: &str) -> String {
    format!("Member must satisfy regular expression pattern: {body}")
}

/// A pattern refusal states the expression BODY, over a TABLE spanning the members
/// whose `@pattern` a request can violate: a body member, a member inside a list
/// element, a member behind an optional structure and a `@httpLabel`.
///
/// The row's own pattern is asserted to be reported unanchored, and the anchored
/// spelling the model writes is asserted ABSENT — so a refusal cannot pass by
/// carrying both.
#[tokio::test]
async fn a_pattern_refusal_states_the_expression_body() {
    let router = router();
    let instance = "pattern-refusal-instance";
    let campaign = create_campaign(&router, REGION, instance, "pattern-refusal", None).await;

    // (case, method, path, body, the pattern body the refusal must state)
    let rows: Vec<(&str, &str, String, Value, &str)> = vec![
        (
            "CreateCampaign's connectInstanceId",
            "PUT",
            "/v2/campaigns".to_string(),
            json!({
                "name": "pattern-row",
                "connectInstanceId": "not a valid instance id!",
                "channelSubtypeConfig": telephony_config(),
            }),
            INSTANCE_ID_PATTERN_BODY,
        ),
        (
            "ListCampaigns' instance filter value",
            "POST",
            "/v2/campaigns-summary".to_string(),
            json!({"filters": {"instanceIdFilter": {
                "value": "not a valid instance id!",
                "operator": "Eq",
            }}}),
            INSTANCE_ID_PATTERN_BODY,
        ),
        (
            "GetCampaignStateBatch's campaign ids",
            "POST",
            "/v2/campaigns-state".to_string(),
            json!({"campaignIds": ["not a valid id!"]}),
            CAMPAIGN_ID_PATTERN_BODY,
        ),
        (
            "PutOutboundRequestBatch's client token",
            "PUT",
            format!("/v2/campaigns/{campaign}/outbound-requests"),
            json!({"outboundRequests": [{
                "clientToken": "bad token! not allowed",
                "expirationTime": FAR_FUTURE,
                "channelSubtypeParameters": {"telephony": {
                    "destinationPhoneNumber": "+15555550100",
                    "attributes": {},
                }},
            }]}),
            CLIENT_TOKEN_PATTERN_BODY,
        ),
        (
            "UpdateCampaignSchedule's refresh frequency",
            "POST",
            format!("/v2/campaigns/{campaign}/schedule"),
            json!({"schedule": {
                "startTime": "2099-01-01T00:00:00Z",
                "endTime": "2099-01-02T00:00:00Z",
                "refreshFrequency": "every day",
            }}),
            DURATION_PATTERN_BODY,
        ),
        (
            "DescribeCampaign's id path label",
            "GET",
            "/v2/campaigns/not!an!id".to_string(),
            Value::Null,
            CAMPAIGN_ID_PATTERN_BODY,
        ),
    ];

    for (case, method, path, body, pattern_body) in rows {
        let (status, response) = call(&router, REGION, method, &path, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {response}"
        );
        assert!(
            error_code(&response).ends_with("ValidationException"),
            "case {case:?}: expected ValidationException, got {}",
            error_code(&response)
        );
        let message = error_message(&response);
        assert!(
            message.contains(&pattern_requirement(pattern_body)),
            "case {case:?}: expected the unanchored pattern {pattern_body:?}, got {message:?}"
        );
        assert!(
            !message.contains(&format!("^{pattern_body}$")),
            "case {case:?}: expected no anchored pattern in the refusal, got {message:?}"
        );
    }
}

/// The Connect instance id is never echoed: the member is named, the value the caller
/// sent is not — over every member of this service's inputs that carries one.
#[tokio::test]
async fn a_connect_instance_id_is_named_but_not_echoed() {
    let router = router();

    // A value outside `InstanceId`'s pattern that no URI path can carry a space in, so
    // the same value serves a body member and a path label alike.
    let bad = "not!valid";

    // (case, method, path, body, the member path the refusal names)
    let rows: Vec<(&str, &str, String, Value, &str)> = vec![
        (
            "CreateCampaign's connectInstanceId",
            "PUT",
            "/v2/campaigns".to_string(),
            json!({
                "name": "elided-row",
                "connectInstanceId": bad,
                "channelSubtypeConfig": telephony_config(),
            }),
            "connectInstanceId",
        ),
        (
            "ListCampaigns' instance filter value",
            "POST",
            "/v2/campaigns-summary".to_string(),
            json!({"filters": {"instanceIdFilter": {"value": bad, "operator": "Eq"}}}),
            "filters.instanceIdFilter.value",
        ),
        (
            "StartInstanceOnboardingJob's path label",
            "PUT",
            format!("/v2/connect-instance/{bad}/onboarding"),
            json!({"encryptionConfig": {"enabled": false}}),
            "connectInstanceId",
        ),
        (
            "GetConnectInstanceConfig's path label",
            "GET",
            format!("/v2/connect-instance/{bad}/config"),
            Value::Null,
            "connectInstanceId",
        ),
    ];

    for (case, method, path, body, member) in rows {
        let (status, response) = call(&router, REGION, method, &path, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {response}"
        );
        let message = error_message(&response);
        let expected = one_error(&format!(
            "Value at '{member}' failed to satisfy constraint: {}",
            pattern_requirement(INSTANCE_ID_PATTERN_BODY)
        ));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains(bad),
            "case {case:?}: the instance id must not be echoed, got {message:?}"
        );
    }
}

/// A constraint on the ELEMENTS of a list of scalars is reported against the LIST
/// member: the whole list in brackets, and the element shape's constraints as one
/// composite set — whichever of them the value failed.
///
/// The rows differ along what the rule generalises over: which constraint the element
/// failed (the pattern, each published length bound), how many elements failed, and
/// where in the list they sit.
#[tokio::test]
async fn a_scalar_lists_elements_are_reported_against_the_list() {
    let router = router();

    // The element shape's whole constraint set, as the composite requirement states
    // it: `CampaignId` is @length 1..256 with the pattern above.
    let composite = format!(
        "Member must satisfy constraint: [Member must have length less than or equal to \
         {CAMPAIGN_ID_MAX_LENGTH}, Member must have length greater than or equal to \
         {CAMPAIGN_ID_MIN_LENGTH}, {}]",
        pattern_requirement(CAMPAIGN_ID_PATTERN_BODY)
    );

    let too_long = "c".repeat((CAMPAIGN_ID_MAX_LENGTH + 1) as usize);
    // A value past the ceiling a refusal echoes arrives as a prefix of that many bytes
    // followed by its own length, which is how every refusal in this emulator shows an
    // over-long value (`MAX_ECHOED_VALUE` in `aws_smithy_schema_server::constraints`).
    const MAX_ECHOED_VALUE: usize = 256;
    let too_long_echoed = format!(
        "{}... [{} bytes]",
        &too_long[..MAX_ECHOED_VALUE],
        too_long.len()
    );
    // (case, the ids the request sends, the list as the refusal renders it)
    let rows: Vec<(&str, Vec<String>, String)> = vec![
        (
            "one id outside the pattern",
            vec!["not a valid id!".to_string()],
            "not a valid id!".to_string(),
        ),
        (
            "two ids outside the pattern",
            vec!["bad one!".to_string(), "bad two!".to_string()],
            "bad one!, bad two!".to_string(),
        ),
        (
            "an id past the length maximum",
            vec![too_long.clone()],
            too_long_echoed,
        ),
        (
            "an id below the length minimum",
            vec![String::new()],
            String::new(),
        ),
        (
            "a bad id after a good one",
            vec!["000000000000".to_string(), "still bad!".to_string()],
            "still bad!".to_string(),
        ),
    ];

    for (case, ids, rendered) in rows {
        let (status, response) = call(
            &router,
            REGION,
            "POST",
            "/v2/campaigns-state",
            &json!({"campaignIds": ids}),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {response}"
        );
        let message = error_message(&response);
        let expected = one_error(&clause(&format!("[{rendered}]"), "campaignIds", &composite));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        assert!(
            !message.contains("campaignIds.1.member"),
            "case {case:?}: the refusal names the list member, not the element, got {message:?}"
        );
    }
}

/// `TagKey`'s modelled `@pattern` body, from `^(?!aws:)[a-zA-Z+-=._:/]+$` — the shape
/// every element of `UntagResource$tagKeys` targets (`smithy_query(query="shape",
/// shape="TagKey")`), whose leading lookahead excludes the reserved `aws:` namespace.
const TAG_KEY_PATTERN_BODY: &str = "(?!aws:)[a-zA-Z+-=._:/]+";

/// The same rule as [`a_scalar_lists_elements_are_reported_against_the_list`], for a list
/// whose elements a HANDLER weighed: the clause is stated against the LIST member, quoting
/// the offending elements in REQUEST order and nesting the element shape's whole
/// constraint set — the 1-based position each element was reported at is not part of the
/// sentence.
///
/// `tagKeys` is the one list of this service whose elements both layers weigh. A `@length`
/// failure is caught by the boundary walk, while `TagKey`'s `@pattern` opens with a
/// negative lookahead the pattern engine cannot compile — so a key the pattern excludes
/// reaches the handler, which weighs it itself. Both end up at the one renderer, so the
/// rows below span both layers and every one of them is asserted to read the same way.
///
/// The rows differ along which constraint the element failed (the pattern, each published
/// length bound and one past it, and a value past the ceiling a refusal echoes), how many
/// elements failed, where in the list they sit and the order they arrive in.
#[tokio::test]
async fn a_handler_weighed_scalar_lists_elements_are_reported_against_the_list() {
    let router = router();
    let instance = "handler-weighed-list-instance";
    let campaign = create_campaign(&router, REGION, instance, "handler-weighed-list", None).await;
    let arn = campaign_arn(REGION, &campaign);

    // The element shape's whole constraint set, as the composite requirement states it:
    // `TagKey` is @length 1..128 with the pattern above.
    let composite = format!(
        "Member must satisfy constraint: [Member must have length less than or equal to \
         {TAG_KEY_MAX_LENGTH}, Member must have length greater than or equal to \
         {TAG_KEY_MIN_LENGTH}, {}]",
        pattern_requirement(TAG_KEY_PATTERN_BODY)
    );

    // Keys AT each published length bound, which the clause must not name, and one past
    // the maximum, which it must.
    let shortest = "a".repeat(TAG_KEY_MIN_LENGTH);
    let longest = "b".repeat(TAG_KEY_MAX_LENGTH);
    let too_long = "c".repeat(TAG_KEY_MAX_LENGTH + 1);
    // A value past the ceiling a refusal echoes arrives as a prefix of that many bytes
    // followed by its own length, which is how every refusal in this emulator shows an
    // over-long value (`MAX_ECHOED_VALUE` in `aws_smithy_schema_server::constraints`).
    const MAX_ECHOED_VALUE: usize = 256;
    let past_the_echo_ceiling = "d".repeat(MAX_ECHOED_VALUE + 44);
    let echoed_as = format!(
        "{}... [{} bytes]",
        &past_the_echo_ceiling[..MAX_ECHOED_VALUE],
        past_the_echo_ceiling.len()
    );

    // (case, the keys the request names, the list as the refusal renders it)
    let rows: Vec<(&str, Vec<String>, String)> = vec![
        (
            "the reserved namespace the pattern excludes",
            vec!["aws:reserved".to_string()],
            "aws:reserved".to_string(),
        ),
        (
            "a key outside the character class, after an admissible one",
            vec!["Environment".to_string(), "has space".to_string()],
            "has space".to_string(),
        ),
        (
            "two keys outside the pattern, in the order they arrived",
            vec!["zed!".to_string(), "alpha!".to_string()],
            "zed!, alpha!".to_string(),
        ),
        (
            "a key past the length maximum, beside one at each bound",
            vec![shortest, longest, too_long.clone()],
            too_long,
        ),
        (
            "a key below the length minimum",
            vec![String::new()],
            String::new(),
        ),
        (
            "a key past the ceiling a refusal echoes",
            vec![past_the_echo_ceiling],
            echoed_as,
        ),
    ];

    for (case, keys, rendered) in rows {
        let (status, response) =
            call(&router, REGION, "DELETE", &untag_path(&arn, &keys), &Value::Null).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {response}"
        );
        assert!(
            error_code(&response).ends_with("ValidationException"),
            "case {case:?}: expected ValidationException, got {} {response}",
            error_code(&response)
        );
        let message = error_message(&response);
        let expected = one_error(&clause(&format!("[{rendered}]"), "tagKeys", &composite));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        for position in 1..=keys.len() {
            assert!(
                !message.contains(&format!("tagKeys.{position}.member")),
                "case {case:?}: the refusal names the list member, not the element at \
                 position {position}, got {message:?}"
            );
        }
    }
}

/// `PutOutboundRequestBatch`'s refusal body is double-encoded: the clause arrives
/// nested in a `{ "message": … }` JSON document. Its sibling batch operation's does
/// not, so the envelope belongs to that one operation and not to every batch.
///
/// The rows here differ along which element of the batch failed; that the envelope is not
/// an artefact of the member the clause names is
/// [`every_refusal_of_the_double_encoded_operation_is_stated_in_the_document`]'s rows.
#[tokio::test]
async fn the_outbound_batch_states_its_refusal_in_a_json_document() {
    let router = router();
    let instance = "double-encoded-instance";
    let campaign = create_campaign(&router, REGION, instance, "double-encoded", None).await;

    let telephony_parameters =
        json!({"telephony": {"destinationPhoneNumber": "+15555550100", "attributes": {}}});
    // (case, the request the batch sends, the clause the document must carry)
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a client token outside its pattern",
            json!({"outboundRequests": [{
                "clientToken": "bad token! not allowed",
                "expirationTime": FAR_FUTURE,
                "channelSubtypeParameters": telephony_parameters,
            }]}),
            clause(
                "bad token! not allowed",
                "outboundRequests.1.member.clientToken",
                &pattern_requirement(CLIENT_TOKEN_PATTERN_BODY),
            ),
        ),
        (
            "a second request's client token",
            json!({"outboundRequests": [
                {
                    "clientToken": "well-formed-token",
                    "expirationTime": FAR_FUTURE,
                    "channelSubtypeParameters": telephony_parameters,
                },
                {
                    "clientToken": "also bad!",
                    "expirationTime": FAR_FUTURE,
                    "channelSubtypeParameters": telephony_parameters,
                },
            ]}),
            clause(
                "also bad!",
                "outboundRequests.2.member.clientToken",
                &pattern_requirement(CLIENT_TOKEN_PATTERN_BODY),
            ),
        ),
    ];

    for (case, body, inner) in rows {
        let (status, response) = call(
            &router,
            REGION,
            "PUT",
            &format!("/v2/campaigns/{campaign}/outbound-requests"),
            &body,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {response}"
        );
        assert!(
            error_code(&response).ends_with("ValidationException"),
            "case {case:?}: expected ValidationException, got {}",
            error_code(&response)
        );
        let message = error_message(&response);
        let expected = format!("{{ \"message\": \"{}\" }}", one_error(&inner));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // The sibling batch is not double-encoded: its clause arrives bare.
    let (status, response) = call(
        &router,
        REGION,
        "PUT",
        &format!("/v2/campaigns/{campaign}/profile-outbound-requests"),
        &json!({"profileOutboundRequests": [{
            "clientToken": "bad token! not allowed",
            // `ProfileId`'s own `@pattern` is 32 hex characters, so this row's only
            // offending member is the token.
            "profileId": "0123456789abcdef0123456789abcdef",
            "expirationTime": FAR_FUTURE,
        }]}),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"the profile batch's client token\": expected HTTP 400, got {status} {response}"
    );
    let message = error_message(&response);
    assert!(
        message.starts_with("1 validation error detected:"),
        "case \"the profile batch's client token\": expected a bare clause, got {message:?}"
    );
}

/// A well-formed one-request batch: every member of `OutboundRequest` inside its own
/// shape, so the only thing a row below refuses is the member that row varies.
fn well_formed_batch() -> Value {
    json!({"outboundRequests": [{
        "clientToken": "well-formed-token",
        "expirationTime": FAR_FUTURE,
        "channelSubtypeParameters": {"telephony": {
            "destinationPhoneNumber": "+15555550100",
            "attributes": {},
        }},
    }]})
}

/// The same for the sibling batch: `ProfileOutboundRequest`'s own required members, its
/// `profileId` within that member's `^[a-f0-9]{32}$`.
fn well_formed_profile_batch() -> Value {
    json!({"profileOutboundRequests": [{
        "clientToken": "well-formed-token",
        "profileId": "0123456789abcdef0123456789abcdef",
        "expirationTime": FAR_FUTURE,
    }]})
}

/// A batch whose one request's `clientToken` is outside `ClientToken`'s `@pattern`, with
/// every other member inside its own shape.
fn batch_with_a_bad_token() -> Value {
    json!({"outboundRequests": [{
        "clientToken": BAD_CLIENT_TOKEN,
        "expirationTime": FAR_FUTURE,
        "channelSubtypeParameters": {"telephony": {
            "destinationPhoneNumber": "+15555550100",
            "attributes": {},
        }},
    }]})
}

/// The same for the sibling batch.
fn profile_batch_with_a_bad_token() -> Value {
    json!({"profileOutboundRequests": [{
        "clientToken": BAD_CLIENT_TOKEN,
        "profileId": "0123456789abcdef0123456789abcdef",
        "expirationTime": FAR_FUTURE,
    }]})
}

/// A client token outside `ClientToken`'s `@pattern`, shared by the rows that refuse one.
const BAD_CLIENT_TOKEN: &str = "bad token! not allowed";

/// A campaign id inside `CampaignId`'s whole shape that no campaign answers to: every row
/// below is refused by the layer that WEIGHS a request, before any campaign is resolved,
/// so no row needs a stored one.
const WELL_FORMED_ID: &str = "000000000000";

/// A campaign id outside `CampaignId`'s `@pattern`, carrying no `/` so it travels as one
/// path label.
const BAD_ID: &str = "not!an!id";

/// EVERY validation failure of the one operation whose refusal body is double-encoded
/// arrives nested in a `{ "message": … }` JSON document, and no other operation's does.
///
/// The rows differ along what the rule generalises over: WHICH MEMBER of the input the
/// clause names (the `id` path label resolved from the URI, and a member inside the list
/// the body carries), which constraint of that member failed (its `@pattern`, its
/// `@length` maximum), whether the refusal echoes the rejected value or withholds it, and
/// — for the control rows — which operation was addressed, across the sibling batch on
/// the same path family and two other calls that take the same `id` label.
#[tokio::test]
async fn every_refusal_of_the_double_encoded_operation_is_stated_in_the_document() {
    let router = router();

    // An id one character past `CampaignId`'s `@length` maximum, whose value a refusal
    // states not at all: it is past the ceiling a clause echoes, so the clause names the
    // member and the requirement alone.
    let too_long_id = "a".repeat((CAMPAIGN_ID_MAX_LENGTH + 1) as usize);
    let bad_id_clause = clause(
        BAD_ID,
        "id",
        &pattern_requirement(CAMPAIGN_ID_PATTERN_BODY),
    );
    let too_long_id_clause = format!(
        "Value at 'id' failed to satisfy constraint: Member must have length less than or \
         equal to {CAMPAIGN_ID_MAX_LENGTH}"
    );
    let token_clause = |member: &str| {
        clause(
            BAD_CLIENT_TOKEN,
            &format!("{member}.1.member.clientToken"),
            &pattern_requirement(CLIENT_TOKEN_PATTERN_BODY),
        )
    };

    // (case, method, path, body, the clause the refusal states, whether the body the
    // clause travels in is the JSON document)
    let rows: Vec<(&str, &str, String, Value, String, bool)> = vec![
        (
            "the batch's id path label outside the pattern",
            "PUT",
            format!("/v2/campaigns/{BAD_ID}/outbound-requests"),
            well_formed_batch(),
            bad_id_clause.clone(),
            true,
        ),
        (
            "the batch's id past the length maximum",
            "PUT",
            format!("/v2/campaigns/{too_long_id}/outbound-requests"),
            well_formed_batch(),
            too_long_id_clause.clone(),
            true,
        ),
        (
            "the batch's client token",
            "PUT",
            format!("/v2/campaigns/{WELL_FORMED_ID}/outbound-requests"),
            batch_with_a_bad_token(),
            token_clause("outboundRequests"),
            true,
        ),
        (
            "the profile batch's id path label outside the pattern",
            "PUT",
            format!("/v2/campaigns/{BAD_ID}/profile-outbound-requests"),
            well_formed_profile_batch(),
            bad_id_clause.clone(),
            false,
        ),
        (
            "the profile batch's id past the length maximum",
            "PUT",
            format!("/v2/campaigns/{too_long_id}/profile-outbound-requests"),
            well_formed_profile_batch(),
            too_long_id_clause,
            false,
        ),
        (
            "the profile batch's client token",
            "PUT",
            format!("/v2/campaigns/{WELL_FORMED_ID}/profile-outbound-requests"),
            profile_batch_with_a_bad_token(),
            token_clause("profileOutboundRequests"),
            false,
        ),
        (
            "a campaign read's id path label",
            "GET",
            format!("/v2/campaigns/{BAD_ID}"),
            Value::Null,
            bad_id_clause.clone(),
            false,
        ),
        (
            "a campaign rename's id path label",
            "POST",
            format!("/v2/campaigns/{BAD_ID}/name"),
            json!({"name": "renamed"}),
            bad_id_clause,
            false,
        ),
    ];

    for (case, method, path, body, clause, double_encoded) in rows {
        let (status, response) = call(&router, REGION, method, &path, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {response}"
        );
        assert!(
            error_code(&response).ends_with("ValidationException"),
            "case {case:?}: expected ValidationException, got {}",
            error_code(&response)
        );
        let envelope = one_error(&clause);
        // The document, spelled out here rather than taken from the crate: the envelope
        // nested in a one-member JSON document, with the padding the recorded refusal of
        // that operation shows around it.
        let expected = if double_encoded {
            format!("{{ \"message\": \"{envelope}\" }}")
        } else {
            envelope
        };
        let message = error_message(&response);
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// The positive control: a request every one of those constraints admits is SERVED, so
/// the refusals above are the values and not the operations being broken.
#[tokio::test]
async fn a_request_inside_every_constraint_is_served() {
    let router = router();
    let instance = "served-validation-instance";
    onboard_instance(&router, REGION, instance).await;
    let campaign = create_campaign(&router, REGION, instance, "served-validation", None).await;

    // (case, method, path, body)
    let served: Vec<(&str, &str, String, Value)> = vec![
        (
            "ListCampaigns filtered by the onboarded instance",
            "POST",
            "/v2/campaigns-summary".to_string(),
            json!({"filters": {"instanceIdFilter": {"value": instance, "operator": "Eq"}}}),
        ),
        (
            "GetCampaignStateBatch for the stored campaign",
            "POST",
            "/v2/campaigns-state".to_string(),
            json!({"campaignIds": [campaign.clone()]}),
        ),
        (
            "UpdateCampaignSchedule with an ISO 8601 refresh frequency",
            "POST",
            format!("/v2/campaigns/{campaign}/schedule"),
            json!({"schedule": {
                "startTime": "2099-01-01T00:00:00Z",
                "endTime": "2099-01-02T00:00:00Z",
                "refreshFrequency": "PT1H",
            }}),
        ),
    ];

    for (case, method, path, body) in served {
        let (status, response) = call(&router, REGION, method, &path, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {response}"
        );
    }
}

/// The sentence a request that leaves out a parameter it must name is refused with,
/// written out HERE rather than read back out of the implementation, so these cases pin
/// the wording and not merely the fact that every such refusal goes through one helper.
/// `{parameter}` is where the name of the absent parameter goes — the only part of the
/// sentence that varies.
const MISSING_PARAMETER_WORDING: &str = "Missing required parameter {parameter}.";

/// The parameter an onboarding start leaves out when its encryption is `enabled` and it
/// names no key: `EncryptionConfig$keyArn`, as this service's API spells a parameter
/// name. The requirement itself is stated by `EncryptionConfig`'s own documentation —
/// "If enabled, a KMS key id needs to be provided" (`smithy_query(query="shape",
/// shape="EncryptionConfig")`) — which the shape cannot express.
const KEY_ARN_PARAMETER: &str = "KeyArn";

/// [`MISSING_PARAMETER_WORDING`] naming `parameter`.
fn missing_parameter(parameter: &str) -> String {
    MISSING_PARAMETER_WORDING.replace("{parameter}", parameter)
}

/// `StartInstanceOnboardingJob` for `instance` with `encryption_config` exactly as
/// given, on an instance the account's Connect registry holds — so a refusal is the
/// config and not the instance lookup.
async fn start_onboarding(
    harness: &Harness,
    instance: &str,
    encryption_config: &Value,
) -> (u16, Value) {
    harness.register_connect_instance(REGION, instance);
    call(
        harness,
        REGION,
        "PUT",
        &format!("/v2/connect-instance/{instance}/onboarding"),
        &json!({"encryptionConfig": encryption_config}),
    )
    .await
}

/// The `encryptionConfig` values that enable encryption without naming a key: the member
/// absent, the member absent with the one supported `encryptionType` named, and the
/// member present but empty.
fn configs_without_a_key() -> Vec<(&'static str, Value)> {
    vec![
        ("no key at all", json!({"enabled": true})),
        (
            "no key, the supported type named",
            json!({"enabled": true, "encryptionType": "KMS"}),
        ),
        ("an empty key", json!({"enabled": true, "keyArn": ""})),
    ]
}

/// Instance ids spanning what `InstanceId` admits (len 1..256, pattern
/// `^[-_.a-zA-Z0-9]+$`, from `smithy_query(query="operation",
/// operation="StartInstanceOnboardingJob")`): the shortest id, the uuid form a Connect
/// instance id takes, every punctuation character the pattern admits, and the longest id
/// the length bound allows.
fn onboarding_instance_ids() -> Vec<(&'static str, String)> {
    vec![
        ("one character (length minimum)", "a".to_string()),
        (
            "uuid form",
            "2f1c7a04-5d93-4e18-9b26-7c05a3e41f88".to_string(),
        ),
        ("every admitted punctuation", "A-z_0.9".to_string()),
        ("256 characters (length maximum)", "k".repeat(256)),
    ]
}

/// A request that leaves out a parameter its own content makes required is refused with
/// the missing-parameter sentence naming ONLY that parameter.
///
/// The rows differ along what the rule generalises over: HOW the key is missing (absent,
/// absent beside the supported encryption type, present but empty) and the form of the
/// instance the call addresses (both length bounds, the punctuation the pattern admits,
/// the uuid form) — so the sentence is pinned as a template with one variable part and
/// not as one request's text.
#[tokio::test]
async fn an_absent_parameter_is_refused_with_the_missing_parameter_sentence() {
    let expected = missing_parameter(KEY_ARN_PARAMETER);
    for (config_case, config) in configs_without_a_key() {
        for (id_case, instance) in onboarding_instance_ids() {
            let case = format!("{config_case} / {id_case}");
            let router = router();
            let (status, response) = start_onboarding(&router, &instance, &config).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} {response}"
            );
            assert!(
                error_code(&response).ends_with("ValidationException"),
                "case {case:?}: expected ValidationException, got {}",
                error_code(&response)
            );
            let message = error_message(&response);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
            // The equality above is already the whole sentence, so nothing the request
            // carried reached it; stated again for the ids long enough that a fragment of
            // one could not be ordinary prose.
            if instance.len() >= 8 {
                assert!(
                    !message.contains(instance.as_str()),
                    "case {case:?}: the sentence names no value from the request, \
                     got {message:?}"
                );
            }
        }
    }
}

/// The crate's one wording for this class, over parameter names from this service's own
/// model as its API spells them — including names no request in this suite reaches, so
/// the sentence is pinned as a template rather than as one refusal's text.
#[test]
fn the_missing_parameter_sentence_is_fixed_around_the_parameter_name() {
    for (case, parameter) in [
        ("the onboarding key", KEY_ARN_PARAMETER),
        ("the instance id", "ConnectInstanceId"),
        ("the encryption type", "EncryptionType"),
        ("a campaign's name", "Name"),
    ] {
        let expected = missing_parameter(parameter);
        assert_eq!(
            missing_required_parameter_message(parameter),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            missing_required_parameter_message(parameter)
        );
    }
}

/// The refusal writes nothing: the instance it addressed has no onboarding record and no
/// Campaigns configuration afterwards, and onboarding it on the service's own key still
/// works — so the refusal is a refusal and not a half-finished start.
#[tokio::test]
async fn a_refused_start_leaves_the_instance_untouched_and_still_onboardable() {
    for (case, config) in configs_without_a_key() {
        let router = router();
        let instance = "missing-key-arn-instance";
        let (status, response) = start_onboarding(&router, instance, &config).await;
        assert_eq!(
            (status, error_message(&response)),
            (400, missing_parameter(KEY_ARN_PARAMETER).as_str()),
            "case {case:?}: expected the missing-parameter refusal, got {status} {response}"
        );

        // Nothing was written, so the two readers of that record report the instance as
        // having none: the job's own reader and the configuration's.
        for (reader, path) in [
            ("GetInstanceOnboardingJobStatus", "onboarding"),
            ("GetConnectInstanceConfig", "config"),
        ] {
            let (status, body) = call(
                &router,
                REGION,
                "GET",
                &format!("/v2/connect-instance/{instance}/{path}"),
                &Value::Null,
            )
            .await;
            assert_eq!(
                status, 404,
                "case {case:?} / {reader}: a refused start stores nothing, so the read is \
                 a 404, got {status} {body}"
            );
            assert!(
                error_code(&body).ends_with("ResourceNotFoundException"),
                "case {case:?} / {reader}: expected ResourceNotFoundException, got {}",
                error_code(&body)
            );
        }

        // And the instance is still onboardable on the service's own key, which the
        // helper waits for by POLLING the reported status until the job has settled.
        onboard_instance(&router, REGION, instance).await;
        assert!(
            onboarding_succeeded(&router, REGION, instance).await,
            "case {case:?}: expected the service-owned-encryption onboarding to settle \
             SUCCEEDED after the refusal"
        );
    }
}
