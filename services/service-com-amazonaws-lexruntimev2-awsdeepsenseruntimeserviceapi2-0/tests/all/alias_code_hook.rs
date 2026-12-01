// SPDX-License-Identifier: CC0-1.0

//! Which Lambda function a turn's code hook is, driven end to end over HTTP against a bot the
//! control plane built.
//!
//! The rule, one level above the reported case:
//!
//! > The function a conversation turn invokes belongs to the bot ALIAS the turn was addressed
//! > to, not to the intent: an alias carries one `BotAliasLocaleSettings` per locale and that
//! > setting's `codeHookSpecification` "specifies the Lambda function that should be used in
//! > the locale", while the intent only says — through `dialogCodeHook` and
//! > `fulfillmentCodeHook` — WHETHER one is invoked. So a turn of an intent that enables a
//! > code hook is served by invoking THAT alias's function and applying what it returned,
//! > whichever encoding carried the utterance; a turn addressed through an alias whose
//! > settings name no function is the dialog engine's alone.
//!
//! What this suite can see without AWS Lambda mounted beside this service is the RESOLUTION
//! and the attempt: an alias naming a function nothing holds leaves the turn with none of
//! what the hook was to decide, which is the modelled `DependencyFailedException` (HTTP 424)
//! and not a turn answered as though no hook were configured. That refusal can only be built
//! from an invocation that was issued, so a row that earns it proves the function was
//! resolved off the alias and reached for.
//!
//! The whole leg — the event the turn builds, the function's own run, and the session state
//! and messages it returns — is driven against a real function in
//! `core/router/tests/all/lexv2_runtime_alias_code_hook.rs`, where AWS Lambda is mounted on
//! the same engine.
//!
//! The rows span what the rule generalises over: whether the addressed alias names a
//! function, and which encoding carried the turn (`RecognizeText`'s body and
//! `RecognizeUtterance`'s payload).

use bytes::Bytes;
use serde_json::{json, Value};

use crate::harness::{Emulator, Reply, DRAFT};

/// The locale the bot of this suite is built in.
const LOCALE: &str = "en_US";

/// The intent whose fulfilment is a code hook's, and the utterance that matches it. It
/// declares no slot, so a matching turn has nothing left to elicit and reaches the point the
/// fulfilment hook is invoked at in one turn.
const INTENT: &str = "BrewOrder";
/// See [`INTENT`].
const UTTERANCE: &str = "brew me a bold roast";

/// A function ARN inside the control plane's modelled `LambdaARN` pattern, naming a function
/// nothing created: what a turn through the alias that names it earns is the refusal an
/// invocation that could not be made leaves behind.
const ABSENT_FUNCTION: &str = "arn:aws:lambda:us-east-1:000000000000:function:absent-hook";

/// The text `requestContentType` `RecognizeUtterance` accepts.
const TEXT_REQUEST_CONTENT_TYPE: &str = "text/plain; charset=utf-8";

/// `ReadyForFulfillment`: "the bot has elicited all the slot values for the intent and is
/// ready to fulfill the intent" (`Intent$state`) — where the dialog engine leaves an intent
/// whose fulfilment is somebody else's and whose hook nothing invoked.
const READY_FOR_FULFILLMENT: &str = "ReadyForFulfillment";

/// The bot both rows address: one built `en_US` locale declaring [`INTENT`] with its
/// fulfilment code hook enabled, published as a version, and two aliases of that version —
/// one naming a function, one naming none.
struct Fixture {
    bot_id: String,
    /// The alias whose `en_US` settings name [`ABSENT_FUNCTION`].
    hooked_alias: String,
    /// The alias whose `en_US` settings enable the locale and name no function.
    plain_alias: String,
}

impl Fixture {
    async fn create(emulator: &Emulator) -> Self {
        let bot_id = emulator.create_bot("CodeHookAliasBot").await;
        emulator.create_locale(&bot_id, LOCALE).await;
        // The intent's own `fulfillmentCodeHook` is what says a function is invoked at all:
        // "indicates whether a Lambda function should be invoked to fulfill a specific
        // intent" (`FulfillmentCodeHookSettings$enabled`). It names no function itself.
        let reply = emulator
            .send_control_plane(
                "PUT",
                &format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales/{LOCALE}/intents"),
                Some(json!({
                    "intentName": INTENT,
                    "sampleUtterances": [{"utterance": UTTERANCE}],
                    "fulfillmentCodeHook": {"enabled": true},
                })),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "setup CreateIntent: expected 200, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        emulator.build_locale(&bot_id, LOCALE).await;
        let bot_version = emulator.create_bot_version(&bot_id, &[LOCALE]).await;

        let hooked_alias = create_alias(
            emulator,
            &bot_id,
            "hooked",
            &bot_version,
            Some(ABSENT_FUNCTION),
        )
        .await;
        let plain_alias = create_alias(emulator, &bot_id, "plain", &bot_version, None).await;
        Self {
            bot_id,
            hooked_alias,
            plain_alias,
        }
    }

    fn session_path(&self, alias_id: &str, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{alias_id}/botLocales/{LOCALE}/sessions/{session_id}",
            self.bot_id
        )
    }
}

/// Create an alias of `bot_id` on `bot_version` whose `en_US` settings name `lambda_arn`, or
/// name no function at all, and answer the `botAliasId` the control plane minted.
async fn create_alias(
    emulator: &Emulator,
    bot_id: &str,
    name: &str,
    bot_version: &str,
    lambda_arn: Option<&str>,
) -> String {
    let mut settings = json!({"enabled": true});
    if let Some(lambda_arn) = lambda_arn {
        settings["codeHookSpecification"] = json!({
            "lambdaCodeHook": {
                "lambdaARN": lambda_arn,
                "codeHookInterfaceVersion": "1.0",
            },
        });
    }
    let reply = emulator
        .send_control_plane(
            "PUT",
            &format!("/bots/{bot_id}/botaliases"),
            Some(json!({
                "botAliasName": name,
                "botVersion": bot_version,
                "botAliasLocaleSettings": {LOCALE: settings},
            })),
        )
        .await;
    assert_eq!(
        reply.status,
        202,
        "setup CreateBotAlias {name:?}: expected 202, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    reply
        .json()
        .get("botAliasId")
        .and_then(Value::as_str)
        .expect("CreateBotAlias reports the botAliasId it minted")
        .to_string()
}

/// Which encoding carried the turn. Both are "sends user input to Amazon Lex V2", so both
/// drive the same code-hook leg.
#[derive(Debug, Clone, Copy)]
enum Turn {
    Text,
    Utterance,
}

impl Turn {
    fn name(self) -> &'static str {
        match self {
            Self::Text => "RecognizeText",
            Self::Utterance => "RecognizeUtterance",
        }
    }

    /// Take one turn of [`UTTERANCE`] against the session `path`.
    async fn take(self, emulator: &Emulator, path: &str) -> Reply {
        match self {
            Self::Text => {
                emulator
                    .send("POST", &format!("{path}/text"), Some(json!({"text": UTTERANCE})))
                    .await
            }
            Self::Utterance => {
                emulator
                    .send_raw(
                        "POST",
                        &format!("{path}/utterance"),
                        Bytes::from_static(UTTERANCE.as_bytes()),
                        TEXT_REQUEST_CONTENT_TYPE,
                        &[],
                    )
                    .await
            }
        }
    }
}

/// RULE: the code hook of a turn is resolved off the ADDRESSED ALIAS's settings for the
/// locale, so a turn of an intent that enables one is served by reaching for that function —
/// and a turn through an alias whose settings name none is the dialog engine's alone.
#[tokio::test]
async fn a_turn_reaches_for_the_function_its_alias_names() {
    let emulator = Emulator::new();
    let fixture = Fixture::create(&emulator).await;

    for turn in [Turn::Text, Turn::Utterance] {
        // The alias that NAMES a function: nothing the hook was to decide is known, because
        // the function it names is one nothing holds, so the turn is refused rather than
        // answered with the engine's own half-finished dialog.
        let case = format!("{} through the alias that names a function", turn.name());
        let session = format!("hooked-{}", turn.name());
        let reply = turn
            .take(&emulator, &fixture.session_path(&fixture.hooked_alias, &session))
            .await;
        assert_eq!(
            reply.status,
            424,
            "case {case:?}: expected the modelled dependency failure, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert!(
            reply.error_type().ends_with("DependencyFailedException"),
            "case {case:?}: expected DependencyFailedException, got {:?}",
            reply.error_type()
        );
        assert!(
            reply.error_message().contains(ABSENT_FUNCTION),
            "case {case:?}: expected the refusal to name the function the alias named, got \
             {:?}",
            reply.error_message()
        );

        // The alias that names NONE: the same bot, the same version, the same intent and the
        // same utterance, served by the dialog engine alone — the intent is ready for its
        // caller to fulfil and the bot has nothing authored to say at that step.
        let case = format!("{} through the alias that names no function", turn.name());
        let session = format!("plain-{}", turn.name());
        let path = fixture.session_path(&fixture.plain_alias, &session);
        let reply = turn.take(&emulator, &path).await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected the turn to be served, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let state = match turn {
            // `RecognizeUtterance` answers its structured members as gzipped, base64-encoded
            // headers rather than in the body.
            Turn::Text => reply.json().get("sessionState").cloned().unwrap_or(Value::Null),
            Turn::Utterance => reply
                .lex_header("x-amz-lex-session-state")
                .unwrap_or(Value::Null),
        };
        assert_eq!(
            (
                state.pointer("/intent/name").and_then(Value::as_str),
                state.pointer("/intent/state").and_then(Value::as_str),
            ),
            (Some(INTENT), Some(READY_FOR_FULFILLMENT)),
            "case {case:?}: expected the dialog engine's own close, got {state:?}"
        );

        // And the session the turn left behind carries that same dialog, so what the read
        // reports is what the turn stored.
        let read = emulator.send("GET", &path, None).await;
        assert_eq!(
            (
                read.status,
                read.json()
                    .pointer("/sessionState/intent/state")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            ),
            (200, READY_FOR_FULFILLMENT.to_string()),
            "case {case:?}: expected the stored session to report the same dialog, got {:?}",
            String::from_utf8_lossy(&read.body)
        );
    }
}
