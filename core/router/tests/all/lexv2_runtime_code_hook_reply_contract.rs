// SPDX-License-Identifier: CC0-1.0

//! What a Lex V2 turn hands its Lambda code hook, and what it REFUSES about the reply, across
//! the three services that own the halves of one: the Lex Models V2 control plane holds the bot
//! and the alias that names a function, Lambda holds the function and the policy that admits an
//! invocation of it, and the Lex Runtime V2 data plane takes the turn.
//!
//! The rules under test, each one level above the case that reported it:
//!
//! 1. A reply the function answers with is applied only where the dialog action it decides and
//!    the intent it carries go TOGETHER. "`Delegate`: the next action is determined by Amazon
//!    Lex V2" (`DialogAction$type`), so a delegating reply states no outcome for the intent and
//!    needs none; a reply that names the next action itself is the whole of what the turn
//!    becomes, so the intent it carries has to state which state that leaves the intent in, and
//!    may not state `ReadyForFulfillment` — "the bot has elicited all the slot values for the
//!    intent and is ready to fulfill the intent" (`Intent$state`) is a dialog Amazon Lex V2 has
//!    still to carry on with, which a reply taking the next action out of its hands has denied
//!    it. Each is refused `DependencyFailedException` (HTTP 424, the error `RecognizeText`
//!    models) with the reader's own account of what it could not construct.
//! 2. The reply's intent has to carry the properties the modelled shape requires — `Intent$name`
//!    is required and `len 1..` — and one that does not is refused as the builder that was not
//!    given them.
//! 3. The EVENT reports `requestAttributes` only where the caller sent any: the member is an
//!    optional map ("request-specific information passed between the client application and
//!    Amazon Lex V2"), so a request that carried none hands the function no such key at all.
//! 4. The event reports each interpretation's `nluConfidence` as the SCORE ITSELF, a plain
//!    number between 0 and 1, while the turn's own response reports the modelled
//!    `ConfidenceScore` structure the member targets — the API's shape, whose one member is
//!    `score`.
//! 5. The reserved `x-amz-lex:codehook-timeout-ms` attribute bounds ONE invocation: a hook that
//!    has not answered by then is abandoned, the intent is left `Failed` and the response the
//!    bot authored for a fulfilment that timed out is what the turn says.
//!
//! Only these three services together can show any of it: the reply and the run are a
//! function's own, and the turn is the runtime's. The reply reader itself is pinned as a unit in
//! the runtime crate (`state::code_hook_reply`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lex_signing_name_routing::{dispatch, Answer, ROLE_ARN};
use crate::lexv2_runtime_code_hook_refusals::create_granted_function;

/// The working copy every locale is authored in (`CreateIntent`'s `botVersion` label is
/// `@pattern(^DRAFT$)`).
const DRAFT: &str = "DRAFT";

/// The locale every bot here is built in.
const LOCALE: &str = "en_US";

/// The version of the request-response an alias asks its function to be invoked with
/// (`LambdaCodeHook$codeHookInterfaceVersion`, len 1..5).
const CODE_HOOK_INTERFACE_VERSION: &str = "1.0";

/// The intent every turn here matches, and the utterance that matches it.
const INTENT: &str = "BookLocker";
/// See [`INTENT`].
const UTTERANCE: &str = "book a locker";

/// The attribute one turn selects the reply its function answers with by, which the event hands
/// the function as an ordinary (non-reserved) request attribute.
const REPLY_ATTRIBUTE: &str = "reply";

/// The reserved attribute a client bounds ONE code-hook invocation with, in milliseconds. The
/// reserved namespace is not one a `requestAttributes` map may name, so a conversation carries
/// it as a SESSION attribute.
const TIMEOUT_ATTRIBUTE: &str = "x-amz-lex:codehook-timeout-ms";

/// The attribute the sleeping handler reads how long to take from.
const SLEEP_ATTRIBUTE: &str = "sleepSeconds";

/// The message the fulfilment function answers with when it answers at all.
const HOOK_REPLY: &str = "Locker booked.";
/// The `postFulfillmentStatusSpecification.successResponse` the intent authors.
const ON_SUCCESS: &str = "Your locker is confirmed.";
/// Its `timeoutResponse`, which is what a turn says when the function did not answer in time.
const ON_TIMEOUT: &str = "The locker desk took too long to answer.";

/// How long a wait for something another service's CLOCK owes keeps looking, and how often it
/// looks again. Generous: every transition waited for here is due in well under a second, and
/// each loop ends as soon as the condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it for the binary.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite signs nothing: the `Authorization` header carries only the credential scope,
    // which is where a service reads the caller's access key id and Region from.
    router.set_request_authentication(false);
    router
}

/// The handler the REPLY rows deploy: it answers with the reply the turn's own
/// `requestAttributes` asked for, so one function serves every row and what differs between
/// rows is only the reply.
fn reply_handler_source() -> String {
    format!(
        r#"
def handler(event, context):
    which = (event.get("requestAttributes") or {{}}).get("{REPLY_ATTRIBUTE}", "")
    name = event["sessionState"]["intent"]["name"]
    action, intent = which.split("/", 1)
    answered = {{"dialogAction": {{"type": action}}}}
    if action == "ElicitSlot":
        answered["dialogAction"]["slotToElicit"] = "{SLOT}"
    if intent == "no-intent":
        pass
    elif intent == "no-name":
        answered["intent"] = {{"state": "Fulfilled"}}
    elif intent == "no-state":
        answered["intent"] = {{"name": name}}
    else:
        answered["intent"] = {{"name": name, "state": intent}}
    return {{"sessionState": answered, "messages": [
        {{"contentType": "PlainText", "content": "{HOOK_REPLY}"}}
    ]}}
"#
    )
}

/// The one slot [`INTENT`] declares for the reply rows, so an `ElicitSlot` reply has a declared
/// slot to name.
const SLOT: &str = "size";

/// A slot type Amazon Lex supplies, so the fixture needs none of its own.
const BUILT_IN_SLOT_TYPE: &str = "AMAZON.AlphaNumeric";

/// The handler the EVENT rows deploy: it reports what the event handed it — whether the
/// `requestAttributes` key was there at all, what it carried, and the `nluConfidence` of every
/// interpretation — into session attributes, so the assertions read what the function itself was
/// given.
fn event_handler_source() -> String {
    r#"
import json


def handler(event, context):
    name = event["sessionState"]["intent"]["name"]
    confidences = [
        interpretation.get("nluConfidence")
        for interpretation in (event.get("interpretations") or [])
    ]
    return {
        "sessionState": {
            "dialogAction": {"type": "Close"},
            "intent": {"name": name, "state": "Fulfilled"},
            "sessionAttributes": {
                "keyed": "yes" if "requestAttributes" in event else "no",
                "attributes": json.dumps(event.get("requestAttributes"), sort_keys=True),
                "confidences": json.dumps(confidences),
            },
        },
    }
"#
    .to_string()
}

/// The handler the TIMEOUT rows deploy: it takes as long as the turn's own request attribute
/// asks it to and then fulfils the intent with its own message.
fn sleeping_handler_source() -> String {
    format!(
        r#"
import time


def handler(event, context):
    asked = (event.get("requestAttributes") or {{}}).get("{SLEEP_ATTRIBUTE}", "0")
    time.sleep(float(asked))
    name = event["sessionState"]["intent"]["name"]
    return {{
        "sessionState": {{
            "dialogAction": {{"type": "Close"}},
            "intent": {{"name": name, "state": "Fulfilled"}},
        }},
        "messages": [{{"contentType": "PlainText", "content": "{HOOK_REPLY}"}}],
    }}
"#
    )
}

/// One Lex call that must be served, with the body it answered.
async fn lex_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: &Value,
    expected: u16,
) -> Value {
    let answer: Answer = dispatch(router, method, path, &body.to_string()).await;
    assert_eq!(
        answer.status, expected,
        "setup {case}: expected HTTP {expected}, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    answer.body
}

/// The bot one test addresses: one built `en_US` locale declaring [`INTENT`] as the test
/// configured it, published as a version and addressed through an alias whose `en_US` settings
/// name the function.
struct Bot {
    bot_id: String,
    alias_id: String,
}

impl Bot {
    /// Author, build, publish and alias the bot whose [`INTENT`] carries `settings` — the
    /// members of `CreateIntent` beside the name and the sample utterance — declaring one slot
    /// where `with_slot`.
    async fn create(
        router: &MultiServiceRouter,
        bot_name: &str,
        lambda_arn: &str,
        settings: Value,
        with_slot: bool,
    ) -> Self {
        let created = lex_ok(
            router,
            "CreateBot",
            "PUT",
            "/bots",
            &json!({
                "botName": bot_name,
                "roleArn": ROLE_ARN,
                "dataPrivacy": {"childDirected": false},
                "idleSessionTTLInSeconds": 300,
            }),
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
            &json!({"localeId": LOCALE, "nluIntentConfidenceThreshold": 0.4}),
            202,
        )
        .await;

        let intents = format!("{locales}/{LOCALE}/intents");
        let mut intent = json!({
            "intentName": INTENT,
            "sampleUtterances": [{"utterance": UTTERANCE}],
        });
        for (member, value) in settings.as_object().into_iter().flatten() {
            intent[member] = value.clone();
        }
        let authored = lex_ok(router, "CreateIntent", "PUT", &intents, &intent, 200).await;
        let intent_id = authored["intentId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateIntent must mint an intentId, got {authored}"))
            .to_string();

        if with_slot {
            let slot = lex_ok(
                router,
                "CreateSlot",
                "PUT",
                &format!("{intents}/{intent_id}/slots"),
                &json!({
                    "slotName": SLOT,
                    "slotTypeId": BUILT_IN_SLOT_TYPE,
                    "valueElicitationSetting": {
                        "slotConstraint": "Optional",
                        "promptSpecification": {
                            "messageGroups": [
                                {"message": {"plainTextMessage": {"value": "Which size?"}}},
                            ],
                            "maxRetries": 2,
                        },
                    },
                }),
                200,
            )
            .await;
            let slot_id = slot["slotId"]
                .as_str()
                .unwrap_or_else(|| panic!("setup CreateSlot must mint a slotId, got {slot}"))
                .to_string();
            // `UpdateIntent` REPLACES the intent, so what was authored above is sent again with
            // the slot's priority beside it, which a build requires.
            let mut update = intent.clone();
            update["slotPriorities"] = json!([{"priority": 1, "slotId": slot_id}]);
            lex_ok(
                router,
                "UpdateIntent",
                "PUT",
                &format!("{intents}/{intent_id}"),
                &update,
                200,
            )
            .await;
        }

        lex_ok(
            router,
            "BuildBotLocale",
            "POST",
            &format!("{locales}/{LOCALE}"),
            &json!({}),
            202,
        )
        .await;
        // The build's outcome is owed by the control plane's clock, so this LOOKS until the
        // locale reports the status a turn can be served against rather than sleeping a span on
        // that service's behalf.
        let deadline = Instant::now() + BUDGET;
        let described = loop {
            let answer = dispatch(router, "GET", &format!("{locales}/{LOCALE}"), "").await;
            let status = answer.body["botLocaleStatus"].as_str().unwrap_or_default();
            // Both outcomes of a build are terminal, so the look stops at either rather than
            // waiting out the budget on a locale that will not build.
            if status == "Built" || status == "Failed" || Instant::now() >= deadline {
                break answer.body;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        };
        assert_eq!(
            described["botLocaleStatus"].as_str(),
            Some("Built"),
            "setup: the locale must reach Built before a turn can be served, last saw {described}"
        );

        let published = lex_ok(
            router,
            "CreateBotVersion",
            "PUT",
            &format!("/bots/{bot_id}/botversions"),
            &json!({"botVersionLocaleSpecification": {LOCALE: {"sourceBotVersion": DRAFT}}}),
            202,
        )
        .await;
        let bot_version = published["botVersion"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBotVersion must assign a version, {published}"))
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
            }),
            202,
        )
        .await;
        let alias_id = alias["botAliasId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBotAlias must mint a botAliasId, got {alias}"))
            .to_string();

        Self { bot_id, alias_id }
    }

    /// The session URI one turn is addressed by.
    fn session_path(&self, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{}/botLocales/{LOCALE}/sessions/{session_id}",
            self.bot_id, self.alias_id
        )
    }

    /// One turn of [`UTTERANCE`], carrying `request_attributes` where the case sends any and
    /// seeding `session_attributes` where it sets any.
    async fn say(
        &self,
        router: &MultiServiceRouter,
        session_id: &str,
        request_attributes: Option<Value>,
        session_attributes: Option<Value>,
    ) -> Answer {
        let mut body = json!({"text": UTTERANCE});
        if let Some(attributes) = request_attributes {
            body["requestAttributes"] = attributes;
        }
        if let Some(attributes) = session_attributes {
            body["sessionState"] = json!({"sessionAttributes": attributes});
        }
        dispatch(
            router,
            "POST",
            &format!("{}/text", self.session_path(session_id)),
            &body.to_string(),
        )
        .await
    }

    /// The session as a later read reports it.
    async fn read(&self, router: &MultiServiceRouter, session_id: &str) -> Answer {
        dispatch(router, "GET", &self.session_path(session_id), "").await
    }
}

/// RULES 1 and 2: the dialog action a reply decides and the intent it carries have to go
/// together, and the intent has to carry the properties the modelled shape requires; a reply
/// outside that fails the turn with the reader's own sentence, and one inside it is applied.
#[tokio::test]
async fn a_reply_whose_intent_does_not_go_with_its_dialog_action_fails_the_turn() {
    let router = build_router();
    let arn = create_granted_function(&router, "lex-pairing-hook", &reply_handler_source()).await;
    let bot = Bot::create(
        &router,
        "CodeHookPairingBot",
        &arn,
        json!({"dialogCodeHook": {"enabled": true}}),
        true,
    )
    .await;

    // (case, the action and intent the reply carries, the sentence the refusal carries — empty
    // where the reply is one the turn applies)
    let rows: [(&str, &str, &str); 9] = [
        (
            "a Close reply stating the state it left the intent in",
            "Close/Fulfilled",
            "",
        ),
        (
            "a Close reply stating a failed intent",
            "Close/Failed",
            "",
        ),
        (
            // A delegating reply asks Amazon Lex V2 for the next step, so it states no
            // outcome for the intent and needs none.
            "a delegating reply whose intent states no state",
            "Delegate/no-state",
            "",
        ),
        (
            "a delegating reply whose intent is ready for fulfilment",
            "Delegate/ReadyForFulfillment",
            "",
        ),
        (
            "an ElicitSlot reply stating the state it left the intent in",
            "ElicitSlot/InProgress",
            "",
        ),
        (
            "a Close reply whose intent states no state at all",
            "Close/no-state",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct \
             instance of `IntentResponse`, problem: IntentState must not be null when \
             DialogActionType is Close at [Source: UNKNOWN; byte offset: #UNKNOWN]",
        ),
        (
            // The same rule on another action that decides the next step itself: the refusal
            // names the action the reply carried.
            "an ElicitSlot reply whose intent states no state at all",
            "ElicitSlot/no-state",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct \
             instance of `IntentResponse`, problem: IntentState must not be null when \
             DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]",
        ),
        (
            "a Close reply whose intent is ready for fulfilment",
            "Close/ReadyForFulfillment",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct \
             instance of `IntentResponse`, problem: IntentState cannot be ReadyForFulfillment \
             when DialogActionType is not Delegate. at [Source: UNKNOWN; byte offset: #UNKNOWN]",
        ),
        (
            "a Close reply whose intent has no name",
            "Close/no-name",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct \
             instance of `AutoValue_Intent$Builder`, problem: Missing required properties: \
             name at [Source: UNKNOWN; byte offset: #UNKNOWN]",
        ),
    ];

    for (index, (case, which, sentence)) in rows.iter().enumerate() {
        let session = format!("pairing-{index}");
        let answer = bot
            .say(
                &router,
                &session,
                Some(json!({REPLY_ATTRIBUTE: which})),
                None,
            )
            .await;
        if sentence.is_empty() {
            assert_eq!(
                (answer.status, answer.body["messages"][0]["content"].as_str()),
                (200, Some(HOOK_REPLY)),
                "case {case:?}: the reply must be applied, got {} {:?}: {}",
                answer.status,
                answer.error_code,
                answer.raw_body
            );
            // ROUND TRIP: what the applied reply left is the session's.
            let read = bot.read(&router, &session).await;
            assert_eq!(
                (
                    read.status,
                    read.body["sessionState"]["intent"]["name"].as_str(),
                ),
                (200, Some(INTENT)),
                "case {case:?}: the applied reply must read back, got {}",
                read.raw_body
            );
            continue;
        }
        assert_eq!(
            (
                answer.status,
                answer.error_code.as_str(),
                answer.body["message"].as_str(),
            ),
            (424, "DependencyFailedException", Some(*sentence)),
            "case {case:?}: expected HTTP 424 DependencyFailedException {sentence:?}, got {} \
             {:?}: {}",
            answer.status,
            answer.error_code,
            answer.raw_body
        );
        // A refused turn applies none of the reply: the conversation it would have started is
        // not there at all.
        let read = bot.read(&router, &session).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: a refused turn must leave no session, got {} {:?}: {}",
            read.status, read.error_code, read.raw_body
        );
    }
}

/// RULES 3 and 4: the event carries `requestAttributes` only where the caller sent any, and
/// reports each interpretation's `nluConfidence` as the bare score while the turn's own response
/// reports the modelled `ConfidenceScore` structure.
#[tokio::test]
async fn the_event_reports_the_attributes_sent_and_a_bare_nlu_confidence() {
    let router = build_router();
    let arn = create_granted_function(&router, "lex-event-hook", &event_handler_source()).await;
    let bot = Bot::create(
        &router,
        "CodeHookEventBot",
        &arn,
        json!({"fulfillmentCodeHook": {"enabled": true}}),
        false,
    )
    .await;

    // (case, the `requestAttributes` the turn carries, whether the event must carry the key, the
    // JSON the function reports it as)
    let rows: [(&str, Option<Value>, bool, &str); 4] = [
        (
            "a turn that sends no requestAttributes member at all",
            None,
            false,
            "null",
        ),
        (
            "a turn that sends an empty requestAttributes map",
            Some(json!({})),
            false,
            "null",
        ),
        (
            "a turn that sends one attribute",
            Some(json!({"channel": "web"})),
            true,
            r#"{"channel": "web"}"#,
        ),
        (
            "a turn that sends two attributes",
            Some(json!({"channel": "web", "locale": "en"})),
            true,
            r#"{"channel": "web", "locale": "en"}"#,
        ),
    ];

    for (index, (case, attributes, keyed, reported)) in rows.iter().enumerate() {
        let session = format!("event-{index}");
        let answer = bot
            .say(&router, &session, attributes.clone(), None)
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the turn must be served, got {} {:?}: {}",
            answer.status, answer.error_code, answer.raw_body
        );
        let seen = &answer.body["sessionState"]["sessionAttributes"];
        assert_eq!(
            (seen["keyed"].as_str(), seen["attributes"].as_str()),
            (
                Some(if *keyed { "yes" } else { "no" }),
                Some(*reported),
            ),
            "case {case:?}: expected the event to carry the key {keyed} as {reported}, got {}",
            answer.raw_body
        );

        // Every interpretation's confidence, as the EVENT handed it to the function: a bare
        // number in [0, 1], one per interpretation the turn reported.
        let confidences: Vec<Value> = serde_json::from_str(
            seen["confidences"].as_str().unwrap_or_default(),
        )
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the function must report the confidences it saw ({error})")
        });
        let interpretations = answer.body["interpretations"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            confidences.len(),
            interpretations,
            "case {case:?}: the event must carry every interpretation the turn reports, got {}",
            answer.raw_body
        );
        assert!(
            confidences.iter().any(Value::is_number),
            "case {case:?}: the event must carry the confidence of the interpretation the turn \
             matched as a number, got {}",
            seen["confidences"]
        );
        for (position, confidence) in confidences.iter().enumerate() {
            // The member is optional: an interpretation the turn reports no confidence for
            // carries none in the event either. Wherever the RESPONSE reports the modelled
            // `ConfidenceScore` structure, the event reports that reading as the bare score.
            let answered = &answer.body["interpretations"][position]["nluConfidence"];
            let Some(score) = answered["score"].as_f64() else {
                assert!(
                    confidence.is_null(),
                    "case {case:?}: interpretation {position} carries no confidence in the \
                     turn, so the event must carry none either, got {confidence}"
                );
                continue;
            };
            let seen = confidence.as_f64().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: interpretation {position} must carry a bare number as its \
                     nluConfidence, got {confidence}"
                )
            });
            assert!(
                (0.0..=1.0).contains(&seen),
                "case {case:?}: interpretation {position} must carry a confidence in [0, 1], \
                 got {seen}"
            );
            assert_eq!(
                seen, score,
                "case {case:?}: the event and the response must report one reading of \
                 interpretation {position}, got {seen} against {answered}"
            );
        }
    }
}

/// RULE 5: the reserved timeout attribute bounds one invocation — a hook that has not answered
/// by then leaves the intent `Failed` with the response the bot authored for a fulfilment that
/// timed out, while one that answers inside its budget fulfils the intent with its own message.
#[tokio::test]
async fn the_reserved_timeout_attribute_bounds_the_code_hook() {
    let router = build_router();
    let arn =
        create_granted_function(&router, "lex-timeout-hook", &sleeping_handler_source()).await;
    let bot = Bot::create(
        &router,
        "CodeHookTimeoutBot",
        &arn,
        json!({
            "fulfillmentCodeHook": {
                "enabled": true,
                "postFulfillmentStatusSpecification": {
                    "successResponse": {
                        "messageGroups": [
                            {"message": {"plainTextMessage": {"value": ON_SUCCESS}}},
                        ],
                    },
                    "timeoutResponse": {
                        "messageGroups": [
                            {"message": {"plainTextMessage": {"value": ON_TIMEOUT}}},
                        ],
                    },
                },
            },
        }),
        false,
    )
    .await;

    // The run the rows that time out give the function: far longer than the budget they set, so
    // the only limit any of them turns on is the budget itself. The turn ends as soon as that
    // budget is up, so nothing here waits this long.
    const LONG_RUN: &str = "30";

    // (case, the budget the conversation states, how long the hook takes, the state the intent
    // ends in, the message the turn says)
    let rows: [(&str, Option<&str>, &str, &str, &str); 5] = [
        (
            "a hook that answers well inside a stated budget",
            Some("20000"),
            "0",
            "Fulfilled",
            HOOK_REPLY,
        ),
        (
            "a hook that answers with no budget stated at all",
            None,
            "0",
            "Fulfilled",
            HOOK_REPLY,
        ),
        (
            "a hook that runs past the budget the conversation stated",
            Some("1000"),
            LONG_RUN,
            "Failed",
            ON_TIMEOUT,
        ),
        (
            // Another budget past which the same run is abandoned: the bound is the attribute's
            // value, not one span.
            "a hook that runs past a longer stated budget",
            Some("2000"),
            LONG_RUN,
            "Failed",
            ON_TIMEOUT,
        ),
        (
            // A value that is no number of milliseconds bounds nothing, so the service's own
            // budget stands and the hook is awaited.
            "a budget that is no number of milliseconds",
            Some("soon"),
            "0",
            "Fulfilled",
            HOOK_REPLY,
        ),
    ];

    for (index, (case, budget, takes, state, says)) in rows.iter().enumerate() {
        let session = format!("timeout-{index}");
        let seeded = budget.map(|budget| json!({TIMEOUT_ATTRIBUTE: budget}));
        let answer = bot
            .say(
                &router,
                &session,
                Some(json!({SLEEP_ATTRIBUTE: takes})),
                seeded,
            )
            .await;
        assert_eq!(
            (
                answer.status,
                answer.body["sessionState"]["intent"]["state"].as_str(),
                answer.body["messages"][0]["content"].as_str(),
            ),
            (200, Some(*state), Some(*says)),
            "case {case:?}: expected the intent {state} saying {says:?}, got {} {:?}: {}",
            answer.status,
            answer.error_code,
            answer.raw_body
        );
        // ROUND TRIP: the state the abandoned invocation left is the session's own.
        let read = bot.read(&router, &session).await;
        assert_eq!(
            (
                read.status,
                read.body["sessionState"]["intent"]["state"].as_str(),
                read.body["sessionState"]["dialogAction"]["type"].as_str(),
            ),
            (200, Some(*state), Some("Close")),
            "case {case:?}: the turn's own state must read back, got {}",
            read.raw_body
        );
    }
}
