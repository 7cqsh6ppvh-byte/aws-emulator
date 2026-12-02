// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the Lex Models V2 locale deletion slice: `DeleteBotLocale`
//! and what it takes with the locale.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator
//! serves on its socket, so the restJson1 routing, the modelled constraints and the
//! error envelopes are exercised exactly as a client sees them. The harness and the
//! bot/locale/intent/slot setup are the earlier suites', reused rather than copied.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one case:
//!
//! * a delete removes the locale the triple names together with every resource defined
//!   in it — its intents, its slot types and the slots of those intents — so nothing of
//!   it is readable afterwards, and the call reports the triple it removed under the
//!   `Deleting` status;
//! * a delete touches only the locale it names: the same locale id of another bot, and
//!   another locale of the same bot, keep everything defined in them, and the id is free
//!   to be created again as a locale holding nothing but the fallback intent;
//! * a triple the store holds no locale under is refused with the error this operation's
//!   model declares, and removes nothing;
//! * and the same rule one level down, for the resources a locale is torn down through:
//!   each of `DeleteSlot`, `DeleteSlotType` and `DeleteIntent` removes the record its
//!   path names — with everything defined inside it — and answers its modelled success
//!   status, so from then on the resource is one this service does not hold: every read
//!   of it answers the modelled `ResourceNotFoundException` (HTTP 404, the shape named in
//!   `x-amzn-errortype`, the service's one fixed sentence for a resource it cannot find),
//!   the listing of its container no longer names it, and the name it held is free again.
//!   A delete refused instead — a slot type a slot of the locale still elicits values for
//!   — changes nothing, which is what makes the ORDER of a tear-down observable.

use serde_json::Value;
use serde_json::json;
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::bot_lifecycle::{call, emulator, error_code, member, text};
use crate::bot_locale::{host_bot, locale_body, locale_uri, locales_uri};
use crate::intents_and_builds::{create_intent, intent_body, intent_uri, intents_uri};
use crate::slot_type::{
    create_slot_type, host_locale, slot_type_body, slot_type_uri, slot_types_uri,
};
use crate::slots::{slot_body, slot_uri, slots_uri};

/// Everything one locale was populated with, each under the id it was stored as: a
/// resource of the locale has to be unreadable once the locale is gone.
#[derive(Debug, Default)]
struct Populated {
    intent_ids: Vec<String>,
    slot_type_ids: Vec<String>,
    /// Each slot as `(the intent that holds it, its slot id)` — the id alone does not
    /// address a slot.
    slots: Vec<(String, String)>,
}

/// One row of the deletion table: how much the locale holds when it is deleted.
#[derive(Debug)]
struct Case {
    what: &'static str,
    locale_id: &'static str,
    intents: usize,
    slot_types: usize,
    slots_per_intent: usize,
}

/// The table every deletion assertion runs over: rows differ in the locale id, in how
/// many intents the locale holds, in whether it holds slot types at all and in how many
/// slots each of its intents holds — including the locale that holds nothing but the
/// fallback intent Amazon Lex adds as it creates one.
fn deletion_cases() -> Vec<Case> {
    vec![
        Case {
            what: "a locale holding only the fallback intent",
            locale_id: "en_US",
            intents: 0,
            slot_types: 0,
            slots_per_intent: 0,
        },
        Case {
            what: "a locale holding intents and nothing else",
            locale_id: "de_DE",
            intents: 3,
            slot_types: 0,
            slots_per_intent: 0,
        },
        Case {
            what: "a locale holding slot types and nothing else",
            locale_id: "ja_JP",
            intents: 0,
            slot_types: 2,
            slots_per_intent: 0,
        },
        Case {
            what: "a locale holding an intent, a slot type and a slot",
            locale_id: "fr_CA",
            intents: 1,
            slot_types: 1,
            slots_per_intent: 1,
        },
        Case {
            what: "a locale holding several intents with several slots each",
            locale_id: "es_419",
            intents: 2,
            slot_types: 1,
            slots_per_intent: 3,
        },
    ]
}

/// Create one bot with one locale on its `DRAFT` version, populate the locale as the row
/// asks, and answer the bot id and the ids everything was stored under.
async fn host_populated_locale(
    router: &MultiServiceRouter,
    bot_name: &str,
    case: &Case,
) -> (String, Populated) {
    let bot_id = host_bot(router, bot_name).await;
    let (status, created) = call(
        router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body(case.locale_id, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {:?}: expected CreateBotLocale to answer 202, got {status} {created:?}",
        case.what
    );

    let mut populated = Populated::default();
    for index in 0..case.slot_types {
        populated.slot_type_ids.push(
            create_slot_type(
                router,
                &bot_id,
                case.locale_id,
                &slot_type_body(&format!("DeletedSlotType{index}"), json!({})),
            )
            .await,
        );
    }
    for index in 0..case.intents {
        let intent_id = create_intent(
            router,
            &bot_id,
            case.locale_id,
            &intent_body(&format!("DeletedIntent{index}"), json!({})),
        )
        .await;
        for slot_index in 0..case.slots_per_intent {
            // A slot elicits values for a slot type of its own locale when the row
            // created one, so the delete has to take a slot that referenced one too.
            let extra = match populated.slot_type_ids.first() {
                Some(slot_type_id) => json!({ "slotTypeId": slot_type_id }),
                None => json!({}),
            };
            let body = slot_body(&format!("DeletedSlot{index}x{slot_index}"), extra);
            let (status, created) = call(
                router,
                "PUT",
                &slots_uri(&bot_id, "DRAFT", case.locale_id, &intent_id),
                Some(body.clone()),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: expected CreateSlot to answer 200, got {status} {created:?}",
                case.what
            );
            populated
                .slots
                .push((intent_id.clone(), text(&created, "slotId")));
        }
        populated.intent_ids.push(intent_id);
    }
    (bot_id, populated)
}

/// Every read that must answer `found` for the locale and everything stored in it.
async fn assert_reads(
    router: &MultiServiceRouter,
    case: &str,
    bot_id: &str,
    locale_id: &str,
    populated: &Populated,
    found: bool,
) {
    let expected = if found { 200 } else { 404 };
    let mut reads: Vec<(String, String)> = vec![(
        "the locale".to_string(),
        locale_uri(bot_id, "DRAFT", locale_id),
    )];
    for intent_id in &populated.intent_ids {
        reads.push((
            format!("intent {intent_id}"),
            intent_uri(bot_id, "DRAFT", locale_id, intent_id),
        ));
    }
    for slot_type_id in &populated.slot_type_ids {
        reads.push((
            format!("slot type {slot_type_id}"),
            slot_type_uri(bot_id, "DRAFT", locale_id, slot_type_id),
        ));
    }
    for (intent_id, slot_id) in &populated.slots {
        reads.push((
            format!("slot {slot_id}"),
            slot_uri(bot_id, "DRAFT", locale_id, intent_id, slot_id),
        ));
    }

    for (what, uri) in reads {
        let (status, response) = call(router, "GET", &uri, None).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected a read of {what} to answer {expected}, got {status} \
             {response:?}"
        );
        if !found {
            assert_eq!(
                error_code(&response),
                "ResourceNotFoundException",
                "case {case:?}: expected ResourceNotFoundException for {what}, got {response:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_delete_removes_the_locale_and_every_resource_defined_in_it() {
    let router = emulator();

    for (index, case) in deletion_cases().iter().enumerate() {
        let (bot_id, populated) =
            host_populated_locale(&router, &format!("DeleteLocaleBot{index}"), case).await;

        // Everything the row asked for is there to be deleted.
        assert_reads(
            &router,
            case.what,
            &bot_id,
            case.locale_id,
            &populated,
            true,
        )
        .await;

        let (status, deleted) = call(
            &router,
            "DELETE",
            &locale_uri(&bot_id, "DRAFT", case.locale_id),
            None,
        )
        .await;
        assert_eq!(
            status, 202,
            "case {:?}: expected DeleteBotLocale to answer 202, got {status} {deleted:?}",
            case.what
        );
        assert_eq!(
            text(&deleted, "botId"),
            bot_id,
            "case {:?}: the delete must report the bot it was called on, got {deleted:?}",
            case.what
        );
        assert_eq!(
            text(&deleted, "botVersion"),
            "DRAFT",
            "case {:?}: the delete must report the bot version, got {deleted:?}",
            case.what
        );
        assert_eq!(
            text(&deleted, "localeId"),
            case.locale_id,
            "case {:?}: the delete must report the locale it removed, got {deleted:?}",
            case.what
        );
        assert_eq!(
            text(&deleted, "botLocaleStatus"),
            state::BOT_LOCALE_STATUS_DELETING,
            "case {:?}: a deleted locale first enters the Deleting status, got {deleted:?}",
            case.what
        );

        // And nothing of the locale is readable any more.
        assert_reads(
            &router,
            case.what,
            &bot_id,
            case.locale_id,
            &populated,
            false,
        )
        .await;

        // A second delete of the same triple finds nothing to remove.
        let (status, response) = call(
            &router,
            "DELETE",
            &locale_uri(&bot_id, "DRAFT", case.locale_id),
            None,
        )
        .await;
        assert_eq!(
            status, 412,
            "case {:?}: deleting the locale twice must be refused, got {status} {response:?}",
            case.what
        );
        assert_eq!(
            error_code(&response),
            "PreconditionFailedException",
            "case {:?}: expected PreconditionFailedException, got {response:?}",
            case.what
        );
    }
}

#[tokio::test]
async fn a_delete_touches_only_the_locale_it_names() {
    let router = emulator();
    let case = Case {
        what: "the deleted locale",
        locale_id: "en_US",
        intents: 1,
        slot_types: 1,
        slots_per_intent: 1,
    };
    let (bot_id, deleted) = host_populated_locale(&router, "ScopedDeleteLocaleBot", &case).await;

    // A second locale of the SAME bot, populated the same way.
    let kept = Case {
        what: "another locale of the same bot",
        locale_id: "de_DE",
        ..case
    };
    let (status, created) = call(
        &router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body(kept.locale_id, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "the second locale of the bot must be created, got {status} {created:?}"
    );
    let kept_slot_type = create_slot_type(
        &router,
        &bot_id,
        kept.locale_id,
        &slot_type_body("KeptSlotType", json!({})),
    )
    .await;
    let kept_intent = create_intent(
        &router,
        &bot_id,
        kept.locale_id,
        &intent_body("KeptIntent", json!({})),
    )
    .await;
    let kept_here = Populated {
        intent_ids: vec![kept_intent],
        slot_type_ids: vec![kept_slot_type],
        slots: Vec::new(),
    };

    // And the SAME locale id on another bot, populated the same way.
    let (other_bot_id, kept_there) =
        host_populated_locale(&router, "OtherScopedDeleteLocaleBot", &case).await;

    let (status, response) = call(
        &router,
        "DELETE",
        &locale_uri(&bot_id, "DRAFT", case.locale_id),
        None,
    )
    .await;
    assert_eq!(
        status, 202,
        "the delete must succeed, got {status} {response:?}"
    );

    assert_reads(
        &router,
        kept.what,
        &bot_id,
        kept.locale_id,
        &kept_here,
        true,
    )
    .await;
    assert_reads(
        &router,
        "the same locale id of another bot",
        &other_bot_id,
        case.locale_id,
        &kept_there,
        true,
    )
    .await;
    assert_reads(&router, case.what, &bot_id, case.locale_id, &deleted, false).await;

    // The id is free again, and what is created under it holds nothing of what went:
    // "a locale is created with the fallback intent Amazon Lex adds to it", and that is
    // the one intent the new locale counts.
    let (status, recreated) = call(
        &router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body(
            case.locale_id,
            0.9,
            json!({ "description": "the locale created after the delete" }),
        )),
    )
    .await;
    assert_eq!(
        status, 202,
        "the locale id must be free to create again, got {status} {recreated:?}"
    );
    let (status, described) = call(
        &router,
        "GET",
        &locale_uri(&bot_id, "DRAFT", case.locale_id),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "the recreated locale must be readable, got {status} {described:?}"
    );
    assert_eq!(
        text(&described, "description"),
        "the locale created after the delete",
        "the recreated locale is the one that was just created, got {described:?}"
    );
    assert_eq!(
        member(&described, "intentsCount"),
        Value::from(1),
        "a locale created after the delete holds only its fallback intent, got {described:?}"
    );
    assert_eq!(
        member(&described, "slotTypesCount"),
        Value::from(0),
        "a locale created after the delete holds no slot type, got {described:?}"
    );
}

#[tokio::test]
async fn a_delete_of_a_locale_the_store_does_not_hold_is_refused_and_removes_nothing() {
    let router = emulator();
    let case = Case {
        what: "the stored locale",
        locale_id: "en_US",
        intents: 1,
        slot_types: 1,
        slots_per_intent: 1,
    };
    let (bot_id, populated) = host_populated_locale(&router, "RefusedDeleteLocaleBot", &case).await;

    // One row per triple the store holds no locale under, each with the sentence this
    // service states for the first identifier in the request path that failed to
    // resolve.
    let misses: Vec<(&str, String, String)> = vec![
        (
            "a bot the store does not hold",
            locale_uri("ABCDEFGHIJ", "DRAFT", case.locale_id),
            state::request_path_resource_missing(
                state::EXPORTED_BOT_LABEL,
                &[("id", "ABCDEFGHIJ"), ("version", "DRAFT")],
            ),
        ),
        (
            "a locale never created on a bot that exists",
            locale_uri(&bot_id, "DRAFT", "nl_NL"),
            state::request_path_resource_missing(state::EXPORTED_BOT_LOCALE_LABEL, &[("id", "nl_NL")]),
        ),
        (
            "a locale id no supported locale carries",
            locale_uri(&bot_id, "DRAFT", "xx_XX"),
            state::request_path_resource_missing(state::EXPORTED_BOT_LOCALE_LABEL, &[("id", "xx_XX")]),
        ),
    ];

    for (what, uri, expected) in &misses {
        let (status, response) = call(&router, "DELETE", uri, None).await;
        assert_eq!(
            status, 412,
            "case {what:?}: expected HTTP 412, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "PreconditionFailedException",
            "case {what:?}: expected PreconditionFailedException, got {response:?}"
        );
        let message = text(&response, "message");
        assert_eq!(
            &message, expected,
            "case {what:?}: expected the message {expected:?}, got {message:?}"
        );
    }

    // None of the refusals removed the locale the bot does hold, or anything in it.
    assert_reads(
        &router,
        case.what,
        &bot_id,
        case.locale_id,
        &populated,
        true,
    )
    .await;
}

// --- the resources a locale is torn down through -----------------------------------
//
// `DeleteBotLocale` above removes the container; these drive the deletes a client tears
// the locale down WITH — `DeleteSlot`, `DeleteSlotType` and `DeleteIntent` — and the read
// that follows each of them.

/// The locale every tear-down row is authored in.
const TORN_DOWN_LOCALE: &str = "en_US";
/// The name of the custom slot type the authored locale holds.
const TORN_DOWN_SLOT_TYPE_NAME: &str = "Colour";
/// The values that slot type resolves.
const TORN_DOWN_SLOT_TYPE_VALUES: [&str; 2] = ["amber", "teal"];
/// The name of the intent the authored locale holds.
const TORN_DOWN_INTENT_NAME: &str = "OrderPizza";
/// The name of the one slot of that intent, which elicits the slot type above.
const TORN_DOWN_SLOT_NAME: &str = "Size";

/// One locale authored as a client authors one before tearing it down: a custom slot
/// type, an intent, and a slot of that intent eliciting values for that slot type — so
/// the slot type is IN USE when the tear-down starts, which is what fixes the order the
/// deletes have to be made in.
#[derive(Debug)]
struct Authored {
    bot_id: String,
    slot_type_id: String,
    intent_id: String,
    slot_id: String,
}

impl Authored {
    fn locale_address(&self) -> String {
        locale_uri(&self.bot_id, "DRAFT", TORN_DOWN_LOCALE)
    }

    fn slot_type_address(&self) -> String {
        slot_type_uri(
            &self.bot_id,
            "DRAFT",
            TORN_DOWN_LOCALE,
            &self.slot_type_id,
        )
    }

    fn intent_address(&self) -> String {
        intent_uri(&self.bot_id, "DRAFT", TORN_DOWN_LOCALE, &self.intent_id)
    }

    fn slot_address(&self) -> String {
        slot_uri(
            &self.bot_id,
            "DRAFT",
            TORN_DOWN_LOCALE,
            &self.intent_id,
            &self.slot_id,
        )
    }
}

/// Author that locale on a bot of its own and answer what it holds.
async fn authored_locale(router: &MultiServiceRouter, bot_name: &str) -> Authored {
    let bot_id = host_locale(router, bot_name, TORN_DOWN_LOCALE).await;
    let values: Vec<Value> = TORN_DOWN_SLOT_TYPE_VALUES
        .iter()
        .map(|value| json!({ "sampleValue": { "value": value } }))
        .collect();
    let slot_type_id = create_slot_type(
        router,
        &bot_id,
        TORN_DOWN_LOCALE,
        &slot_type_body(
            TORN_DOWN_SLOT_TYPE_NAME,
            json!({ "slotTypeValues": values }),
        ),
    )
    .await;
    let intent_id = create_intent(
        router,
        &bot_id,
        TORN_DOWN_LOCALE,
        &intent_body(TORN_DOWN_INTENT_NAME, json!({})),
    )
    .await;
    let (status, created) = call(
        router,
        "PUT",
        &slots_uri(&bot_id, "DRAFT", TORN_DOWN_LOCALE, &intent_id),
        Some(slot_body(
            TORN_DOWN_SLOT_NAME,
            json!({ "slotTypeId": slot_type_id }),
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected CreateSlot to answer 200, got {status} {created:?}"
    );
    Authored {
        bot_id,
        slot_type_id,
        intent_id,
        slot_id: text(&created, "slotId"),
    }
}

/// Dispatch one read and hand back its status, the error shape the answer names in
/// `x-amzn-errortype` — the header an SDK resolves an error from, which [`call`] drops —
/// and its parsed body.
async fn read_naming_error_shape(
    router: &MultiServiceRouter,
    uri: &str,
) -> (u16, Option<String>, Value) {
    let request = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", "models-v2-lex.us-east-1.amazonaws.com")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/lex/aws4_request, \
             SignedHeaders=host, Signature=0000",
        )
        .body(bytes::Bytes::new())
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    // `x-amzn-errortype` may carry `shape`, `ns#shape` or `shape:url`, so what is
    // asserted is the shape it names.
    let shape = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(|raw| {
            raw.rsplit('#')
                .next()
                .unwrap_or(raw)
                .split(':')
                .next()
                .unwrap_or(raw)
                .to_string()
        });
    let body = response.body();
    let parsed = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    };
    (status, shape, parsed)
}

/// Assert a read of a resource this control plane no longer holds is refused the one way
/// every read of this service refuses one: the modelled 404, the shape named in the
/// envelope and in `x-amzn-errortype`, and the sentence that carries no part of the
/// request.
async fn assert_reported_absent(
    router: &MultiServiceRouter,
    case: &str,
    what: &str,
    uri: &str,
) {
    let (status, shape, body) = read_naming_error_shape(router, uri).await;
    assert_eq!(
        (
            status,
            shape.as_deref(),
            error_code(&body),
            text(&body, "message"),
        ),
        (
            404,
            Some("ResourceNotFoundException"),
            "ResourceNotFoundException",
            state::RESOURCE_NOT_FOUND_MESSAGE.to_string(),
        ),
        "case {case:?}: reading the {what} this service no longer holds must be refused \
         404 ResourceNotFoundException with its one fixed sentence, got {status} {shape:?} \
         {body:?}"
    );
}

/// Assert a read reports a resource that IS there, and answer what it reported.
async fn assert_reported_present(
    router: &MultiServiceRouter,
    case: &str,
    what: &str,
    uri: &str,
) -> Value {
    let (status, described) = call(router, "GET", uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading the {what} that is still there must answer 200, got \
         {status} {described:?}"
    );
    described
}

/// The ids one listing of a container reports, off `summaries[].id_member`.
async fn listed_ids_of(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    uri: &str,
    summaries: &str,
    id_member: &str,
) -> Vec<String> {
    let (status, listed) = call(router, "POST", uri, Some(json!({}))).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} {listed:?}"
    );
    member(&listed, summaries)
        .as_array()
        .map(|entries| entries.iter().map(|entry| text(entry, id_member)).collect())
        .unwrap_or_default()
}

/// Which resource of the authored locale a row deletes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TornDown {
    Slot,
    SlotType,
    Intent,
}

/// One row of the tear-down table.
#[derive(Debug, Clone, Copy)]
struct TearDown {
    what: &'static str,
    resource: TornDown,
    /// Does the delete carry `skipResourceInUseCheck=true`?
    skip_in_use_check: bool,
    /// Is the slot deleted first, so a slot type delete is not refused as in use?
    delete_the_slot_first: bool,
}

/// The rows differ in WHICH resource of the locale is deleted, how deep in the request
/// path it sits, whether the delete has to remove resources defined inside the record,
/// and — for the slot type, the one delete with a parameter — whether the request skips
/// the in-use check.
fn tear_down_cases() -> [TearDown; 4] {
    [
        TearDown {
            what: "the slot of an intent",
            resource: TornDown::Slot,
            skip_in_use_check: false,
            delete_the_slot_first: false,
        },
        TearDown {
            what: "the slot type, once the only slot eliciting it is gone",
            resource: TornDown::SlotType,
            skip_in_use_check: false,
            delete_the_slot_first: true,
        },
        TearDown {
            what: "the slot type, skipping the in-use check while a slot elicits it",
            resource: TornDown::SlotType,
            skip_in_use_check: true,
            delete_the_slot_first: false,
        },
        TearDown {
            what: "the intent, with the slot defined inside it",
            resource: TornDown::Intent,
            skip_in_use_check: false,
            delete_the_slot_first: false,
        },
    ]
}

#[tokio::test]
async fn a_delete_of_a_locale_resource_makes_every_later_read_of_it_report_it_absent() {
    let router = emulator();

    for (index, row) in tear_down_cases().iter().enumerate() {
        let case = row.what;
        let authored = authored_locale(&router, &format!("TornDownBot{index}")).await;

        if row.delete_the_slot_first {
            let (status, deleted) = call(&router, "DELETE", &authored.slot_address(), None).await;
            assert_eq!(
                (status, deleted.clone()),
                (204, Value::Null),
                "case {case:?}: expected DeleteSlot to answer 204 with no body, got {status} \
                 {deleted:?}"
            );
            assert_reported_absent(&router, case, "slot", &authored.slot_address()).await;
        }

        let address = match row.resource {
            TornDown::Slot => authored.slot_address(),
            TornDown::SlotType if row.skip_in_use_check => {
                format!("{}?skipResourceInUseCheck=true", authored.slot_type_address())
            }
            TornDown::SlotType => authored.slot_type_address(),
            TornDown::Intent => authored.intent_address(),
        };
        let (status, deleted) = call(&router, "DELETE", &address, None).await;
        assert_eq!(
            (status, deleted.clone()),
            (204, Value::Null),
            "case {case:?}: deleting {case} must answer 204 with no body, got {status} \
             {deleted:?}"
        );

        match row.resource {
            TornDown::Slot => {
                assert_reported_absent(&router, case, "slot", &authored.slot_address()).await;
                let listed = listed_ids_of(
                    &router,
                    case,
                    "ListSlots",
                    &slots_uri(&authored.bot_id, "DRAFT", TORN_DOWN_LOCALE, &authored.intent_id),
                    "slotSummaries",
                    "slotId",
                )
                .await;
                assert!(
                    !listed.contains(&authored.slot_id),
                    "case {case:?}: ListSlots must not name the deleted slot {}, got {listed:?}",
                    authored.slot_id
                );
                // The intent that held it and the slot type it elicited are records of
                // their own, so the delete leaves both.
                assert_reported_present(&router, case, "intent", &authored.intent_address()).await;
                assert_reported_present(
                    &router,
                    case,
                    "slot type",
                    &authored.slot_type_address(),
                )
                .await;
            }
            TornDown::SlotType => {
                assert_reported_absent(&router, case, "slot type", &authored.slot_type_address())
                    .await;
                let listed = listed_ids_of(
                    &router,
                    case,
                    "ListSlotTypes",
                    &slot_types_uri(&authored.bot_id, "DRAFT", TORN_DOWN_LOCALE),
                    "slotTypeSummaries",
                    "slotTypeId",
                )
                .await;
                assert!(
                    !listed.contains(&authored.slot_type_id),
                    "case {case:?}: ListSlotTypes must not name the deleted slot type {}, got \
                     {listed:?}",
                    authored.slot_type_id
                );
                assert_reported_present(&router, case, "intent", &authored.intent_address()).await;
                if row.skip_in_use_check {
                    // A delete that skipped the check removed the slot TYPE, not the slot
                    // that elicited it: the slot is a record of its own and still names it.
                    let slot =
                        assert_reported_present(&router, case, "slot", &authored.slot_address())
                            .await;
                    assert_eq!(
                        text(&slot, "slotTypeId"),
                        authored.slot_type_id,
                        "case {case:?}: the slot that survives still names the slot type it \
                         was created with, got {slot:?}"
                    );
                }
            }
            TornDown::Intent => {
                assert_reported_absent(&router, case, "intent", &authored.intent_address()).await;
                let listed = listed_ids_of(
                    &router,
                    case,
                    "ListIntents",
                    &intents_uri(&authored.bot_id, "DRAFT", TORN_DOWN_LOCALE),
                    "intentSummaries",
                    "intentId",
                )
                .await;
                assert!(
                    !listed.contains(&authored.intent_id),
                    "case {case:?}: ListIntents must not name the deleted intent {}, got \
                     {listed:?}",
                    authored.intent_id
                );
                // "A slot is defined inside one intent": the slot goes with the intent.
                assert_reported_absent(
                    &router,
                    case,
                    "slot of the deleted intent",
                    &authored.slot_address(),
                )
                .await;
                // The slot type is a resource of the LOCALE, so it stays.
                assert_reported_present(
                    &router,
                    case,
                    "slot type",
                    &authored.slot_type_address(),
                )
                .await;
            }
        }

        // Whatever the row deleted, the locale that held it is still there.
        assert_reported_present(&router, case, "bot locale", &authored.locale_address()).await;
    }
}

#[tokio::test]
async fn a_locale_is_torn_down_in_dependency_order_and_each_read_follows_its_delete() {
    let case = "a slot type in use, then the slot, the slot type and the intent";
    let router = emulator();
    let authored = authored_locale(&router, "OrderedTearDownBot").await;

    // A slot type a slot of the locale still elicits values for cannot be deleted without
    // `skipResourceInUseCheck`: the refusal is the modelled ConflictException, worded
    // around the slot type id the request carried.
    let (status, refused) = call(&router, "DELETE", &authored.slot_type_address(), None).await;
    let in_use = state::resource_in_use_in_locale(
        state::IN_USE_SLOT_TYPE_LABEL,
        &authored.slot_type_id,
        state::IN_USE_SLOTS_LABEL,
    );
    assert_eq!(
        (status, error_code(&refused), text(&refused, "message")),
        (409, "ConflictException", in_use.clone()),
        "case {case:?}: deleting a slot type a slot elicits must be refused 409 \
         ConflictException stating {in_use:?}, got {status} {refused:?}"
    );

    // The refusal changed nothing: the slot type keeps the values it was created with,
    // the slot keeps eliciting it, and both are still readable.
    let slot_type =
        assert_reported_present(&router, case, "refused slot type", &authored.slot_type_address())
            .await;
    let values: Vec<String> = member(&slot_type, "slotTypeValues")
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| text(&member(entry, "sampleValue"), "value"))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        values,
        TORN_DOWN_SLOT_TYPE_VALUES.map(str::to_string).to_vec(),
        "case {case:?}: a refused delete leaves the slot type's values alone, got \
         {values:?}"
    );
    let slot = assert_reported_present(&router, case, "slot", &authored.slot_address()).await;
    assert_eq!(
        text(&slot, "slotTypeId"),
        authored.slot_type_id,
        "case {case:?}: a refused delete leaves the slot eliciting the slot type, got \
         {slot:?}"
    );

    // Now the tear-down in dependency order: each delete answers 204, and the read that
    // follows it reports a resource this service does not hold.
    for (what, address) in [
        ("slot", authored.slot_address()),
        ("slot type", authored.slot_type_address()),
        ("intent", authored.intent_address()),
    ] {
        let (status, deleted) = call(&router, "DELETE", &address, None).await;
        assert_eq!(
            (status, deleted.clone()),
            (204, Value::Null),
            "case {case:?}: deleting the {what} must answer 204 with no body, got {status} \
             {deleted:?}"
        );
        assert_reported_absent(&router, case, what, &address).await;
        // A record that is gone cannot be deleted a second time.
        let (status, again) = call(&router, "DELETE", &address, None).await;
        assert_eq!(
            (status, error_code(&again)),
            (412, "PreconditionFailedException"),
            "case {case:?}: deleting the {what} that is already gone must be refused, got \
             {status} {again:?}"
        );
    }

    // The locale that held them is still there, holding nothing but the fallback intent
    // Amazon Lex added as it was created.
    let locale =
        assert_reported_present(&router, case, "emptied bot locale", &authored.locale_address())
            .await;
    for (counted, expected) in [("intentsCount", 1), ("slotTypesCount", 0)] {
        assert_eq!(
            member(&locale, counted),
            Value::from(expected),
            "case {case:?}: the emptied locale must report {counted} {expected}, got \
             {locale:?}"
        );
    }
}

#[tokio::test]
async fn a_name_a_delete_freed_is_authored_again_under_a_new_id() {
    let case = "re-authoring what the tear-down removed";
    let router = emulator();
    let authored = authored_locale(&router, "ReauthoredBot").await;

    for (what, address) in [
        ("slot", authored.slot_address()),
        ("slot type", authored.slot_type_address()),
        ("intent", authored.intent_address()),
    ] {
        let (status, deleted) = call(&router, "DELETE", &address, None).await;
        assert_eq!(
            (status, deleted.clone()),
            (204, Value::Null),
            "case {case:?}: deleting the {what} must answer 204, got {status} {deleted:?}"
        );
    }

    // The names the removed records held are free: the same names are authored again, and
    // each new record is one of its own, with a new id and a read that reports it.
    let slot_type_id = create_slot_type(
        &router,
        &authored.bot_id,
        TORN_DOWN_LOCALE,
        &slot_type_body(TORN_DOWN_SLOT_TYPE_NAME, json!({})),
    )
    .await;
    assert_ne!(
        slot_type_id, authored.slot_type_id,
        "case {case:?}: the re-authored slot type is a new record, not the one deleted"
    );
    let intent_id = create_intent(
        &router,
        &authored.bot_id,
        TORN_DOWN_LOCALE,
        &intent_body(TORN_DOWN_INTENT_NAME, json!({})),
    )
    .await;
    assert_ne!(
        intent_id, authored.intent_id,
        "case {case:?}: the re-authored intent is a new record, not the one deleted"
    );
    let (status, created) = call(
        &router,
        "PUT",
        &slots_uri(&authored.bot_id, "DRAFT", TORN_DOWN_LOCALE, &intent_id),
        Some(slot_body(
            TORN_DOWN_SLOT_NAME,
            json!({ "slotTypeId": slot_type_id }),
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the slot name must be free to author again, got {status} \
         {created:?}"
    );
    let slot_id = text(&created, "slotId");
    assert_ne!(
        slot_id, authored.slot_id,
        "case {case:?}: the re-authored slot is a new record, not the one deleted"
    );

    for (what, address) in [
        (
            "re-authored slot type",
            slot_type_uri(&authored.bot_id, "DRAFT", TORN_DOWN_LOCALE, &slot_type_id),
        ),
        (
            "re-authored intent",
            intent_uri(&authored.bot_id, "DRAFT", TORN_DOWN_LOCALE, &intent_id),
        ),
        (
            "re-authored slot",
            slot_uri(
                &authored.bot_id,
                "DRAFT",
                TORN_DOWN_LOCALE,
                &intent_id,
                &slot_id,
            ),
        ),
    ] {
        assert_reported_present(&router, case, what, &address).await;
    }

    // And what the tear-down removed stays removed: re-authoring did not bring back the
    // ids the deleted records carried.
    for (what, address) in [
        ("deleted slot type", authored.slot_type_address()),
        ("deleted intent", authored.intent_address()),
        ("deleted slot", authored.slot_address()),
    ] {
        assert_reported_absent(&router, case, what, &address).await;
    }
}
