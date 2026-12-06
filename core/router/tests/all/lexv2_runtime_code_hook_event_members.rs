// SPDX-License-Identifier: CC0-1.0

//! What the Lex V2 code-hook EVENT carries, and what the reply writes back, across
//! the three services that own the three halves of a turn: the Lex Models V2
//! control plane holds the bot and the labelled steps of its dialog, Lambda runs
//! the function, and the Lex Runtime V2 data plane builds the event and applies
//! the reply.
//!
//! RULES, each read off the member the bot configures or the shape the runtime
//! model declares:
//!
//! 1. Every event carries the TRANSCRIPTIONS of the input. A typed turn was heard
//!    as exactly what was typed, so the list holds one entry, its
//!    `transcriptionConfidence` is the top of the modelled range ("ranges between
//!    0.00 and 1.00", `ConfidenceScore$score`), and its `resolvedSlots` are the
//!    slots that reading filled — each with the `resolvedValues` the slot's own
//!    value carries ("the first value matches the interpretedValue",
//!    `Value$resolvedValues`).
//! 2. A pass taken at a step the bot LABELLED carries that label: "a label that
//!    indicates the dialog step from which the dialog code hook is happening"
//!    (`invocationLabel`, on `initialResponseSetting.codeHook` and on a slot's
//!    `slotCaptureSetting.elicitationCodeHook`). A pass taken at no configured
//!    step — the turn that captures the answer, and the fulfilment itself —
//!    carries none, so a hook that routes on the label can tell the steps apart.
//! 3. The event's `responseContentType` is the canonical media-type spelling of
//!    the format the turn will be answered in, which for a text turn is the
//!    `text/plain; charset=utf-8` the member that takes the value lists.
//! 4. `sessionState.activeContexts` a reply returns are the session's: while they
//!    live they are reported on every turn's `sessionState` AND handed to the next
//!    turn's event with their `contextAttributes` intact, with the `turnsToLive`
//!    budget running down as the conversation spends turns.
//! 5. The `sessionAttributes` a reply carries ARE the session's new map: a key the
//!    caller sent that the function did not return is dropped. A reply carrying no
//!    map says nothing about them, so the stored ones stand.
//!
//! Only these three services together can show it: the event is the runtime's,
//! the function's run is Lambda's, and the labelled steps belong to a record the
//! control plane holds. The handler answers FROM THE EVENT alone and echoes what
//! it was handed into the session attributes, so what a row asserts is what the
//! function itself read.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lex_signing_name_routing::{dispatch, Answer, ROLE_ARN};

/// The working copy the locale is authored in.
const DRAFT: &str = "DRAFT";

/// The locale the bot is built in, and the one the alias carries settings for.
const LOCALE: &str = "en_US";

/// The intent every conversation here is about, and the utterance that opens it.
const INTENT: &str = "CheckStock";
/// See [`INTENT`].
const UTTERANCE: &str = "check the stock";

/// The one `Required` slot of [`INTENT`], of a built-in type that NORMALIZES its
/// values — so an answer it cannot read captures nothing and the bot re-asks,
/// which is the step the slot's own code hook is labelled for.
const SLOT: &str = "Zone";
/// See [`SLOT`].
const SLOT_TYPE: &str = "AMAZON.Number";
/// The prompt authored on the slot.
const PROMPT: &str = "Which zone?";

/// The label the bot writes on the step a turn that ACTIVATES the intent is taken
/// at (`initialResponseSetting.codeHook.invocationLabel`).
const OPENING_LABEL: &str = "opening";
/// The label the bot writes on the step a turn that RE-ASKS for the slot is taken
/// at (`slotCaptureSetting.elicitationCodeHook.invocationLabel`).
const RETRY_LABEL: &str = "zoneRetry";

/// The version of the request-response the alias asks the function to be invoked
/// with (`LambdaCodeHook$codeHookInterfaceVersion`, len 1..5).
const CODE_HOOK_INTERFACE_VERSION: &str = "1.0";

/// The canonical spelling of the content type a text turn is answered in, which
/// the member that takes the value lists as one of its accepted values.
const TEXT_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// The context the hook activates, and the attribute it carries forward.
const CONTEXT: &str = "returnOpen";
/// See [`CONTEXT`].
const CONTEXT_REFERENCE: &str = "r-42";
/// The turn budget the hook gives that context
/// (`ActiveContextTimeToLive$turnsToLive`, range 1..20).
const CONTEXT_TURNS: i64 = 5;

/// How long a wait for something another service's CLOCK owes keeps looking, and
/// how often it looks again. Generous: every transition waited for here is due in
/// well under a second, and each loop ends as soon as the condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler every row runs.
///
/// It answers FROM THE EVENT: which pass it was invoked for and the label of the
/// step it was taken at, the transcriptions it was handed, the content type the
/// turn will be answered in, and the active contexts the session holds — each
/// echoed into a session attribute, so the assertions read what the function
/// itself was given. The `log` attribute is APPENDED to what the event already
/// carried, so it ends up holding every pass of the conversation in order: within
/// one turn, because each pass's reply is applied before the next event is built,
/// and across turns, because the attributes are the session's.
///
/// Two request attributes steer it, so one function serves every row: `silent`
/// returns a reply with no session attributes at all, and `activate` returns the
/// active context the next turn must be handed.
const HANDLER_SOURCE: &str = r#"
import json


def handler(event, context):
    state = event["sessionState"]
    intent = state["intent"]
    requested = event.get("requestAttributes") or {}
    stored = state.get("sessionAttributes") or {}
    entry = event["invocationSource"] + ":" + (event.get("invocationLabel") or "")
    log = stored.get("log", "")
    reply = {
        "dialogAction": {"type": "Delegate"},
        "intent": {"name": intent["name"]},
    }
    if requested.get("silent") != "1":
        reply["sessionAttributes"] = {
            "log": (log + "|" + entry) if log else entry,
            "transcriptions": json.dumps(event.get("transcriptions")),
            "replyType": str(event.get("responseContentType")),
            "contexts": json.dumps(state.get("activeContexts")),
        }
    if requested.get("activate") == "1":
        reply["activeContexts"] = [{
            "name": "returnOpen",
            "contextAttributes": {"ref": "r-42"},
            "timeToLive": {"timeToLiveInSeconds": 300, "turnsToLive": 5},
        }]
    return {"sessionState": reply}
"#;

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite signs nothing: the `Authorization` header carries only the
    // credential scope, which is where a service reads the Region from.
    router.set_request_authentication(false);
    router
}

/// One Lex call that must be served, with the body it answered.
async fn lex_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: &str,
    expected: u16,
) -> Value {
    let answer: Answer = dispatch(router, method, path, body).await;
    assert_eq!(
        answer.status, expected,
        "setup {case}: expected HTTP {expected}, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    answer.body
}

/// A bot whose `en_US` locale declares [`INTENT`] with a labelled step at its
/// activation and a labelled step at the slot's re-ask, built, and an alias naming
/// `lambda_arn` for the locale.
struct Fixture {
    bot_id: String,
    bot_alias_id: String,
}

impl Fixture {
    async fn create(router: &MultiServiceRouter, lambda_arn: &str) -> Self {
        let created = lex_ok(
            router,
            "CreateBot",
            "PUT",
            "/bots",
            &json!({
                "botName": "EventMembersBot",
                "roleArn": ROLE_ARN,
                "dataPrivacy": {"childDirected": false},
                "idleSessionTTLInSeconds": 300,
            })
            .to_string(),
            202,
        )
        .await;
        let bot_id = created["botId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBot must mint a botId, got {created}"))
            .to_string();

        let locales = format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales");
        lex_ok(
            router,
            "CreateBotLocale",
            "PUT",
            &locales,
            &json!({"localeId": LOCALE, "nluIntentConfidenceThreshold": 0.4}).to_string(),
            202,
        )
        .await;

        // The intent: its DIALOG and its FULFILMENT are both the function's, and
        // the step a turn that activates it is taken at carries a label.
        let intents = format!("{locales}/{LOCALE}/intents");
        let authored = json!({
            "intentName": INTENT,
            "sampleUtterances": [{"utterance": UTTERANCE}],
            "dialogCodeHook": {"enabled": true},
            "fulfillmentCodeHook": {"enabled": true},
            "initialResponseSetting": {
                "codeHook": {
                    "enableCodeHookInvocation": true,
                    "active": true,
                    "invocationLabel": OPENING_LABEL,
                    "postCodeHookSpecification": {},
                },
            },
        });
        let intent = lex_ok(
            router,
            "CreateIntent",
            "PUT",
            &intents,
            &authored.to_string(),
            200,
        )
        .await;
        let intent_id = intent["intentId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateIntent must mint an intentId, got {intent}"))
            .to_string();

        // The slot, with the step its RE-ASK is taken at labelled: "code hook
        // called when Amazon Lex doesn't capture a slot value".
        let slot = lex_ok(
            router,
            "CreateSlot",
            "PUT",
            &format!("{intents}/{intent_id}/slots"),
            &json!({
                "slotName": SLOT,
                "slotTypeId": SLOT_TYPE,
                "valueElicitationSetting": {
                    "slotConstraint": "Required",
                    "promptSpecification": {
                        "messageGroups": [
                            {"message": {"plainTextMessage": {"value": PROMPT}}},
                        ],
                        "maxRetries": 2,
                    },
                    "slotCaptureSetting": {
                        "elicitationCodeHook": {
                            "enableCodeHookInvocation": true,
                            "invocationLabel": RETRY_LABEL,
                        },
                    },
                },
            })
            .to_string(),
            200,
        )
        .await;
        let slot_id = slot["slotId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateSlot must mint a slotId, got {slot}"))
            .to_string();

        let mut updated = authored.clone();
        updated["slotPriorities"] = json!([{"priority": 1, "slotId": slot_id}]);
        lex_ok(
            router,
            "UpdateIntent",
            "PUT",
            &format!("{intents}/{intent_id}"),
            &updated.to_string(),
            200,
        )
        .await;

        lex_ok(
            router,
            "BuildBotLocale",
            "POST",
            &format!("{locales}/{LOCALE}"),
            "",
            202,
        )
        .await;
        // The build's outcome is owed by the control plane's clock, so this LOOKS
        // until the locale reports the status a turn can be served against.
        let deadline = Instant::now() + BUDGET;
        let described = loop {
            let answer = dispatch(router, "GET", &format!("{locales}/{LOCALE}"), "").await;
            if answer.body["botLocaleStatus"].as_str() == Some("Built")
                || Instant::now() >= deadline
            {
                break answer.body;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        };
        assert_eq!(
            described["botLocaleStatus"].as_str(),
            Some("Built"),
            "setup: the locale must reach Built before a turn can be served, last saw \
             {described}"
        );

        let published = lex_ok(
            router,
            "CreateBotVersion",
            "PUT",
            &format!("/bots/{bot_id}/botversions"),
            &json!({
                "botVersionLocaleSpecification": {LOCALE: {"sourceBotVersion": DRAFT}},
            })
            .to_string(),
            202,
        )
        .await;
        let bot_version = published["botVersion"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("setup CreateBotVersion must assign a version, got {published}")
            })
            .to_string();

        let alias = lex_ok(
            router,
            "CreateBotAlias",
            "PUT",
            &format!("/bots/{bot_id}/botaliases"),
            &json!({
                "botAliasName": "live",
                "botVersion": bot_version,
                "botAliasLocaleSettings": {
                    LOCALE: {
                        "enabled": true,
                        "codeHookSpecification": {
                            "lambdaCodeHook": {
                                "lambdaARN": lambda_arn,
                                "codeHookInterfaceVersion": CODE_HOOK_INTERFACE_VERSION,
                            },
                        },
                    },
                },
            })
            .to_string(),
            202,
        )
        .await;
        let bot_alias_id = alias["botAliasId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBotAlias must mint a botAliasId, got {alias}"))
            .to_string();

        Self {
            bot_id,
            bot_alias_id,
        }
    }

    /// The session URI one turn is addressed by.
    fn session_path(&self, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{}/botLocales/{LOCALE}/sessions/{session_id}",
            self.bot_id, self.bot_alias_id
        )
    }
}

/// One turn of the conversation `session_id`, with the request attributes that
/// steer the handler and the dialog state the caller carries.
async fn turn(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    session_id: &str,
    case: &str,
    text: &str,
    request_attributes: Value,
    session_state: Option<Value>,
) -> Value {
    let mut body = json!({"text": text, "requestAttributes": request_attributes});
    if let Some(state) = session_state {
        body["sessionState"] = state;
    }
    let answer = dispatch(
        router,
        "POST",
        &format!("{}/text", fixture.session_path(session_id)),
        &body.to_string(),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the turn must be served, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    answer.body
}

/// One session attribute of a reported turn.
fn attribute(case: &str, turn: &Value, name: &str) -> String {
    turn["sessionState"]["sessionAttributes"][name]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the turn must report the {name:?} attribute, got {turn}")
        })
        .to_string()
}

/// A session attribute the handler wrote as JSON, read back as the document it
/// echoed.
fn echoed(case: &str, turn: &Value, name: &str) -> Value {
    let text = attribute(case, turn, name);
    serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("case {case:?}: the {name:?} attribute must be the JSON the hook echoed ({error}): {text}")
    })
}

/// RULES 1, 2 and 3: every event carries the one full-confidence transcription of
/// a typed turn with the slots it filled, the label of the step the pass was taken
/// at (and none at the unlabelled steps), and the canonical spelling of the
/// content type the turn will be answered in.
#[tokio::test]
async fn an_event_carries_its_transcription_step_label_and_canonical_content_type() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-event-members",
        HANDLER_SOURCE,
    )
    .await;
    let fixture = Fixture::create(&router, &function).await;
    let session = "event-members";
    let plain = json!({});

    // Turn one ACTIVATES the intent, which is the step the intent's own
    // `initialResponseSetting` labelled.
    let case = "the turn that activates the intent";
    let opened = turn(&router, &fixture, session, case, UTTERANCE, plain.clone(), None).await;
    assert_eq!(
        attribute(case, &opened, "log"),
        format!("DialogCodeHook:{OPENING_LABEL}"),
        "case {case:?}: expected the dialog pass to carry the opening step's label, got \
         {opened}"
    );
    assert_eq!(
        attribute(case, &opened, "replyType"),
        TEXT_CONTENT_TYPE,
        "case {case:?}: expected the canonical spelling of the text content type, got \
         {opened}"
    );
    let transcriptions = echoed(case, &opened, "transcriptions");
    let heard = transcriptions.as_array().unwrap_or_else(|| {
        panic!("case {case:?}: a typed turn hands the hook a list of transcriptions, got {transcriptions}")
    });
    assert_eq!(
        heard.len(),
        1,
        "case {case:?}: a typed turn was heard one way, got {transcriptions}"
    );
    assert_eq!(
        (
            heard[0]["transcription"].as_str(),
            heard[0]["transcriptionConfidence"].as_f64(),
            heard[0]["resolvedSlots"].as_object().map(serde_json::Map::len),
        ),
        (Some(UTTERANCE), Some(1.0), Some(0)),
        "case {case:?}: expected the typed text at full confidence with no slot \
         resolved from it yet, got {transcriptions}"
    );

    // Turn two answers the prompt with words the slot's type cannot read, so
    // nothing is captured and the bot re-asks — the step the slot's own
    // `elicitationCodeHook` labelled.
    let case = "the re-ask after an answer that captured nothing";
    let retried = turn(&router, &fixture, session, case, "gravel", plain.clone(), None).await;
    assert_eq!(
        (
            attribute(case, &retried, "log"),
            retried["sessionState"]["dialogAction"]["slotToElicit"].as_str(),
        ),
        (
            format!("DialogCodeHook:{OPENING_LABEL}|DialogCodeHook:{RETRY_LABEL}"),
            Some(SLOT),
        ),
        "case {case:?}: expected the elicitation step's own label while the slot is \
         still being elicited, got {retried}"
    );

    // Turn three answers it with a value of the slot's type: the pass is taken at
    // no configured step, so it carries no label, and the fulfilment pass follows
    // it — also unlabelled.
    let case = "the turn that captures the answer and reaches fulfilment";
    let captured = turn(&router, &fixture, session, case, "7", plain, None).await;
    assert_eq!(
        attribute(case, &captured, "log"),
        format!(
            "DialogCodeHook:{OPENING_LABEL}|DialogCodeHook:{RETRY_LABEL}|DialogCodeHook:\
             |FulfillmentCodeHook:"
        ),
        "case {case:?}: expected both unlabelled passes, in the documented order, after \
         the two labelled steps, got {captured}"
    );
    // RULE 1, on a turn that DID resolve a slot: the reading's own
    // `resolvedSlots` carry the slot, with the resolutions the value carries.
    let transcriptions = echoed(case, &captured, "transcriptions");
    let resolved = &transcriptions[0]["resolvedSlots"][SLOT]["value"];
    assert_eq!(
        (
            resolved["interpretedValue"].as_str(),
            resolved["resolvedValues"].as_array().map(|values| values
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<&str>>()),
        ),
        (Some("7"), Some(vec!["7"])),
        "case {case:?}: expected the transcription to carry the slot it resolved, with \
         the interpreted value first among the resolutions, got {transcriptions}"
    );
    assert_eq!(
        captured["sessionState"]["intent"]["slots"][SLOT]["value"]["resolvedValues"],
        json!(["7"]),
        "case {case:?}: the turn's own session state reports the same resolutions, got \
         {captured}"
    );
}

/// RULES 4 and 5: the contexts a reply activates reach the NEXT turn's event with
/// their attributes intact, the attributes a reply carries replace the stored set,
/// and a reply carrying no attributes leaves the stored ones alone.
#[tokio::test]
async fn a_reply_carries_its_contexts_forward_and_replaces_the_session_attributes() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-event-reply",
        HANDLER_SOURCE,
    )
    .await;
    let fixture = Fixture::create(&router, &function).await;
    let session = "event-reply";

    // The first turn: the caller sends an attribute of its own, and the hook
    // ACTIVATES a context while returning a map that does not carry it.
    let case = "the turn whose hook activates a context";
    let activated = turn(
        &router,
        &fixture,
        session,
        case,
        UTTERANCE,
        json!({"activate": "1"}),
        Some(json!({"sessionAttributes": {"ticket": "t-7"}})),
    )
    .await;
    let attributes = activated["sessionState"]["sessionAttributes"]
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: the turn must report its attributes, got {activated}"));
    assert!(
        !attributes.contains_key("ticket"),
        "case {case:?}: the hook's map IS the session's new one, so the caller's own \
         key must be dropped, got {activated}"
    );
    assert_eq!(
        (
            activated["sessionState"]["activeContexts"][0]["name"].as_str(),
            activated["sessionState"]["activeContexts"][0]["contextAttributes"]["ref"].as_str(),
            activated["sessionState"]["activeContexts"][0]["timeToLive"]["turnsToLive"].as_i64(),
        ),
        (
            Some(CONTEXT),
            Some(CONTEXT_REFERENCE),
            Some(CONTEXT_TURNS),
        ),
        "case {case:?}: the turn must report the context the hook activated, on its \
         full turn budget, got {activated}"
    );

    // ROUND TRIP: the state the hook left is the session's, so a read reports it.
    let read = dispatch(&router, "GET", &fixture.session_path(session), "").await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the session must read back, got {} {:?}: {}",
        read.status, read.error_code, read.raw_body
    );
    assert!(
        read.body["sessionState"]["sessionAttributes"]
            .get("ticket")
            .is_none(),
        "case {case:?}: the dropped key must be gone from the stored session too, got {}",
        read.body
    );

    // The next turn: the hook reads the context off its OWN event, with the
    // attributes it was given, and the budget has one turn less on it.
    let case = "the next turn, whose event carries the context";
    let carried = turn(
        &router,
        &fixture,
        session,
        case,
        "gravel",
        json!({}),
        None,
    )
    .await;
    let contexts = echoed(case, &carried, "contexts");
    assert_eq!(
        (
            contexts[0]["name"].as_str(),
            contexts[0]["contextAttributes"]["ref"].as_str(),
        ),
        (Some(CONTEXT), Some(CONTEXT_REFERENCE)),
        "case {case:?}: the hook must be handed the context the previous reply \
         activated, with its attributes intact, got {contexts}"
    );
    assert_eq!(
        carried["sessionState"]["activeContexts"][0]["timeToLive"]["turnsToLive"].as_i64(),
        Some(CONTEXT_TURNS - 1),
        "case {case:?}: each turn of the conversation spends one of the context's \
         turns, got {carried}"
    );

    // And a reply that carries NO attributes at all: it says nothing about them,
    // so the ones the conversation holds stand.
    let case = "a reply that returns no session attributes";
    let before = carried["sessionState"]["sessionAttributes"].clone();
    let silent = turn(
        &router,
        &fixture,
        session,
        case,
        "gravel",
        json!({"silent": "1"}),
        None,
    )
    .await;
    assert_eq!(
        silent["sessionState"]["sessionAttributes"], before,
        "case {case:?}: a reply carrying no map leaves the stored attributes alone, got \
         {silent}"
    );
}
