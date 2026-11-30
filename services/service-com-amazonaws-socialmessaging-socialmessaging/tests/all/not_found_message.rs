// SPDX-License-Identifier: CC0-1.0

//! What this service's `ResourceNotFoundException` SAYS.
//!
//! Each not-found PATH states its own constant: the text does not vary with what was
//! looked up, so a client matching on it does not depend on what it asked for and the
//! lookup key never reaches an error the service keeps opaque, while two paths that word
//! the same miss differently stay distinguishable. The rows below span the not-found paths
//! the service has — a read, a delete, a dataset create, a conversion event, a send — and,
//! for each, several ids that name no resource, including the ARN form and ids of different
//! lengths: each path answers its own constant every time.
//!
//! A reference that carries no identifier at all is the other side of that rule: nothing is
//! looked up for it, so a SEND refuses it as a parameter it cannot be made with. That is
//! [`a_send_refuses_a_parameter_it_cannot_be_made_with`]'s own case below.

use aws_smithy_types::base64;
use serde_json::json;
use service_com_amazonaws_socialmessaging_socialmessaging::state::{
    LINKED_ACCOUNT_ID_PREFIX, PHONE_NUMBER_ID_PREFIX,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    call, emulator, link, query_escape, Answer, ACCOUNT_ID, INVALID_PARAMETERS_ERROR_TYPE,
};

/// The message the account READ answers an id that names no linked account with
/// (`RESOURCE_NOT_FOUND_MESSAGE` in `src/state.rs`).
const NOT_FOUND: &str = "Requested resource not found.";

/// The message the `id`-scoped lookups answer their own not-found with
/// (`ID_NOT_FOUND_FOR_ACCOUNT_MESSAGE` in `src/state.rs`): a constant too, and the one
/// those paths — the dataset create and the conversion event — were recorded stating.
const DATASET_NOT_FOUND: &str = "Id not found for account.";

/// The message the DISASSOCIATION answers an id that names no linked account with
/// (`DISASSOCIATION_NOT_FOUND_MESSAGE` in `src/state.rs`): a constant too, and the one
/// that path was recorded stating — different text from the read's and the dataset's,
/// which is how a caller tells which lookup failed.
const DISASSOCIATION_NOT_FOUND: &str = "Resource requested for disassociation does not exist.";

/// The message the PHONE-NUMBER lookups answer an unregistered number with
/// (`ORIGINATION_PHONE_NUMBER_NOT_FOUND_MESSAGE` in `src/state.rs`): a constant too, and
/// the one that lookup was recorded stating.
const ORIGINATION_NOT_FOUND: &str = "Origination phone number id not found for account.";

#[tokio::test]
async fn every_not_found_states_the_services_constant_message() {
    let router = emulator();
    // One account exists, so a miss is a miss on the id and not on an empty store.
    let linked = link(
        &router,
        "waba-55555555555555555555555555555555",
        &["phone-number-id-aaaa"],
    )
    .await;
    assert!(
        linked.starts_with("waba-"),
        "setup: expected a linked account id, got {linked:?}"
    );

    // Ids that name no resource: the short form, the ARN form, the shortest id the
    // `1..115` bound allows, and the longest — the message does not vary with any of it.
    // The flag says whether the id REFERENCES an identifier behind its prefix at all: the
    // shortest the bound allows does not, so no lookup is made for it by an operation that
    // judges its references — the sends refuse it as a parameter instead, which
    // `a_send_refuses_a_parameter_it_cannot_be_made_with` asserts.
    let unknown_wabas = [
        (
            "the short form",
            "waba-00000000000000000000000000000000".to_string(),
            true,
        ),
        (
            "the ARN form",
            format!("arn:aws:social-messaging:us-east-1:{ACCOUNT_ID}:waba/0000000000000000"),
            true,
        ),
        (
            "the shortest the bound allows",
            "waba-".to_string(),
            false,
        ),
        (
            "the longest the bound allows",
            format!("waba-{}", "0".repeat(110)),
            true,
        ),
    ];
    let unknown_phones = [
        (
            "the short form",
            "phone-number-id-00000000000000000000000000000000".to_string(),
            true,
        ),
        (
            "the ARN form",
            format!(
                "arn:aws:social-messaging:us-east-1:{ACCOUNT_ID}:phone-number-id/0000000000000000"
            ),
            true,
        ),
        (
            "the shortest the bound allows",
            "phone-number-id-".to_string(),
            false,
        ),
    ];

    for (case, id, references_an_identifier) in &unknown_wabas {
        let mut paths = vec![
            (
                "GetLinkedWhatsAppBusinessAccount",
                "GET",
                format!("/v1/whatsapp/waba/details?id={}", query_escape(id)),
                None,
                NOT_FOUND,
            ),
            (
                "DisassociateWhatsAppBusinessAccount",
                "DELETE",
                format!("/v1/whatsapp/waba/disassociate?id={}", query_escape(id)),
                None,
                DISASSOCIATION_NOT_FOUND,
            ),
            (
                "CreateWhatsAppDataset",
                "POST",
                "/v1/whatsapp/waba/dataset".to_string(),
                Some(json!({ "id": id })),
                DATASET_NOT_FOUND,
            ),
        ];
        // The conversion event resolves the same id and answers the same constant for one
        // that names no account — once the reference names an identifier at all. One that
        // does not is that send's parameter refusal, not a miss.
        if *references_an_identifier {
            paths.push((
                "SendWhatsAppConversionEvent",
                "POST",
                "/v1/whatsapp/waba/dataset/events".to_string(),
                Some(json!({
                    "id": id,
                    "datasetId": "1234567890",
                    "eventData": base64::encode(r#"{"event_name":"Purchase"}"#),
                })),
                DATASET_NOT_FOUND,
            ));
        }
        for (operation, method, uri, body, expected) in paths {
            let answer = call(&router, method, &uri, body).await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (404, "ResourceNotFoundException"),
                "case {operation} {case} {id:?}: expected 404 ResourceNotFoundException, got {} {:?} {:?}",
                answer.status,
                answer.error_type,
                answer.body
            );
            let actual = answer.message();
            assert_eq!(
                actual, expected,
                "case {operation} {case} {id:?}: expected the message {expected:?}, got {actual:?}"
            );
        }
    }

    for (case, id, references_an_identifier) in &unknown_phones {
        let mut paths = vec![(
            "GetLinkedWhatsAppBusinessAccountPhoneNumber",
            "GET",
            format!("/v1/whatsapp/waba/phone/details?id={}", query_escape(id)),
            None,
            ORIGINATION_NOT_FOUND,
        )];
        // As above: the send resolves the same reference, and answers this constant for
        // one that names an identifier no number of this account carries.
        if *references_an_identifier {
            paths.push((
                "SendWhatsAppMessage",
                "POST",
                "/v1/whatsapp/send".to_string(),
                Some(json!({
                    "originationPhoneNumberId": id,
                    "message": base64::encode("hello"),
                    "metaApiVersion": "v20.0",
                })),
                ORIGINATION_NOT_FOUND,
            ));
        }
        for (operation, method, uri, body, expected) in paths {
            let answer = call(&router, method, &uri, body).await;
            assert_eq!(
                (answer.status, answer.error_type.as_str()),
                (404, "ResourceNotFoundException"),
                "case {operation} {case} {id:?}: expected 404 ResourceNotFoundException, got {} {:?} {:?}",
                answer.status,
                answer.error_type,
                answer.body
            );
            let actual = answer.message();
            assert_eq!(
                actual, expected,
                "case {operation} {case} {id:?}: expected the message {expected:?}, got {actual:?}"
            );
        }
    }
}

/// The message a send refuses an `id` carrying no business-account identifier with
/// (`INVALID_WABA_ID_MESSAGE` in `src/state.rs`): the constant that refusal was recorded
/// stating.
const INVALID_WABA_ID: &str = "Invalid Waba Id";

/// The message a send refuses an `originationPhoneNumberId` carrying no phone-number
/// identifier with (`INVALID_PHONE_NUMBER_REFERENCE_MESSAGE` in `src/state.rs`).
const INVALID_PHONE_NUMBER_REFERENCE: &str = "Invalid phone number ARN";

/// The message a send refuses a parameter it cannot be made with at all with
/// (`INVALID_SEND_PARAMETERS_MESSAGE` in `src/state.rs`).
const INVALID_SEND_PARAMETERS: &str = "Provided parameters are not valid";

/// A payload this service carries rather than interprets.
const PAYLOAD: &str = r#"{"event_name":"Purchase"}"#;

/// One conversion event for `id`'s `datasetId`.
async fn send_event(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "POST",
        "/v1/whatsapp/waba/dataset/events",
        Some(json!({
            "id": id,
            "datasetId": "1234567890",
            "eventData": base64::encode(PAYLOAD),
        })),
    )
    .await
}

/// One message send from `origination_phone_number_id` at `meta_api_version`.
async fn send_message(
    router: &MultiServiceRouter,
    origination_phone_number_id: &str,
    meta_api_version: &str,
) -> Answer {
    call(
        router,
        "POST",
        "/v1/whatsapp/send",
        Some(json!({
            "originationPhoneNumberId": origination_phone_number_id,
            "message": base64::encode(PAYLOAD),
            "metaApiVersion": meta_api_version,
        })),
    )
    .await
}

/// Assert one answer is the 400 `InvalidParametersException` carrying `expected`.
fn assert_parameter_refusal(case: &str, answer: &Answer, expected: &str) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (400, INVALID_PARAMETERS_ERROR_TYPE),
        "case {case}: expected 400 {INVALID_PARAMETERS_ERROR_TYPE:?}, got {} {:?} {:?}",
        answer.status,
        answer.error_type,
        answer.body
    );
    let actual = answer.message();
    assert_eq!(
        actual, expected,
        "case {case}: expected the message {expected:?}, got {actual:?}"
    );
}

/// RULE: a SEND judges the parameters it is made with BEFORE it resolves anything, and
/// refuses one it cannot be made with as the modelled 400 `InvalidParametersException`
/// stating that refusal's own constant: a resource reference carrying no identifier behind
/// its prefix references nothing to resolve, and a `metaApiVersion` outside the
/// `v{VersionNumber}` form the member documents names no Meta Graph API version to send
/// at. Only a reference that does carry an identifier is resolved, and a miss on it is the
/// not-found above.
///
/// The rows span the two sends, the ways a reference can carry no identifier (an empty
/// tail, and tails outside the `[0-9a-zA-Z]+` alphabet the members' ARN alternative spells
/// for the same identifier — `smithy_query(query="operation",
/// operation="SendWhatsAppMessage,SendWhatsAppConversionEvent")`), and the ways a version
/// string can fall outside the documented form (empty, no `v`, no number, a trailing
/// separator) beside the forms that satisfy it. The version refusal is also asserted for a
/// number that is registered and for one that is not, which is what pins it BEFORE the
/// lookup.
#[tokio::test]
async fn a_send_refuses_a_parameter_it_cannot_be_made_with() {
    let router = emulator();
    let linked = link(
        &router,
        "waba-66666666666666666666666666666666",
        &["phone-number-id-bbbb"],
    )
    .await;
    let account = call(
        &router,
        "GET",
        &format!("/v1/whatsapp/waba/details?id={}", query_escape(&linked)),
        None,
    )
    .await;
    let registered = account.string_at("/account/phoneNumbers/0/phoneNumberId");
    assert!(
        registered.starts_with(PHONE_NUMBER_ID_PREFIX),
        "setup: expected a registered phone number id, got {registered:?}"
    );
    // Well formed, and no number of this account: the reference resolves to nothing rather
    // than failing to reference anything.
    let unregistered = "phone-number-id-00000000000000000000000000000000";

    // References carrying no identifier behind the prefix the member's pattern requires.
    let without_an_identifier = [
        ("an empty identifier", ""),
        ("an identifier carrying a separator", "0123-4567"),
        ("an identifier carrying an underscore", "not_an_identifier"),
        ("an identifier carrying a dot", "01.23"),
    ];
    for (case, tail) in without_an_identifier {
        let id = format!("{LINKED_ACCOUNT_ID_PREFIX}{tail}");
        let answer = send_event(&router, &id).await;
        assert_parameter_refusal(
            &format!("conversion event {case} ({id:?})"),
            &answer,
            INVALID_WABA_ID,
        );

        let origination = format!("{PHONE_NUMBER_ID_PREFIX}{tail}");
        let answer = send_message(&router, &origination, "v20.0").await;
        assert_parameter_refusal(
            &format!("send {case} ({origination:?})"),
            &answer,
            INVALID_PHONE_NUMBER_REFERENCE,
        );
    }

    // `metaApiVersion`: "The API version for the request formatted as v{VersionNumber}"
    // (`smithy_query(query="doc", shape="SendWhatsAppMessageInput",
    // member="metaApiVersion")`).
    let outside_the_version_form = [
        ("empty", ""),
        ("no v", "20.0"),
        ("v and no number", "v"),
        ("v and a word", "vlatest"),
        ("a trailing separator", "v20."),
        ("a separator and no number", "v.0"),
    ];
    for (case, meta_api_version) in outside_the_version_form {
        for (number_case, origination) in [
            ("a registered number", registered.as_str()),
            ("a number of no account", unregistered),
        ] {
            let answer = send_message(&router, origination, meta_api_version).await;
            assert_parameter_refusal(
                &format!("send {case} ({meta_api_version:?}) from {number_case}"),
                &answer,
                INVALID_SEND_PARAMETERS,
            );
        }
    }

    // And the versions the documented form admits are sent at, from the number that is
    // registered — so what the rows above refuse is the parameter they named.
    for meta_api_version in ["v20.0", "v23", "v2.11.0"] {
        let answer = send_message(&router, &registered, meta_api_version).await;
        assert_eq!(
            answer.status, 200,
            "case send at {meta_api_version:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        assert!(
            !answer.string_at("/messageId").is_empty(),
            "case send at {meta_api_version:?}: expected a minted messageId, got {:?}",
            answer.body
        );
    }
}
