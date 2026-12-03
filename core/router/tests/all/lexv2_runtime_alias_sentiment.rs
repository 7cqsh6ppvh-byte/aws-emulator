// SPDX-License-Identifier: CC0-1.0

//! The SENTIMENT a Lex V2 turn reports, across the four services that own the four parts of
//! it: the Lex Models V2 control plane holds the bot and the ALIAS whose
//! `sentimentAnalysisSettings` decide there is a reading at all, Amazon Comprehend makes the
//! reading, Lambda holds the function the event is handed to, and the Lex Runtime V2 data
//! plane takes the turn.
//!
//! RULE: `sentimentAnalysisSettings` "sets whether Amazon Lex uses Amazon Comprehend to
//! detect the sentiment of user utterances"
//! (`smithy_query(query="shape",shape="SentimentAnalysisSettings")` on the control plane's
//! model), and it is a setting of the ALIAS. So a turn addressed through an alias that asks
//! for the analysis reports, on every interpretation of the utterance and in the code-hook
//! event, the reading Amazon Comprehend's own `DetectSentiment` makes of those words — and a
//! turn addressed through an alias that does not ask carries no `sentimentResponse` anywhere
//! rather than a neutral or empty one.
//!
//! Only these services together can show it: the setting is the control plane's, the reading
//! is Amazon Comprehend's, and the event is the runtime's. What each row asserts the reading
//! AGAINST is Amazon Comprehend's own answer for the same words, asked for directly in the
//! same emulator — so what the turn reports is that service's analysis and not a label this
//! suite wrote down.
//!
//! The rows span what the rule generalises over: whether the addressed alias asks for the
//! analysis, and which sentiment the words carry (the modelled `SentimentType` members
//! `POSITIVE`, `NEGATIVE` and `NEUTRAL`, each reached by its own utterance).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lex_signing_name_routing::{dispatch, Answer, ROLE_ARN};

/// The working copy the locale is authored in (`CreateIntent`'s `botVersion` label is
/// `@pattern(^DRAFT$)`).
const DRAFT: &str = "DRAFT";

/// The locale the bot is built in, and the one both aliases carry settings for. Its language
/// subtag is what the analysis is asked for.
const LOCALE: &str = "en_US";

/// The intent every utterance here matches: its fulfilment is the code hook's, so one turn
/// reaches the function with nothing left to elicit.
const INTENT: &str = "OrderPrints";

/// The three utterances, one per sentiment the words carry. Each is a sample utterance of
/// [`INTENT`], so every row matches that intent and differs only in what it says.
const UTTERANCES: [&str; 3] = [
    "i love these prints they are wonderful",
    "these prints are terrible and i hate them",
    "order prints of the photographs",
];

/// The intent whose BOTH code hooks are enabled: a turn of it takes the dialog pass and
/// then the fulfilment pass, in that order.
const BOTH_HOOKS_INTENT: &str = "RatePrints";
/// The utterance that matches it, and the sentiment its words carry.
const BOTH_HOOKS_UTTERANCE: &str = "the prints turned out lovely";

/// The version of the request-response the alias asks the function to be invoked with
/// (`LambdaCodeHook$codeHookInterfaceVersion`, len 1..5).
const CODE_HOOK_INTERFACE_VERSION: &str = "1.0";

/// The `x-amz-target` prefix Amazon Comprehend publishes, from that crate's `OPERATIONS.md`.
const COMPREHEND_TARGET_PREFIX: &str = "Comprehend_20171127";

/// The language the analysis is asked for: the language subtag of [`LOCALE`], which is what
/// `DetectSentiment`'s `LanguageCode` admits.
const LANGUAGE_CODE: &str = "en";

/// How long a wait for something another service's CLOCK owes keeps looking, and how often it
/// looks again. Generous: every transition waited for here is due in well under a second, and
/// each loop ends as soon as the condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler the alias's function runs: it answers from the EVENT alone, echoing the
/// sentiment the event carries and the one the first interpretation carries into session
/// attributes the turn reports back.
const HANDLER_SOURCE: &str = r#"
import json


def handler(event, context):
    intent = event["sessionState"]["intent"]
    interpretations = event.get("interpretations") or [{}]
    return {
        "sessionState": {
            "dialogAction": {"type": "Close"},
            "intent": {"name": intent["name"], "state": "Fulfilled"},
            "sessionAttributes": {
                "event_sentiment": json.dumps(event.get("sentimentResponse")),
                "heard_sentiment": json.dumps(interpretations[0].get("sentimentResponse")),
            },
        },
        "messages": [{"contentType": "PlainText", "content": "noted"}],
    }
"#;

/// A handler for the turn that takes BOTH passes: it DELEGATES on the dialog pass — "the
/// next action is determined by Amazon Lex V2" (`DialogAction$type`), which is how a
/// function lets the dialog carry on to the fulfilment it configured — and closes the intent
/// on the fulfilment pass. Each pass appends what it was invoked for and the sentiment it
/// was handed, so the attribute the turn reports back is the trail of both passes.
///
/// The dialog reply echoes the intent by NAME ALONE, without the state the dialog engine
/// had reached: a member the reply does not carry is not a member it cleared, so the turn
/// still reaches the fulfilment the intent configures.
const TRAIL_HANDLER_SOURCE: &str = r#"
import json


def handler(event, context):
    state = event["sessionState"]
    attrs = dict(state.get("sessionAttributes") or {})
    source = event["invocationSource"]
    heard = (event.get("sentimentResponse") or {}).get("sentiment")
    trail = json.loads(attrs.get("trail") or "[]")
    trail.append("%s:%s" % (source, heard))
    attrs["trail"] = json.dumps(trail)
    if source == "DialogCodeHook":
        return {
            "sessionState": {
                "dialogAction": {"type": "Delegate"},
                "intent": {"name": state["intent"]["name"]},
                "sessionAttributes": attrs,
            },
        }
    return {
        "sessionState": {
            "dialogAction": {"type": "Close"},
            "intent": {"name": state["intent"]["name"], "state": "Fulfilled"},
            "sessionAttributes": attrs,
        },
    }
"#;

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it for the
/// binary: both Lex V2 planes, Amazon Comprehend, Lambda, and the IAM and CloudFormation the
/// shared function-deploying helper drives.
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

/// What Amazon Comprehend itself reads in `text`: the `Sentiment` its own `DetectSentiment`
/// answers, asked for through the same emulator over that service's `awsJson1_1` wire.
async fn comprehend_sentiment(router: &MultiServiceRouter, text: &str) -> String {
    let request = http::Request::builder()
        .method("POST")
        .uri("https://emulator.local/")
        .header("host", "emulator.local")
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{COMPREHEND_TARGET_PREFIX}.DetectSentiment"),
        )
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/us-east-1/comprehend/\
             aws4_request, SignedHeaders=host;x-amz-target, Signature=0000",
        )
        .body(Bytes::from(
            json!({"Text": text, "LanguageCode": LANGUAGE_CODE}).to_string(),
        ))
        .expect("the DetectSentiment request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup DetectSentiment {text:?}: expected HTTP 200, got {status}: {raw}"
    );
    let body: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    body["Sentiment"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("setup DetectSentiment {text:?} must report a Sentiment, got {body}")
        })
        .to_string()
}

/// A bot with one built `en_US` locale declaring [`INTENT`], published as a version, and two
/// aliases of it naming the SAME function — one asking for the sentiment analysis, one not.
struct Fixture {
    bot_id: String,
    /// The alias whose `sentimentAnalysisSettings` turn detection ON.
    detecting_alias: String,
    /// The alias whose `sentimentAnalysisSettings` leave detection off, which is the
    /// member's own default.
    plain_alias: String,
}

impl Fixture {
    async fn create(router: &MultiServiceRouter, lambda_arn: &str) -> Self {
        let created = lex_ok(
            router,
            "CreateBot",
            "PUT",
            "/bots",
            &json!({
                "botName": "SentimentBot",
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
        lex_ok(
            router,
            "CreateIntent",
            "PUT",
            &format!("{locales}/{LOCALE}/intents"),
            &json!({
                "intentName": INTENT,
                "sampleUtterances": UTTERANCES
                    .iter()
                    .map(|utterance| json!({"utterance": utterance}))
                    .collect::<Vec<Value>>(),
                "fulfillmentCodeHook": {"enabled": true},
            })
            .to_string(),
            200,
        )
        .await;
        lex_ok(
            router,
            "CreateIntent RatePrints",
            "PUT",
            &format!("{locales}/{LOCALE}/intents"),
            &json!({
                "intentName": BOTH_HOOKS_INTENT,
                "sampleUtterances": [{"utterance": BOTH_HOOKS_UTTERANCE}],
                "dialogCodeHook": {"enabled": true},
                "fulfillmentCodeHook": {"enabled": true},
            })
            .to_string(),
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
        // The build's outcome is owed by the control plane's clock, so this LOOKS until the
        // locale reports the status a turn can be served against rather than sleeping a span
        // on that service's behalf.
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

        let detecting_alias =
            create_alias(router, &bot_id, "detecting", &bot_version, lambda_arn, true).await;
        let plain_alias =
            create_alias(router, &bot_id, "plain", &bot_version, lambda_arn, false).await;
        Self {
            bot_id,
            detecting_alias,
            plain_alias,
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

/// Create an alias of `bot_id` naming `lambda_arn` for the locale, with the sentiment
/// analysis `detect_sentiment` asks for, and answer the `botAliasId` the control plane
/// minted.
async fn create_alias(
    router: &MultiServiceRouter,
    bot_id: &str,
    name: &str,
    bot_version: &str,
    lambda_arn: &str,
    detect_sentiment: bool,
) -> String {
    let created = lex_ok(
        router,
        &format!("CreateBotAlias {name}"),
        "PUT",
        &format!("/bots/{bot_id}/botaliases"),
        &json!({
            "botAliasName": name,
            "botVersion": bot_version,
            "botAliasLocaleSettings": {LOCALE: {
                "enabled": true,
                "codeHookSpecification": {
                    "lambdaCodeHook": {
                        "lambdaARN": lambda_arn,
                        "codeHookInterfaceVersion": CODE_HOOK_INTERFACE_VERSION,
                    },
                },
            }},
            "sentimentAnalysisSettings": {"detectSentiment": detect_sentiment},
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

/// The JSON a session attribute the handler wrote carries, or `Value::Null` where the
/// attribute is absent.
fn echoed(case: &str, turn: &Value, attribute: &str) -> Value {
    let Some(written) = turn["sessionState"]["sessionAttributes"][attribute].as_str() else {
        panic!("case {case:?}: the function must write {attribute:?}, got {turn}");
    };
    serde_json::from_str(written).unwrap_or_else(|error| {
        panic!("case {case:?}: {attribute:?} must carry the JSON the function wrote ({error}): {written}")
    })
}

/// RULE: a turn addressed through an alias whose `sentimentAnalysisSettings` ask for the
/// analysis reports Amazon Comprehend's own reading of the utterance on every interpretation
/// and in the code-hook event; one addressed through an alias that does not ask reports no
/// such member at all.
#[tokio::test]
async fn a_turn_reports_the_sentiment_its_alias_asks_amazon_comprehend_for() {
    let router = build_router();
    let lambda_arn = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-sentiment-hook",
        HANDLER_SOURCE,
    )
    .await;
    let fixture = Fixture::create(&router, &lambda_arn).await;

    for (index, utterance) in UTTERANCES.iter().enumerate() {
        // What Amazon Comprehend reads in these words, asked for on its own: the reading the
        // turn has to report, rather than a label written down here.
        let detected = comprehend_sentiment(&router, utterance).await;

        // (case, the alias the turn is addressed through, the sentiment the turn must
        // report — `None` where the alias asks for no analysis)
        let rows: [(&str, &str, Option<&str>); 2] = [
            (
                "the alias that asks for the analysis",
                &fixture.detecting_alias,
                Some(detected.as_str()),
            ),
            (
                "the alias that asks for none",
                &fixture.plain_alias,
                None,
            ),
        ];

        for (row, (what, alias_id, expected)) in rows.iter().enumerate() {
            let case = format!("{what} on {utterance:?}");
            let path = fixture.session_path(alias_id, &format!("sentiment-{index}-{row}"));
            let answer = dispatch(
                &router,
                "POST",
                &format!("{path}/text"),
                &json!({"text": utterance}).to_string(),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the turn must be served, got {} {:?}: {}",
                answer.status, answer.error_code, answer.raw_body
            );
            let turn = answer.body;
            assert_eq!(
                turn["sessionState"]["intent"]["name"].as_str(),
                Some(INTENT),
                "case {case:?}: expected the utterance to match {INTENT}, got {turn}"
            );

            // What the TURN reports: the reading sits on the interpretation of the utterance,
            // which is "the sentiment expressed in an utterance"
            // (`Interpretation$sentimentResponse`).
            let reported = turn["interpretations"][0]["sentimentResponse"].clone();
            assert_eq!(
                reported["sentiment"].as_str(),
                *expected,
                "case {case:?}: the sentiment the interpretation reports, got {turn}"
            );

            // What the FUNCTION was handed: the same reading, in the event and on the
            // interpretations the event carries.
            let heard = echoed(&case, &turn, "heard_sentiment");
            let in_event = echoed(&case, &turn, "event_sentiment");
            assert_eq!(
                (
                    heard["sentiment"].as_str(),
                    in_event["sentiment"].as_str(),
                ),
                (*expected, *expected),
                "case {case:?}: the sentiment the code-hook event carried, got \
                 {heard} / {in_event}"
            );

            if expected.is_some() {
                // The confidences beside it are the analysis's own: each is a share, so they
                // sum to one and the reported sentiment is among the members scored.
                let score = &reported["sentimentScore"];
                let total: f64 = ["positive", "negative", "neutral", "mixed"]
                    .iter()
                    .map(|member| score[member].as_f64().unwrap_or_default())
                    .sum();
                assert!(
                    (total - 1.0).abs() < 1e-6,
                    "case {case:?}: the four confidences must be shares of one, got {score}"
                );
            }

            // ROUND TRIP: the interpretations are what the recognition made of the utterance,
            // so a read of the session reports the same reading.
            let read = dispatch(&router, "GET", &path, "").await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: the session the turn started must read back, got {} {:?}: {}",
                read.status, read.error_code, read.raw_body
            );
            assert_eq!(
                read.body["interpretations"][0]["sentimentResponse"]["sentiment"].as_str(),
                *expected,
                "case {case:?}: expected the stored interpretation to report the same \
                 reading, got {}",
                read.body
            );
        }
    }
}

/// RULE: a function whose run ENDS IN AN ERROR decided nothing, so the turn is not answered
/// as though the hook had agreed with the dialog engine: the dependency failure is reported
/// rather than hidden behind a turn the function never settled.
#[tokio::test]
async fn a_function_that_raises_is_not_answered_as_a_served_turn() {
    let router = build_router();
    let lambda_arn = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-sentiment-raiser",
        "def handler(event, context):\n    raise KeyError(\"sentimentResponse\")\n",
    )
    .await;
    let fixture = Fixture::create(&router, &lambda_arn).await;
    let path = fixture.session_path(&fixture.detecting_alias, "raising");
    let answer = dispatch(
        &router,
        "POST",
        &format!("{path}/text"),
        &json!({"text": BOTH_HOOKS_UTTERANCE}).to_string(),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (424, "DependencyFailedException"),
        "expected the modelled dependency failure, got {} {:?}: {}",
        answer.status,
        answer.error_code,
        answer.raw_body
    );
}

/// are two invocations of the same function inside one turn, and each is handed the one
/// reading of the utterance — so a function that delegates the dialog still reaches the
/// fulfilment its intent configures, with the sentiment on both events.
#[tokio::test]
async fn both_passes_of_one_turn_are_handed_the_same_reading() {
    let router = build_router();
    let lambda_arn = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-sentiment-trail",
        TRAIL_HANDLER_SOURCE,
    )
    .await;
    let fixture = Fixture::create(&router, &lambda_arn).await;
    let detected = comprehend_sentiment(&router, BOTH_HOOKS_UTTERANCE).await;

    // (case, the alias the turn is addressed through, the reading each pass must see)
    let rows: [(&str, &str, String); 2] = [
        (
            "the alias that asks for the analysis",
            &fixture.detecting_alias,
            detected.clone(),
        ),
        (
            "the alias that asks for none",
            &fixture.plain_alias,
            // The function reports the absence of a reading as the Python `None` its own
            // `%s` formatting writes, which is what a hook handed no `sentimentResponse`
            // sees.
            "None".to_string(),
        ),
    ];

    for (row, (what, alias_id, expected)) in rows.iter().enumerate() {
        let case = format!("{what} on {BOTH_HOOKS_UTTERANCE:?}");
        let path = fixture.session_path(alias_id, &format!("trail-{row}"));
        let answer = dispatch(
            &router,
            "POST",
            &format!("{path}/text"),
            &json!({"text": BOTH_HOOKS_UTTERANCE}).to_string(),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the turn must be served, got {} {:?}: {}",
            answer.status, answer.error_code, answer.raw_body
        );
        let turn = answer.body;
        assert_eq!(
            (
                turn["sessionState"]["intent"]["name"].as_str(),
                turn["sessionState"]["intent"]["state"].as_str(),
            ),
            (Some(BOTH_HOOKS_INTENT), Some("Fulfilled")),
            "case {case:?}: expected the state the fulfilment pass returned, got {turn}"
        );
        let trail = echoed(&case, &turn, "trail");
        let trail: Vec<&str> = trail
            .as_array()
            .map(|entries| entries.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        assert_eq!(
            trail,
            vec![
                format!("DialogCodeHook:{expected}"),
                format!("FulfillmentCodeHook:{expected}"),
            ],
            "case {case:?}: expected both passes, in that order, each handed the one \
             reading, got {turn}"
        );
    }
}
