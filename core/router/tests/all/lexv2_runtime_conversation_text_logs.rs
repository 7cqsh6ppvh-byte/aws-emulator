// SPDX-License-Identifier: CC0-1.0

//! The CONVERSATION TEXT LOG a Lex V2 turn appends, across the three services that
//! own the three halves of it: the Lex Models V2 control plane holds the bot, the
//! obfuscation setting of its slots and the alias that points at a destination,
//! the Lex Runtime V2 data plane takes the turn, and CloudWatch Logs holds what
//! was written.
//!
//! RULES:
//!
//! 1. With an alias's `conversationLogSettings.textLogSettings` ENABLED against a
//!    CloudWatch Logs destination — "determines whether conversation logs should
//!    be stored for an alias" — EVERY turn of a conversation held through that
//!    alias appends its own record to the group the destination names, in a stream
//!    whose name begins with the configured `logPrefix` ("the prefix of the log
//!    stream name within the log group that you specified"). An alias whose
//!    setting is off appends nothing.
//! 2. `obfuscationSetting` "determines whether Amazon Lex obscures slot values in
//!    conversation logs": a slot marked `DefaultObfuscation` is MASKED in the
//!    logged copy — the value and the words the user said for it — while the turn
//!    itself, and therefore everything the runtime hands a client or a code hook,
//!    carries it in clear. A slot the bot did not mark is logged as it stands.
//!
//! Only these three services together can show it: the setting is the control
//! plane's, the write is the runtime's, and what landed is CloudWatch Logs' own
//! `DescribeLogStreams` / `GetLogEvents` answer. The masking itself is pinned in
//! the runtime crate (`state::conversation_log`'s unit tests).
//!
//! The rows span what the rule generalises over: two aliases of one bot (one
//! logging, one not), two slots of one intent (one obfuscated, one not), and every
//! turn of the conversation rather than one of them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_metric_stream_exports_to_s3::send;
use crate::lex_signing_name_routing::{dispatch, Answer, ROLE_ARN};

/// The working copy the locale is authored in.
const DRAFT: &str = "DRAFT";

/// The locale the bot is built in.
const LOCALE: &str = "en_US";

/// The intent the conversation is about, and the utterance that opens it.
const INTENT: &str = "Enrol";
/// See [`INTENT`].
const UTTERANCE: &str = "enrol me";

/// The slot whose value the bot OBFUSCATES in the logs, the type it elicits
/// values of, the prompt authored on it, and the answer the conversation gives.
const SECRET_SLOT: &str = "Member";
/// See [`SECRET_SLOT`].
const SECRET_SLOT_TYPE: &str = "AMAZON.Number";
/// See [`SECRET_SLOT`].
const SECRET_PROMPT: &str = "Which membership number?";
/// See [`SECRET_SLOT`].
const SECRET_ANSWER: &str = "12345";

/// The slot the bot does NOT obfuscate, with its own type, prompt and answer.
const PLAIN_SLOT: &str = "Plan";
/// See [`PLAIN_SLOT`].
const PLAIN_SLOT_TYPE: &str = "AMAZON.AlphaNumeric";
/// See [`PLAIN_SLOT`].
const PLAIN_PROMPT: &str = "Which plan?";
/// See [`PLAIN_SLOT`].
const PLAIN_ANSWER: &str = "gold";

/// The `obfuscationSettingType` that obscures a slot's value, against the `None`
/// the same enum admits.
const DEFAULT_OBFUSCATION: &str = "DefaultObfuscation";

/// The log group the alias is pointed at, and the stream-name prefix it configures.
const LOG_GROUP: &str = "/aws/lex/enrol-bot";
/// See [`LOG_GROUP`].
const LOG_PREFIX: &str = "conversation-logs";

/// How long a wait for something another service's CLOCK owes keeps looking, and
/// how often it looks again. Generous: every transition waited for here is due in
/// well under a second, and each loop ends as soon as the condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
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

/// One `awsJson1_1` operation of CloudWatch Logs, answering its status and parsed
/// body.
async fn logs(router: &MultiServiceRouter, target: &str, request: &Value) -> (u16, Value) {
    let (status, body) = send(
        router,
        "logs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("Logs_20140328.{target}")),
        ],
        request.to_string().into_bytes(),
    )
    .await;
    let parsed = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Create the log group the alias is pointed at and answer the ARN CloudWatch
/// Logs reports for it — the ARN a client would copy into the setting, read off
/// that service rather than written out here.
async fn created_log_group(router: &MultiServiceRouter) -> String {
    let (status, body) = logs(router, "CreateLogGroup", &json!({"logGroupName": LOG_GROUP})).await;
    assert_eq!(
        status, 200,
        "setup CreateLogGroup: expected HTTP 200, got {status} with {body}"
    );
    let (status, described) = logs(
        router,
        "DescribeLogGroups",
        &json!({"logGroupNamePrefix": LOG_GROUP}),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup DescribeLogGroups: expected HTTP 200, got {status} with {described}"
    );
    let group = &described["logGroups"][0];
    group["logGroupArn"]
        .as_str()
        .or_else(|| group["arn"].as_str())
        .unwrap_or_else(|| panic!("setup: the created group must report its ARN, got {described}"))
        .to_string()
}

/// A bot whose `en_US` locale declares [`INTENT`] with one obfuscated slot and one
/// that is not, built and published, plus the two aliases the rules are read
/// through.
struct Fixture {
    bot_id: String,
    /// The alias whose text log settings are ENABLED against the group.
    logging_alias: String,
    /// The alias whose text log settings are turned OFF.
    quiet_alias: String,
}

impl Fixture {
    async fn create(router: &MultiServiceRouter, log_group_arn: &str) -> Self {
        let created = lex_ok(
            router,
            "CreateBot",
            "PUT",
            "/bots",
            &json!({
                "botName": "EnrolBot",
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

        let intents = format!("{locales}/{LOCALE}/intents");
        let authored = json!({
            "intentName": INTENT,
            "sampleUtterances": [{"utterance": UTTERANCE}],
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

        let secret = created_slot(
            router,
            &format!("{intents}/{intent_id}/slots"),
            SECRET_SLOT,
            SECRET_SLOT_TYPE,
            SECRET_PROMPT,
            true,
        )
        .await;
        let plain = created_slot(
            router,
            &format!("{intents}/{intent_id}/slots"),
            PLAIN_SLOT,
            PLAIN_SLOT_TYPE,
            PLAIN_PROMPT,
            false,
        )
        .await;

        let mut updated = authored.clone();
        updated["slotPriorities"] = json!([
            {"priority": 1, "slotId": secret},
            {"priority": 2, "slotId": plain},
        ]);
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
            &json!({"botVersionLocaleSpecification": {LOCALE: {"sourceBotVersion": DRAFT}}})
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

        // The two aliases differ in ONE member: whether the text log setting
        // pointed at the same destination is enabled.
        let logging_alias =
            created_alias(router, &bot_id, "logged", &bot_version, log_group_arn, true).await;
        let quiet_alias =
            created_alias(router, &bot_id, "quiet", &bot_version, log_group_arn, false).await;

        Self {
            bot_id,
            logging_alias,
            quiet_alias,
        }
    }

    /// The session URI one turn is addressed by.
    fn session_path(&self, alias_id: &str, session_id: &str) -> String {
        format!(
            "/bots/{}/botAliases/{alias_id}/botLocales/{LOCALE}/sessions/{session_id}",
            self.bot_id
        )
    }
}

/// Create one `Required`, prompted slot of the intent and answer the id the
/// control plane minted; `obfuscated` decides whether its value is obscured in
/// the conversation logs.
async fn created_slot(
    router: &MultiServiceRouter,
    slots: &str,
    name: &str,
    slot_type: &str,
    prompt: &str,
    obfuscated: bool,
) -> String {
    let mut body = json!({
        "slotName": name,
        "slotTypeId": slot_type,
        "valueElicitationSetting": {
            "slotConstraint": "Required",
            "promptSpecification": {
                "messageGroups": [{"message": {"plainTextMessage": {"value": prompt}}}],
                "maxRetries": 2,
            },
        },
    });
    if obfuscated {
        body["obfuscationSetting"] = json!({"obfuscationSettingType": DEFAULT_OBFUSCATION});
    }
    let created = lex_ok(
        router,
        &format!("CreateSlot {name}"),
        "PUT",
        slots,
        &body.to_string(),
        200,
    )
    .await;
    created["slotId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateSlot must mint a slotId, got {created}"))
        .to_string()
}

/// Create an alias of `bot_id` on `bot_version` whose `en_US` locale is enabled
/// and whose text log settings point at `log_group_arn`, `enabled` or not, and
/// answer the `botAliasId` the control plane minted.
async fn created_alias(
    router: &MultiServiceRouter,
    bot_id: &str,
    name: &str,
    bot_version: &str,
    log_group_arn: &str,
    enabled: bool,
) -> String {
    let created = lex_ok(
        router,
        &format!("CreateBotAlias {name}"),
        "PUT",
        &format!("/bots/{bot_id}/botaliases"),
        &json!({
            "botAliasName": name,
            "botVersion": bot_version,
            "botAliasLocaleSettings": {LOCALE: {"enabled": true}},
            "conversationLogSettings": {
                "textLogSettings": [{
                    "enabled": enabled,
                    "destination": {
                        "cloudWatch": {
                            "cloudWatchLogGroupArn": log_group_arn,
                            "logPrefix": LOG_PREFIX,
                        },
                    },
                }],
            },
        })
        .to_string(),
        202,
    )
    .await;
    created["botAliasId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup CreateBotAlias must mint a botAliasId, got {created}"))
        .to_string()
}

/// One turn of the conversation `session_id` through `alias_id`.
async fn turn(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    alias_id: &str,
    session_id: &str,
    case: &str,
    text: &str,
) -> Value {
    let answer = dispatch(
        router,
        "POST",
        &format!("{}/text", fixture.session_path(alias_id, session_id)),
        &json!({"text": text}).to_string(),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the turn must be served, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    answer.body
}

/// The names of the streams the group holds, through CloudWatch Logs' own
/// `DescribeLogStreams`.
async fn stream_names(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = logs(
        router,
        "DescribeLogStreams",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect()
}

/// Every record one stream of the group holds, read through `GetLogEvents` and
/// parsed as the JSON documents the runtime delivered.
async fn records(router: &MultiServiceRouter, stream: &str) -> Vec<Value> {
    let (status, body) = logs(
        router,
        "GetLogEvents",
        &json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str())
        .filter_map(|message| serde_json::from_str::<Value>(message).ok())
        .collect()
}

/// Wait until the group holds at least `due` records, and answer them with the
/// stream they are in.
async fn delivered(router: &MultiServiceRouter, due: usize) -> (String, Vec<Value>) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let streams = stream_names(router).await;
        if let Some(stream) = streams.first() {
            let held = records(router, stream).await;
            if held.len() >= due {
                return (stream.clone(), held);
            }
        }
        assert!(
            Instant::now() < deadline,
            "expected {due} conversation log records in {LOG_GROUP}, whose streams are \
             {streams:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULES 1 and 2: every turn held through the logging alias appends its record to
/// the configured group, the obfuscated slot is masked in that copy while the turn
/// itself carries it in clear, the slot the bot did not mark is logged as it
/// stands, and the alias whose setting is off appends nothing.
#[tokio::test]
async fn every_turn_appends_a_record_with_the_obfuscated_slot_masked() {
    let router = build_router();
    let log_group_arn = created_log_group(&router).await;
    let fixture = Fixture::create(&router, &log_group_arn).await;

    // FIRST, a whole conversation through the alias whose logging is OFF: it must
    // leave the group exactly as it was, which the counts below show.
    let quiet = "quiet-session";
    for (case, text) in [
        ("the quiet alias opens the intent", UTTERANCE),
        ("the quiet alias answers the obfuscated slot", SECRET_ANSWER),
        ("the quiet alias answers the plain slot", PLAIN_ANSWER),
    ] {
        turn(&router, &fixture, &fixture.quiet_alias, quiet, case, text).await;
    }

    // Then the same conversation through the alias whose logging is ON.
    let session = "logged-session";
    let case = "the opening turn";
    turn(
        &router,
        &fixture,
        &fixture.logging_alias,
        session,
        case,
        UTTERANCE,
    )
    .await;
    let case = "the turn that answers the obfuscated slot";
    let answered = turn(
        &router,
        &fixture,
        &fixture.logging_alias,
        session,
        case,
        SECRET_ANSWER,
    )
    .await;
    // The turn ITSELF carries the value in clear: only the logged copy is masked.
    assert_eq!(
        answered["sessionState"]["intent"]["slots"][SECRET_SLOT]["value"]["interpretedValue"]
            .as_str(),
        Some(SECRET_ANSWER),
        "case {case:?}: the obfuscation setting masks the LOG, not the turn, got {answered}"
    );
    let case = "the turn that answers the slot the bot did not mark";
    turn(
        &router,
        &fixture,
        &fixture.logging_alias,
        session,
        case,
        PLAIN_ANSWER,
    )
    .await;

    // One record per turn of the logged conversation, and no record of the quiet
    // one: the group holds one stream, named after the configured prefix.
    let (stream, held) = delivered(&router, 3).await;
    let streams = stream_names(&router).await;
    assert_eq!(
        streams.len(),
        1,
        "the alias whose text logging is off appends nothing, so only the logging \
         alias's stream may be there, got {streams:?}"
    );
    assert!(
        stream.starts_with(LOG_PREFIX),
        "the stream's name must begin with the configured logPrefix, got {stream:?}"
    );
    assert_eq!(
        held.len(),
        3,
        "every turn of the conversation appends one record, got {held:?}"
    );

    // The record of the turn that filled the obfuscated slot: the value and the
    // words said for it are masked, and the clear value appears nowhere in it.
    let record = &held[1];
    let masked = format!("{{{SECRET_SLOT}}}");
    assert_eq!(
        (
            record["sessionState"]["intent"]["slots"][SECRET_SLOT]["value"]["interpretedValue"]
                .as_str(),
            record["inputTranscript"].as_str(),
        ),
        (Some(masked.as_str()), Some(masked.as_str())),
        "the logged copy must mask the obfuscated slot's value and the words said for \
         it, got {record}"
    );
    assert!(
        !record.to_string().contains(SECRET_ANSWER),
        "the clear value may appear nowhere in the logged record, got {record}"
    );
    assert_eq!(
        (
            record["bot"]["aliasId"].as_str(),
            record["bot"]["localeId"].as_str(),
            record["sessionId"].as_str(),
        ),
        (
            Some(fixture.logging_alias.as_str()),
            Some(LOCALE),
            Some(session),
        ),
        "the record must name the conversation it belongs to, got {record}"
    );

    // And the record of the turn that filled the slot the bot did NOT mark: that
    // one is logged as it stands.
    let plain = &held[2];
    assert_eq!(
        (
            plain["sessionState"]["intent"]["slots"][PLAIN_SLOT]["value"]["interpretedValue"]
                .as_str(),
            plain["inputTranscript"].as_str(),
            plain["sessionState"]["intent"]["slots"][SECRET_SLOT]["value"]["interpretedValue"]
                .as_str(),
        ),
        (Some(PLAIN_ANSWER), Some(PLAIN_ANSWER), Some(masked.as_str())),
        "a slot the bot did not mark is logged in clear, while the marked one stays \
         masked wherever the turn reports it, got {plain}"
    );
}
