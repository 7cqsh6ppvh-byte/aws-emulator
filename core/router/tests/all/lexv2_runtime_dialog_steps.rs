// SPDX-License-Identifier: CC0-1.0

//! The STEPS one Lex V2 conversation turn takes, across the three services that own them: the
//! Lex Models V2 control plane holds the bot whose steps they are, Lambda runs the code hook a
//! step invokes, and the Lex Runtime V2 data plane takes the turn.
//!
//! The rules under test, each one level above the case that reported it:
//!
//! 1. A slot authored with `multipleValuesSetting.allowMultipleValues` "may return more than
//!    one value in a response", so the values heard for it are held as a `List` of `Scalar`
//!    values — whatever their number, one included — while a slot of the same intent authored
//!    without it stays the one `Scalar` value it may hold
//!    (`smithy_query(query="shape",shape="Shape")` on the runtime's model: Scalar | List |
//!    Composite).
//! 2. How many values a slot holds is the bot author's decision and not a function's: a slot a
//!    code hook returns shaped as a `List` for a slot that can hold only one value is kept as
//!    that one value.
//! 3. An intent that authors an `intentConfirmationSetting` is CONFIRMED before it is
//!    fulfilled: once every required slot has a value the turn ends on `ConfirmIntent` with
//!    that setting's prompt, an answer of yes records `Confirmed` and the dialog goes on to be
//!    fulfilled, an answer of no records `Denied` and plays the declination response, and an
//!    answer that is neither asks the question again while its `maxRetries` allows another ask
//!    (`smithy_query(query="shape",shape="ConfirmationState")`: Confirmed | Denied | None).
//! 4. The intent's `postFulfillmentStatusSpecification` plays for the OUTCOME the fulfilment
//!    reached: the success response for an intent left fulfilled or ready to fulfil, the
//!    failure response for one left failed, and nothing at all while the dialog has not
//!    reached fulfilment. A fulfilment code hook the bot turned off runs no function and is
//!    still a fulfilment that succeeded, while a function that answered with messages of its
//!    own has already said what the turn says.
//! 5. A dialog code hook that answers `Delegate` — "the next action is determined by Amazon
//!    Lex V2" (`DialogAction$type`) — hands the next step back, so the dialog engine decides it
//!    again over the state the function left and carries the turn on into the fulfilment pass;
//!    and the event's `proposedNextState` carries Lex's own plan only while there IS a step
//!    left to propose.
//! 6. Every turn of a session is taken the same way: a later utterance re-resolves the matched
//!    intent and invokes the code hooks it enables, reading the session's stored attributes
//!    when the request carries no dialog state of its own.
//!
//! Only these three services together can show any of it: the steps are the control plane's
//! records, the function's run is Lambda's, and the turn is the runtime's.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_lexruntimev2_awsdeepsenseruntimeserviceapi2_0 as runtime;
use smithy_server_runtime::MultiServiceRouter;

use crate::lex_signing_name_routing::{dispatch, Answer, ROLE_ARN};

/// The working copy every locale is authored in (`CreateIntent`'s `botVersion` label is
/// `@pattern(^DRAFT$)`).
const DRAFT: &str = "DRAFT";

/// The locale every bot here is built in.
const LOCALE: &str = "en_US";

/// The version of the request-response an alias asks its function to be invoked with
/// (`LambdaCodeHook$codeHookInterfaceVersion`, len 1..5).
const CODE_HOOK_INTERFACE_VERSION: &str = "1.0";

/// A slot type Amazon Lex supplies, so a fixture needs none of its own: what the user says for
/// a slot of this type stands as the value it heard.
const BUILT_IN_SLOT_TYPE: &str = "AMAZON.AlphaNumeric";

/// How long a wait for something another service's CLOCK owes keeps looking, and how often it
/// looks again. Generous: every transition waited for here is due in well under a second, and
/// each loop ends as soon as the condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it for the binary:
/// both Lex V2 planes, Lambda, and the IAM and CloudFormation the shared function-deploying
/// helper drives.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite signs nothing: the `Authorization` header carries only the credential scope,
    // which is where a service reads the caller's access key id and Region from.
    router.set_request_authentication(false);
    router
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

/// One intent to author in a fixture locale: the `CreateIntent` body, and the `CreateSlot`
/// bodies of the slots it elicits, in the order its `slotPriorities` elicits them.
struct Authored {
    intent: Value,
    slots: Vec<Value>,
}

impl Authored {
    /// An intent with no slots.
    fn plain(intent: Value) -> Self {
        Self {
            intent,
            slots: Vec::new(),
        }
    }
}

/// The bot one test talks to: one built `en_US` locale, published as a version, addressed
/// through an alias whose locale settings name the function the turns invoke.
struct Fixture {
    bot_id: String,
    alias_id: String,
}

impl Fixture {
    /// Author `intents` in a new bot's `en_US` locale, build it, publish it and address it
    /// through an alias naming `lambda_arn` — the whole sequence a client drives.
    async fn create(
        router: &MultiServiceRouter,
        bot_name: &str,
        lambda_arn: Option<&str>,
        intents: Vec<Authored>,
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

        let intents_uri = format!("{locales}/{LOCALE}/intents");
        for authored in intents {
            author_intent(router, &intents_uri, authored).await;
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
        // locale reports the status a turn can be served against rather than sleeping a span
        // on that service's behalf.
        let deadline = Instant::now() + BUDGET;
        let described = loop {
            let answer = dispatch(router, "GET", &format!("{locales}/{LOCALE}"), "").await;
            // Both outcomes of a build are terminal, so the look stops at either
            // rather than waiting out the budget on a locale that will not build.
            let status = answer.body["botLocaleStatus"].as_str().unwrap_or_default();
            if status == "Built" || status == "Failed" || Instant::now() >= deadline {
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
            &json!({"botVersionLocaleSpecification": {LOCALE: {"sourceBotVersion": DRAFT}}}),
            202,
        )
        .await;
        let bot_version = published["botVersion"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("setup CreateBotVersion must assign a version, got {published}")
            })
            .to_string();

        // "Determines whether the locale is enabled for the bot"
        // (`BotAliasLocaleSettings$enabled`), and the `codeHookSpecification` "specifies the
        // Lambda function that should be used in the locale" — which is where the function a
        // turn invokes comes from.
        let mut settings = json!({"enabled": true});
        if let Some(lambda_arn) = lambda_arn {
            settings["codeHookSpecification"] = json!({
                "lambdaCodeHook": {
                    "lambdaARN": lambda_arn,
                    "codeHookInterfaceVersion": CODE_HOOK_INTERFACE_VERSION,
                },
            });
        }
        let alias = lex_ok(
            router,
            "CreateBotAlias",
            "PUT",
            &format!("/bots/{bot_id}/botaliases"),
            &json!({
                "botAliasName": "live",
                "botVersion": bot_version,
                "botAliasLocaleSettings": {LOCALE: settings},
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

    /// Take one turn of `text` on the session `session_id`, with the dialog state `state` where
    /// a case carries one.
    async fn say(
        &self,
        router: &MultiServiceRouter,
        case: &str,
        session_id: &str,
        text: &str,
        state: Option<Value>,
    ) -> Value {
        let mut body = json!({"text": text});
        if let Some(state) = state {
            body["sessionState"] = state;
        }
        let answer = dispatch(
            router,
            "POST",
            &format!("{}/text", self.session_path(session_id)),
            &body.to_string(),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the turn {text:?} must be served, got {} {:?}: {}",
            answer.status, answer.error_code, answer.raw_body
        );
        answer.body
    }
}

/// Author one intent and the slots it elicits, then order those slots with the `UpdateIntent`
/// a build requires: "every slot of the intent appears in `slotPriorities`".
///
/// An intent that already exists in the locale — the fallback intent Amazon Lex adds to every
/// locale as it creates it — is UPDATED rather than created, so a fixture may author settings
/// on it the way a client does.
async fn author_intent(router: &MultiServiceRouter, intents_uri: &str, authored: Authored) {
    let name = authored.intent["intentName"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let existing = lex_ok(
        router,
        &format!("ListIntents for {name}"),
        "POST",
        intents_uri,
        &json!({}),
        200,
    )
    .await;
    let declared = existing["intentSummaries"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|summary| summary["intentName"].as_str() == Some(name.as_str()))
        .and_then(|summary| summary["intentId"].as_str().map(str::to_string));

    let intent_id = match declared {
        Some(intent_id) => intent_id,
        None => {
            let created = lex_ok(
                router,
                &format!("CreateIntent {name}"),
                "PUT",
                intents_uri,
                &authored.intent,
                200,
            )
            .await;
            created["intentId"]
                .as_str()
                .unwrap_or_else(|| panic!("setup CreateIntent must mint an intentId, {created}"))
                .to_string()
        }
    };

    let mut priorities: Vec<Value> = Vec::new();
    for (position, slot) in authored.slots.iter().enumerate() {
        let created = lex_ok(
            router,
            &format!("CreateSlot in {name}"),
            "PUT",
            &format!("{intents_uri}/{intent_id}/slots"),
            slot,
            200,
        )
        .await;
        let slot_id = created["slotId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateSlot must mint a slotId, got {created}"))
            .to_string();
        priorities.push(json!({"priority": position + 1, "slotId": slot_id}));
    }

    // `UpdateIntent` REPLACES the intent, so everything authored above is sent again with the
    // priorities beside it.
    let mut update = authored.intent.clone();
    if !priorities.is_empty() {
        update["slotPriorities"] = Value::Array(priorities);
    }
    lex_ok(
        router,
        &format!("UpdateIntent {name}"),
        "PUT",
        &format!("{intents_uri}/{intent_id}"),
        &update,
        200,
    )
    .await;
}

/// One authored message, as a prompt or a response spells it.
fn message(text: &str) -> Value {
    json!({"messageGroups": [{"message": {"plainTextMessage": {"value": text}}}]})
}

/// One authored prompt: the question, and how many times it may be asked again.
fn prompt(text: &str, max_retries: u32) -> Value {
    let mut prompt = message(text);
    prompt["maxRetries"] = json!(max_retries);
    prompt
}

/// The `PlainText` contents of a turn's messages, in the order it sent them — the empty list
/// for a turn that sent none, which this service answers by leaving the member out.
fn said(turn: &Value) -> Vec<String> {
    turn["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|message| message["content"].as_str().map(str::to_string))
        .collect()
}

/// The slot `name` of the intent a turn reports, or `Value::Null` for one it reports as the
/// documented `null`.
fn slot(turn: &Value, name: &str) -> Value {
    turn["sessionState"]["intent"]["slots"][name].clone()
}

/// The handler of the function the first test's bot invokes: it reports the SHAPE of every slot
/// it was handed, and hands one single-valued slot back as a list of values.
fn shape_reporting_handler(single_valued: &str, reply_value: &str) -> String {
    format!(
        r#"
import json


def handler(event, context):
    intent = event["sessionState"]["intent"]
    slots = intent.get("slots") or {{}}
    seen = {{}}
    for name, slot in slots.items():
        if slot is None:
            seen[name] = None
            continue
        seen[name] = {{
            "shape": slot.get("shape"),
            "value": (slot.get("value") or {{}}).get("interpretedValue"),
            "values": [
                (entry.get("value") or {{}}).get("interpretedValue")
                for entry in (slot.get("values") or [])
            ],
        }}
    # A LIST-shaped answer for a slot the bot authored as single-valued: how many values a
    # slot holds is the bot's decision, so Amazon Lex V2 keeps the one value of it.
    returned = dict(slots)
    returned["{single_valued}"] = {{
        "shape": "List",
        "value": {{"interpretedValue": "{reply_value}"}},
        "values": [{{"shape": "Scalar", "value": {{"interpretedValue": "{reply_value}"}}}}],
    }}
    return {{
        "sessionState": {{
            "dialogAction": {{"type": "Close"}},
            "intent": {{
                "name": intent["name"],
                "state": "Fulfilled",
                "slots": returned,
            }},
        }},
        "messages": [{{"contentType": "PlainText", "content": json.dumps(seen, sort_keys=True)}}],
    }}
"#
    )
}

/// RULE 1 and 2: the values heard for a multi-valued slot are held as a `List` of `Scalar`
/// values, whatever their number, while a single-valued slot of the same intent holds the one
/// value it may hold — in the turn's own session state and in the event the code hook is
/// handed; and a `List` a function returns for a single-valued slot is kept as that one value.
#[tokio::test]
async fn a_multi_valued_slot_is_held_as_a_list_of_the_values_heard_for_it() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-shape-hook",
        &shape_reporting_handler("Base", "rowboat"),
    )
    .await;
    let fixture = Fixture::create(
        &router,
        "ShapeBot",
        Some(&function),
        vec![Authored {
            intent: json!({
                "intentName": "OrderFlatbread",
                "sampleUtterances": [
                    {"utterance": "I want a {Base} flatbread with {Toppings}"},
                    {"utterance": "a flatbread please"},
                ],
                "fulfillmentCodeHook": {"enabled": true},
            }),
            slots: vec![
                json!({
                    "slotName": "Base",
                    "slotTypeId": BUILT_IN_SLOT_TYPE,
                    "valueElicitationSetting": {
                        "slotConstraint": "Required",
                        "promptSpecification": prompt("Which base?", 2),
                    },
                }),
                json!({
                    "slotName": "Toppings",
                    "slotTypeId": BUILT_IN_SLOT_TYPE,
                    // "Indicates whether a slot can return multiple values": the one setting
                    // that makes this slot's arity differ from its sibling's.
                    "multipleValuesSetting": {"allowMultipleValues": true},
                    "valueElicitationSetting": {
                        "slotConstraint": "Required",
                        "promptSpecification": prompt("Which toppings?", 2),
                    },
                }),
            ],
        }],
    )
    .await;

    // The rows differ along the NUMBER of values the multi-valued slot is given, the way the
    // utterance lists them (joined by the conjunction, separated by a comma, or alone) and the
    // step they arrive at — the words of one utterance that named the intent, or the answer to
    // the slot's own prompt. None of it may change the SHAPE the slot is held under.
    let rows: [(&str, Vec<&str>, Vec<&str>); 3] = [
        (
            "two values joined by the conjunction, in the utterance that named the intent",
            vec!["I want a thin flatbread with olive and mushroom"],
            vec!["olive", "mushroom"],
        ),
        (
            "three values, two of them separated by a comma, answering the slot's prompt",
            vec!["a flatbread please", "thick", "basil, onion and olive"],
            vec!["basil", "onion", "olive"],
        ),
        (
            "one value alone, which is still a list of values",
            vec!["I want a thin flatbread with basil"],
            vec!["basil"],
        ),
    ];

    for (index, (case, utterances, expected)) in rows.iter().enumerate() {
        let session = format!("shapes-{index}");
        let mut turn = Value::Null;
        for utterance in utterances {
            turn = fixture.say(&router, case, &session, utterance, None).await;
        }

        // What the EVENT handed the function, which is what the function reported back: the
        // multi-valued slot as a list of the values heard for it, each one a scalar value of
        // its own, and its sibling as the one value it may hold.
        let reported = said(&turn);
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: expected the function's one report, got {reported:?}"
        );
        let seen: Value = serde_json::from_str(&reported[0]).unwrap_or_else(|error| {
            panic!("case {case:?}: the hook's report must be JSON ({error}): {reported:?}")
        });
        assert_eq!(
            seen["Toppings"]["shape"].as_str(),
            Some("List"),
            "case {case:?}: the multi-valued slot reaches the hook as a List, got {seen}"
        );
        let heard: Vec<&str> = seen["Toppings"]["values"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(
            heard, *expected,
            "case {case:?}: expected the values heard for the slot, got {seen}"
        );
        assert_eq!(
            seen["Base"]["shape"].as_str(),
            Some("Scalar"),
            "case {case:?}: the single-valued slot of the same intent stays Scalar, got {seen}"
        );

        // And what the TURN reports for the same two slots, read back through the session the
        // turn left behind: the hook answered the single-valued slot with a List, and what the
        // bot authored for it is one value, so one value is what it holds.
        let read = dispatch(&router, "GET", &fixture.session_path(&session), "").await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the session must read back, got {} {:?}: {}",
            read.status, read.error_code, read.raw_body
        );
        for (door, state) in [("the turn", &turn), ("GetSession", &read.body)] {
            let base = slot(state, "Base");
            assert_eq!(
                (
                    base["value"]["interpretedValue"].as_str(),
                    base["shape"].clone(),
                    base["values"].clone(),
                ),
                (Some("rowboat"), Value::Null, Value::Null),
                "case {case:?} at {door}: a List reply for a single-valued slot keeps the one \
                 value, got {base}"
            );
            let toppings = slot(state, "Toppings");
            let held: Vec<&str> = toppings["values"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| entry["value"]["interpretedValue"].as_str())
                .collect();
            assert_eq!(
                (toppings["shape"].as_str(), held),
                (Some("List"), expected.clone()),
                "case {case:?} at {door}: the multi-valued slot holds its values as a list, \
                 got {toppings}"
            );
        }
    }

    // The values one slot accumulates are BOUNDED: the words of a turn are the
    // caller's, so a conversation cannot grow a slot without limit. An utterance naming
    // more values than the slot may hold leaves it holding the ones heard first.
    let over = runtime::state::nlu::MAX_SLOT_VALUES + 10;
    let listed = (1..=over)
        .map(|value| format!("t{value}"))
        .collect::<Vec<String>>()
        .join(", ");
    let case = "an utterance naming more values than one slot may hold";
    let session = "shapes-bounded";
    fixture
        .say(&router, case, session, "a flatbread please", None)
        .await;
    fixture.say(&router, case, session, "thin", None).await;
    let turn = fixture.say(&router, case, session, &listed, None).await;
    let held = slot(&turn, "Toppings")["values"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        held,
        runtime::state::nlu::MAX_SLOT_VALUES,
        "case {case:?}: expected the slot to hold the {} values it may and no more, got {turn}",
        runtime::state::nlu::MAX_SLOT_VALUES
    );
}

/// The intent whose confirmation the second test drives, and what that setting authors.
const CONFIRMED_INTENT: &str = "BookDesk";
/// See [`CONFIRMED_INTENT`].
const CONFIRMATION_PROMPT: &str = "Shall I book the desk?";
/// See [`CONFIRMED_INTENT`].
const DECLINATION_RESPONSE: &str = "No desk booked.";
/// See [`CONFIRMED_INTENT`].
const CLOSING_RESPONSE: &str = "Your desk is booked.";

/// RULE 3: an intent that authors an `intentConfirmationSetting` is confirmed before it is
/// fulfilled — the turn asks, an answer of yes confirms it and fulfils the dialog, an answer of
/// no declines it and plays the declination response, and an answer that is neither asks again.
#[tokio::test]
async fn an_intent_with_a_confirmation_setting_asks_before_it_is_fulfilled() {
    let router = build_router();
    let fixture = Fixture::create(
        &router,
        "ConfirmBot",
        None,
        vec![Authored::plain(json!({
            "intentName": CONFIRMED_INTENT,
            "sampleUtterances": [{"utterance": "book me a desk"}],
            "intentConfirmationSetting": {
                "promptSpecification": prompt(CONFIRMATION_PROMPT, 1),
                "declinationResponse": message(DECLINATION_RESPONSE),
            },
            "intentClosingSetting": {"closingResponse": message(CLOSING_RESPONSE)},
        }))],
    )
    .await;

    // The rows span the answers the question takes: the words of yes and of no, in more than
    // one form each, and words that are neither — which is what the retry is for.
    let rows: [(&str, &str, &str, &str, Vec<&str>); 6] = [
        (
            "a plain yes",
            "yes",
            "Close",
            "Fulfilled",
            vec![CLOSING_RESPONSE],
        ),
        (
            "another word for yes",
            "sure",
            "Close",
            "Fulfilled",
            vec![CLOSING_RESPONSE],
        ),
        (
            "a plain no",
            "no",
            "Close",
            "Failed",
            vec![DECLINATION_RESPONSE],
        ),
        (
            "another word for no",
            "nope",
            "Close",
            "Failed",
            vec![DECLINATION_RESPONSE],
        ),
        (
            "an answer that is neither, which asks the question again",
            "the weather in Reykjavik",
            "ConfirmIntent",
            "InProgress",
            vec![CONFIRMATION_PROMPT],
        ),
        (
            "an answer of yes inside a sentence",
            "yes please",
            "Close",
            "Fulfilled",
            vec![CLOSING_RESPONSE],
        ),
    ];

    for (index, (case, answer, step, intent_state, owed)) in rows.iter().enumerate() {
        let session = format!("confirm-{index}");
        // The intent declares no slot, so the opening turn has nothing left to elicit and the
        // confirmation is the step it reaches.
        let opening = fixture
            .say(&router, case, &session, "book me a desk", None)
            .await;
        assert_eq!(
            (
                opening["sessionState"]["dialogAction"]["type"].as_str(),
                opening["sessionState"]["intent"]["state"].as_str(),
                opening["sessionState"]["intent"]["confirmationState"].as_str(),
                said(&opening),
            ),
            (
                Some("ConfirmIntent"),
                Some("InProgress"),
                Some("None"),
                vec![CONFIRMATION_PROMPT.to_string()],
            ),
            "case {case:?}: the opening turn must ask the intent's own question, got {opening}"
        );

        let answered = fixture.say(&router, case, &session, answer, None).await;
        let expected_confirmation = match *intent_state {
            "Fulfilled" => "Confirmed",
            "Failed" => "Denied",
            _ => "None",
        };
        assert_eq!(
            (
                answered["sessionState"]["dialogAction"]["type"].as_str(),
                answered["sessionState"]["intent"]["state"].as_str(),
                answered["sessionState"]["intent"]["confirmationState"].as_str(),
                said(&answered),
            ),
            (
                Some(*step),
                Some(*intent_state),
                Some(expected_confirmation),
                owed.iter().map(|text| (*text).to_string()).collect(),
            ),
            "case {case:?}: the answer {answer:?} must reach {step}/{intent_state}, got \
             {answered}"
        );

        // ROUND TRIP: what the turn reports is what the session holds.
        let read = dispatch(&router, "GET", &fixture.session_path(&session), "").await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the session must read back, got {} {:?}: {}",
            read.status, read.error_code, read.raw_body
        );
        assert_eq!(
            (
                read.body["sessionState"]["intent"]["state"].as_str(),
                read.body["sessionState"]["intent"]["confirmationState"].as_str(),
            ),
            (Some(*intent_state), Some(expected_confirmation)),
            "case {case:?}: the stored dialog must be the one the turn reported, got {}",
            read.body
        );
    }

    // The retries the question allows are BOUNDED by its own `maxRetries`, which is one here:
    // a second unreadable answer has used up the asks, so the dialog fails rather than asking
    // a third time.
    let session = "confirm-retries";
    fixture
        .say(&router, "the asks a question may make", session, "book me a desk", None)
        .await;
    let retried = fixture
        .say(&router, "the asks a question may make", session, "mushrooms", None)
        .await;
    assert_eq!(
        retried["sessionState"]["dialogAction"]["type"].as_str(),
        Some("ConfirmIntent"),
        "the first retry is one the prompt's maxRetries allows, got {retried}"
    );
    let spent = fixture
        .say(&router, "the asks a question may make", session, "mushrooms", None)
        .await;
    assert_eq!(
        (
            spent["sessionState"]["dialogAction"]["type"].as_str(),
            spent["sessionState"]["intent"]["state"].as_str(),
        ),
        (Some("Close"), Some("Failed")),
        "a question that has been asked all its maxRetries allow ends the dialog, got {spent}"
    );
}

/// The intents the third test drives, each differing only in what its fulfilment does.
const FUNCTION_INTENT: &str = "WaterPlants";
/// See [`FUNCTION_INTENT`].
const DISABLED_INTENT: &str = "TellJoke";
/// See [`FUNCTION_INTENT`].
const FAILING_INTENT: &str = "LookUpBalance";
/// The success response each of the three intents authors, and the failure response.
const SUCCESS_RESPONSE: &str = "That went through.";
/// See [`SUCCESS_RESPONSE`].
const FAILURE_RESPONSE: &str = "That did not go through.";

/// The handler the third test's bot invokes: it closes the intent it was handed in the state
/// that intent's name asks for, and says something of its own for only one of them.
fn fulfilment_handler() -> String {
    format!(
        r#"
import json


def handler(event, context):
    name = event["sessionState"]["intent"]["name"]
    state = "Failed" if name == "{FAILING_INTENT}" else "Fulfilled"
    answer = {{
        "sessionState": {{
            "dialogAction": {{"type": "Close"}},
            "intent": {{"name": name, "state": state}},
        }},
    }}
    if name == "{FUNCTION_INTENT}":
        answer["messages"] = [
            {{"contentType": "PlainText", "content": "function fulfilled " + name}}
        ]
    return answer
"#
    )
}

/// RULE 4: the intent's `postFulfillmentStatusSpecification` plays for the outcome its
/// fulfilment reached — the success response where it succeeded, the failure response where it
/// failed, nothing where the function has already said what the turn says, and the success
/// response with no function invoked at all where the bot turned the fulfilment hook off.
#[tokio::test]
async fn the_fulfilment_response_plays_for_the_outcome_the_turn_reached() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-fulfilment-hook",
        &fulfilment_handler(),
    )
    .await;
    // The same `postFulfillmentStatusSpecification` on every intent, so what differs between
    // the rows is only the outcome the fulfilment reached.
    let post_fulfillment = json!({
        "successResponse": message(SUCCESS_RESPONSE),
        "failureResponse": message(FAILURE_RESPONSE),
    });
    let intents = vec![
        Authored::plain(json!({
            "intentName": FUNCTION_INTENT,
            "sampleUtterances": [{"utterance": "water the plants"}],
            "fulfillmentCodeHook": {
                "enabled": true,
                "postFulfillmentStatusSpecification": post_fulfillment,
            },
        })),
        Authored::plain(json!({
            "intentName": FAILING_INTENT,
            "sampleUtterances": [{"utterance": "look up my balance"}],
            "fulfillmentCodeHook": {
                "enabled": true,
                "postFulfillmentStatusSpecification": post_fulfillment,
            },
        })),
        Authored::plain(json!({
            "intentName": DISABLED_INTENT,
            "sampleUtterances": [{"utterance": "tell me a joke"}],
            // "Determines whether the fulfillment code hook is used": a hook the bot turned
            // off invokes no function, and the fulfilment nobody had to perform did not fail.
            "fulfillmentCodeHook": {
                "enabled": true,
                "active": false,
                "postFulfillmentStatusSpecification": post_fulfillment,
            },
        })),
    ];
    let fixture = Fixture::create(&router, "FulfilBot", Some(&function), intents).await;

    // (case, utterance, the intent it matches, the state its fulfilment left it in, what the
    //  turn says)
    let rows: [(&str, &str, &str, &str, Vec<String>); 3] = [
        (
            "a function that said something of its own",
            "water the plants",
            FUNCTION_INTENT,
            "Fulfilled",
            vec![format!("function fulfilled {FUNCTION_INTENT}")],
        ),
        (
            "a function that failed the intent and said nothing",
            "look up my balance",
            FAILING_INTENT,
            "Failed",
            vec![FAILURE_RESPONSE.to_string()],
        ),
        (
            "an intent whose fulfilment hook the bot turned off",
            "tell me a joke",
            DISABLED_INTENT,
            "ReadyForFulfillment",
            vec![SUCCESS_RESPONSE.to_string()],
        ),
    ];

    for (index, (case, utterance, intent, intent_state, owed)) in rows.iter().enumerate() {
        let turn = fixture
            .say(&router, case, &format!("fulfil-{index}"), utterance, None)
            .await;
        assert_eq!(
            (
                turn["sessionState"]["intent"]["name"].as_str(),
                turn["sessionState"]["intent"]["state"].as_str(),
                said(&turn),
            ),
            (Some(*intent), Some(*intent_state), owed.clone()),
            "case {case:?}: expected {intent}/{intent_state} saying {owed:?}, got {turn}"
        );
    }
}

/// The handler the fourth test's bot invokes: it hands every step back to Amazon Lex V2 and
/// logs what it was asked, so the trail of its invocations is the turn's own record.
fn delegating_handler() -> String {
    r#"
import json


def handler(event, context):
    state = event["sessionState"]
    attributes = dict(state.get("sessionAttributes") or {})
    trail = json.loads(attributes.get("trail", "[]"))
    proposal = event.get("proposedNextState")
    step = ""
    if proposal is not None:
        action = proposal.get("dialogAction") or {}
        step = "{}:{}".format(action.get("type", ""), action.get("slotToElicit") or "")
    trail.append("{}|{}".format(event["invocationSource"], step))
    attributes["trail"] = json.dumps(trail)
    return {
        "sessionState": {
            "dialogAction": {"type": "Delegate"},
            "intent": state["intent"],
            "sessionAttributes": attributes,
        },
    }
"#
    .to_string()
}

/// RULE 5: a dialog hook that delegates hands the next step back, so the engine decides it
/// again and carries a filled, delegated dialog into the fulfilment pass — and the proposal the
/// event carries is Lex's own plan, present only while there is a step left to propose.
#[tokio::test]
async fn a_delegating_dialog_hook_is_shown_a_proposal_only_while_there_is_one() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-delegate-hook",
        &delegating_handler(),
    )
    .await;
    let fixture = Fixture::create(
        &router,
        "DelegateBot",
        Some(&function),
        vec![Authored {
            intent: json!({
                "intentName": "SetSpeed",
                "sampleUtterances": [{"utterance": "set the speed"}],
                "dialogCodeHook": {"enabled": true},
                "fulfillmentCodeHook": {"enabled": true},
            }),
            slots: vec![json!({
                "slotName": "Speed",
                "slotTypeId": BUILT_IN_SLOT_TYPE,
                "valueElicitationSetting": {
                    "slotConstraint": "Required",
                    "promptSpecification": prompt("How fast?", 2),
                },
            })],
        }],
    )
    .await;

    let session = "delegated";
    let opening = fixture
        .say(&router, "the opening turn", session, "set the speed", None)
        .await;
    assert_eq!(
        (
            opening["sessionState"]["dialogAction"]["type"].as_str(),
            opening["sessionState"]["dialogAction"]["slotToElicit"].as_str(),
        ),
        (Some("ElicitSlot"), Some("Speed")),
        "the delegated opening turn must take the step the engine proposed, got {opening}"
    );
    let trail = |turn: &Value| -> Vec<String> {
        let raw = turn["sessionState"]["sessionAttributes"]["trail"]
            .as_str()
            .unwrap_or_else(|| panic!("the hook must record its trail, got {turn}"))
            .to_string();
        serde_json::from_str(&raw).unwrap_or_else(|error| {
            panic!("the trail must be the JSON list the hook wrote ({error}): {raw}")
        })
    };
    assert_eq!(
        trail(&opening),
        vec!["DialogCodeHook|ElicitSlot:Speed".to_string()],
        "the dialog pass of a turn with a step left is shown that step, got {opening}"
    );

    // The answer fills the slot, so the engine has nothing left to propose — and the dialog
    // the function delegated goes on into its fulfilment pass inside the same turn.
    let answered = fixture
        .say(&router, "the turn that fills the slot", session, "fast", None)
        .await;
    assert_eq!(
        trail(&answered),
        vec![
            "DialogCodeHook|ElicitSlot:Speed".to_string(),
            "DialogCodeHook|".to_string(),
            "FulfillmentCodeHook|".to_string(),
        ],
        "a filled, delegated dialog is carried into the fulfilment pass, with no proposal \
         where the engine has none, got {answered}"
    );
    assert_eq!(
        (
            answered["sessionState"]["dialogAction"]["type"].as_str(),
            answered["sessionState"]["intent"]["state"].as_str(),
            slot(&answered, "Speed")["value"]["interpretedValue"].as_str(),
        ),
        (Some("Close"), Some("ReadyForFulfillment"), Some("fast")),
        "the delegated turn ends on the step the engine decided over the filled slot, got \
         {answered}"
    );
}

/// The ticket the fifth test's session carries, and the handler that reads it back.
const TICKET: &str = "T-4711";

/// See [`TICKET`].
fn ticket_handler() -> String {
    r#"
import json


def handler(event, context):
    state = event["sessionState"]
    attributes = state.get("sessionAttributes") or {}
    intent = state["intent"]
    report = "{}|{}|{}".format(
        event["invocationSource"], intent["name"], attributes.get("ticket", "")
    )
    return {
        "sessionState": {
            "dialogAction": {"type": "Close"},
            "intent": {"name": intent["name"], "state": "Fulfilled"},
        },
        "messages": [{"contentType": "PlainText", "content": report}],
    }
"#
    .to_string()
}

/// RULE 6: every turn of a session is taken the same way — a later utterance re-resolves the
/// matched intent and invokes the code hooks it enables, reading the attributes the session
/// holds when the request carries no dialog state of its own.
#[tokio::test]
async fn a_later_turn_of_a_session_invokes_the_matched_intents_hooks_again() {
    let router = build_router();
    let function = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-ticket-hook",
        &ticket_handler(),
    )
    .await;
    // The fallback intent Amazon Lex adds to every locale, with its fulfilment handed to the
    // function: an utterance the locale matches nothing of is the intent Amazon Lex invokes
    // "when it can't determine another intent to invoke", so every turn below reaches it.
    let fixture = Fixture::create(
        &router,
        "TicketBot",
        Some(&function),
        vec![
            Authored::plain(json!({
                "intentName": "FallbackIntent",
                "parentIntentSignature": "AMAZON.FallbackIntent",
                "fulfillmentCodeHook": {"enabled": true},
            })),
            // "A locale must have at least one custom intent with a valid utterance" for the
            // control plane to build it: this is that intent, and nothing the turns below say
            // matches its utterance.
            Authored::plain(json!({
                "intentName": "SayHello",
                "sampleUtterances": [{"utterance": "hello there"}],
            })),
        ],
    )
    .await;

    let session = "ticketed";
    let expected = format!("FulfillmentCodeHook|FallbackIntent|{TICKET}");
    let first = fixture
        .say(
            &router,
            "the first turn of the session, which carries the ticket",
            session,
            "something nothing matches",
            Some(json!({"sessionAttributes": {"ticket": TICKET}})),
        )
        .await;
    assert_eq!(
        said(&first),
        vec![expected.clone()],
        "the first turn must be fulfilled by the hook, got {first}"
    );

    // The second turn carries NO dialog state at all: the attributes the hook reads are the
    // session's own, and the intent it is invoked for is re-resolved for this turn.
    let second = fixture
        .say(
            &router,
            "a later turn of the same session, carrying no dialog state",
            session,
            "something else nothing matches",
            None,
        )
        .await;
    assert_eq!(
        said(&second),
        vec![expected],
        "a later turn of the session must invoke the matched intent's hook again, got {second}"
    );
}
