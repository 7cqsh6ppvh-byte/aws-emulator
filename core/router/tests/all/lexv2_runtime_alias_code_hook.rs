// SPDX-License-Identifier: CC0-1.0

//! The Lambda CODE HOOK a Lex V2 turn runs, across the three services that own the three
//! halves of it: the Lex Models V2 control plane holds the bot and the ALIASES that name a
//! function, Lambda holds and runs the function, and the Lex Runtime V2 data plane takes the
//! turn.
//!
//! RULE: the function a conversation turn invokes is named by the BOT ALIAS the turn was
//! addressed to, not by the intent — `BotAliasLocaleSettings$codeHookSpecification`
//! "specifies the Lambda function that should be used in the locale"
//! (`smithy_query(query="shape",shape="BotAliasLocaleSettings")` on the control plane's
//! model), while an intent's `dialogCodeHook` and `fulfillmentCodeHook` only say WHETHER one
//! runs. So when the matched intent enables a code hook, the turn invokes that alias's
//! function synchronously, hands it an event whose `bot` object carries the addressed alias
//! and the `botVersion` that alias points at, and reports the `sessionState` and the
//! `messages` the function returned — and two aliases of one bot invoke two different
//! functions for the same utterance, which is how a client separates its deployments. A turn
//! of an intent whose DIALOG is the hook's, addressed through an alias whose settings name no
//! function, is the dialog engine's alone; one whose FULFILMENT is a function's and whose
//! alias names none is refused outright.
//!
//! Only these three services together can show it: the event is the runtime's, the function's
//! run is Lambda's, and which function it is belongs to a record the control plane holds. The
//! reply reader itself is pinned in the runtime crate
//! (`services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0`, the
//! `state::code_hook` unit tests).
//!
//! The rows span what the rule generalises over: which alias the turn is addressed to (two
//! aliases naming two functions, plus one naming none), which version each alias points at
//! (two published versions, so the reported `version` cannot come from the bot), and which
//! code hook the matched intent enables (the fulfilment pass and the dialog pass), with every
//! row reading the session back so what the response reports is what the hook left on it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lex_signing_name_routing::{dispatch, Answer, ROLE_ARN};

/// The working copy every locale is authored in, which the published versions are taken
/// from (`CreateIntent`'s `botVersion` label is `@pattern(^DRAFT$)`).
const DRAFT: &str = "DRAFT";

/// The locale the bot is built in, and the one the aliases carry settings for.
const LOCALE: &str = "en_US";

/// The intent whose FULFILMENT is a code hook's: "indicates whether a Lambda function should
/// be invoked to fulfill a specific intent" (`FulfillmentCodeHookSettings$enabled`).
const FULFILLED_INTENT: &str = "BrewOrder";
/// The utterance that matches it.
const FULFILLED_UTTERANCE: &str = "brew me a bold roast";

/// The intent whose DIALOG is a code hook's: "enables the dialog code hook so that it
/// processes user requests" (`DialogCodeHookSettings$enabled`).
const DIALOG_INTENT: &str = "GrindBeans";
/// The utterance that matches it.
const DIALOG_UTTERANCE: &str = "grind the beans";

/// The version of the request-response the alias asks the function to be invoked with
/// (`LambdaCodeHook$codeHookInterfaceVersion`, len 1..5).
const CODE_HOOK_INTERFACE_VERSION: &str = "1.0";

/// The NAME of the alias whose locale settings name NO function, which the refusal a turn
/// of an intent that hands its fulfilment to one earns through it reports.
const PLAIN_ALIAS_NAME: &str = "plain";

/// The event format version Amazon Lex V2 hands a code hook, which the handler echoes back.
const MESSAGE_VERSION: &str = "1.0";

/// How long a wait for something another service's CLOCK owes keeps looking, and how often it
/// looks again. Generous: every transition waited for here is due in well under a second, and
/// each loop ends as soon as the condition holds.
const BUDGET: Duration = Duration::from_secs(120);
/// See [`BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The handler both functions run, with its own `marker` written into it.
///
/// It answers from the EVENT alone: the intent it was handed, the alias and the version the
/// `bot` object names, which pass it was invoked for, and the event format version. So what a
/// row asserts is what the function itself computed out of the event the turn built for it,
/// and the marker says WHICH function ran.
fn handler_source(marker: &str) -> String {
    format!(
        r#"
import json


def handler(event, context):
    bot = event["bot"]
    intent = event["sessionState"]["intent"]
    report = json.dumps({{
        "marker": "{marker}",
        "alias": bot["aliasId"],
        "version": bot["version"],
        "source": event["invocationSource"],
        "messageVersion": event["messageVersion"],
    }})
    return {{
        "sessionState": {{
            "dialogAction": {{"type": "Close"}},
            "intent": {{"name": intent["name"], "state": "Fulfilled"}},
            "sessionAttributes": {{"handledBy": "{marker}"}},
        }},
        "messages": [{{"contentType": "PlainText", "content": report}}],
    }}
"#
    )
}

/// The whole emulator over ONE engine, as `core/router/src/lib.rs` assembles it for the
/// binary: both Lex V2 planes, Lambda, and the IAM and CloudFormation the shared
/// function-deploying helper drives.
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

/// A bot with one built `en_US` locale declaring both intents, two published versions of it,
/// and the aliases the rows address — each with its own locale settings.
struct Fixture {
    bot_id: String,
    /// The alias naming the `north` function, and the version it points at.
    north_alias: String,
    north_version: String,
    /// The alias naming the `south` function, and the version it points at.
    south_alias: String,
    south_version: String,
    /// An alias whose locale settings enable the locale and name NO function.
    plain_alias: String,
}

impl Fixture {
    /// Author the bot, publish two versions and create the three aliases.
    async fn create(router: &MultiServiceRouter, north_arn: &str, south_arn: &str) -> Self {
        let created = lex_ok(
            router,
            "CreateBot",
            "PUT",
            "/bots",
            &json!({
                "botName": "CodeHookBot",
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

        // Two intents of the same locale, differing only in WHICH code hook they enable, so
        // the pass a turn takes follows the intent while the function follows the alias.
        let intents = format!("{locales}/{LOCALE}/intents");
        lex_ok(
            router,
            "CreateIntent BrewOrder",
            "PUT",
            &intents,
            &json!({
                "intentName": FULFILLED_INTENT,
                "sampleUtterances": [{"utterance": FULFILLED_UTTERANCE}],
                "fulfillmentCodeHook": {"enabled": true},
            })
            .to_string(),
            200,
        )
        .await;
        lex_ok(
            router,
            "CreateIntent GrindBeans",
            "PUT",
            &intents,
            &json!({
                "intentName": DIALOG_INTENT,
                "sampleUtterances": [{"utterance": DIALOG_UTTERANCE}],
                "dialogCodeHook": {"enabled": true},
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

        // Two publishes of that one locale: each alias below points at its own version, so
        // the version a turn reports cannot have come from the bot or from the other alias.
        let published = format!("/bots/{bot_id}/botversions");
        let specification =
            json!({"botVersionLocaleSpecification": {LOCALE: {"sourceBotVersion": DRAFT}}})
                .to_string();
        let first = lex_ok(
            router,
            "CreateBotVersion 1",
            "PUT",
            &published,
            &specification,
            202,
        )
        .await;
        let second = lex_ok(
            router,
            "CreateBotVersion 2",
            "PUT",
            &published,
            &specification,
            202,
        )
        .await;
        let north_version = first["botVersion"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBotVersion must assign a version, got {first}"))
            .to_string();
        let south_version = second["botVersion"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBotVersion must assign a version, got {second}"))
            .to_string();
        assert_ne!(
            north_version, south_version,
            "setup: each publish must assign its own version number, got {north_version:?} twice"
        );

        let north_alias =
            create_alias(router, &bot_id, "north", &north_version, Some(north_arn)).await;
        let south_alias =
            create_alias(router, &bot_id, "south", &south_version, Some(south_arn)).await;
        let plain_alias = create_alias(router, &bot_id, PLAIN_ALIAS_NAME, &north_version, None).await;

        Self {
            bot_id,
            north_alias,
            north_version,
            south_alias,
            south_version,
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

/// Create an alias of `bot_id` on `bot_version` whose `en_US` settings name `lambda_arn`, or
/// name no function at all, and answer the `botAliasId` the control plane minted.
async fn create_alias(
    router: &MultiServiceRouter,
    bot_id: &str,
    name: &str,
    bot_version: &str,
    lambda_arn: Option<&str>,
) -> String {
    // "Determines whether the locale is enabled for the bot"
    // (`BotAliasLocaleSettings$enabled`): every alias here enables the locale, so what
    // separates them is only the function their settings name.
    let mut settings = json!({"enabled": true});
    if let Some(lambda_arn) = lambda_arn {
        settings["codeHookSpecification"] = json!({
            "lambdaCodeHook": {
                "lambdaARN": lambda_arn,
                "codeHookInterfaceVersion": CODE_HOOK_INTERFACE_VERSION,
            },
        });
    }
    let created = lex_ok(
        router,
        &format!("CreateBotAlias {name}"),
        "PUT",
        &format!("/bots/{bot_id}/botaliases"),
        &json!({
            "botAliasName": name,
            "botVersion": bot_version,
            "botAliasLocaleSettings": {LOCALE: settings},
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

/// What one row expects of a turn.
struct Row {
    case: &'static str,
    /// The alias the turn is addressed through, and the version it points at.
    alias_id: String,
    bot_version: String,
    /// The utterance, and the intent it matches.
    utterance: &'static str,
    intent: &'static str,
    /// The marker the invoked function writes, EMPTY where the alias names no function and
    /// nothing is invoked.
    marker: &'static str,
    /// The `invocationSource` the invoked pass carries, empty where nothing is invoked.
    invocation_source: &'static str,
}

/// The `content` of the one message a turn returned, read as the JSON report the handler
/// wrote.
fn hook_report(case: &str, turn: &Value) -> Value {
    let messages = turn["messages"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the turn must report its messages, got {turn}"));
    assert_eq!(
        messages.len(),
        1,
        "case {case:?}: expected exactly the one message the function returned, got {turn}"
    );
    let content = messages[0]["content"].as_str().unwrap_or_default();
    serde_json::from_str(content).unwrap_or_else(|error| {
        panic!("case {case:?}: the hook's message must carry its JSON report ({error}): {turn}")
    })
}

/// RULE: a turn whose matched intent enables a code hook invokes the function the ADDRESSED
/// ALIAS names for the locale, hands it an event naming that alias and the version it points
/// at, and reports the session state and the messages the function returned; an alias that
/// names no function leaves the turn to the dialog engine.
#[tokio::test]
async fn a_turn_invokes_the_function_the_addressed_alias_names() {
    let router = build_router();
    let north = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-hook-north",
        &handler_source("north"),
    )
    .await;
    let south = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-hook-south",
        &handler_source("south"),
    )
    .await;
    let fixture = Fixture::create(&router, &north, &south).await;

    let rows = [
        Row {
            case: "the first alias, on the intent whose fulfilment is the hook's",
            alias_id: fixture.north_alias.clone(),
            bot_version: fixture.north_version.clone(),
            utterance: FULFILLED_UTTERANCE,
            intent: FULFILLED_INTENT,
            marker: "north",
            invocation_source: "FulfillmentCodeHook",
        },
        Row {
            case: "the second alias, on the same intent and the same utterance",
            alias_id: fixture.south_alias.clone(),
            bot_version: fixture.south_version.clone(),
            utterance: FULFILLED_UTTERANCE,
            intent: FULFILLED_INTENT,
            marker: "south",
            invocation_source: "FulfillmentCodeHook",
        },
        Row {
            case: "the first alias, on the intent whose dialog is the hook's",
            alias_id: fixture.north_alias.clone(),
            bot_version: fixture.north_version.clone(),
            utterance: DIALOG_UTTERANCE,
            intent: DIALOG_INTENT,
            marker: "north",
            invocation_source: "DialogCodeHook",
        },
        Row {
            case: "the second alias, on the intent whose dialog is the hook's",
            alias_id: fixture.south_alias.clone(),
            bot_version: fixture.south_version.clone(),
            utterance: DIALOG_UTTERANCE,
            intent: DIALOG_INTENT,
            marker: "south",
            invocation_source: "DialogCodeHook",
        },
        Row {
            case: "an alias whose locale settings name no function",
            alias_id: fixture.plain_alias.clone(),
            bot_version: fixture.north_version.clone(),
            // The intent whose DIALOG is the hook's: an intent whose FULFILMENT is a
            // function's cannot be served through an alias that names none at all, which is
            // the refusal asserted after the rows.
            utterance: DIALOG_UTTERANCE,
            intent: DIALOG_INTENT,
            marker: "",
            invocation_source: "",
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let session = format!("code-hook-{index}");
        let path = fixture.session_path(&row.alias_id, &session);
        let answer = dispatch(
            &router,
            "POST",
            &format!("{path}/text"),
            &json!({"text": row.utterance}).to_string(),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the turn must be served, got {} {:?}: {}",
            answer.status, answer.error_code, answer.raw_body
        );
        let turn = answer.body;
        let intent = &turn["sessionState"]["intent"];
        assert_eq!(
            intent["name"].as_str(),
            Some(row.intent),
            "case {case:?}: expected the utterance to match {:?}, got {turn}",
            row.intent
        );

        if row.marker.is_empty() {
            // Nothing was invoked, so the turn is the dialog engine's own: the intent of an
            // utterance whose fulfilment is somebody else's is "ready to fulfill"
            // (`Intent$state`), and nothing wrote the hook's attribute.
            assert_eq!(
                intent["state"].as_str(),
                Some("ReadyForFulfillment"),
                "case {case:?}: expected the engine's own close, got {turn}"
            );
            assert_eq!(
                turn["sessionState"]["sessionAttributes"]["handledBy"],
                Value::Null,
                "case {case:?}: no function was named, so none may have written an \
                 attribute, got {turn}"
            );
            assert_eq!(
                turn["messages"],
                Value::Null,
                "case {case:?}: the bot authored no message for this step, so the member is \
                 left out altogether, got {turn}"
            );
            continue;
        }

        // The hook's own reply: the intent state it closed on, and the one message it
        // returned.
        assert_eq!(
            intent["state"].as_str(),
            Some("Fulfilled"),
            "case {case:?}: expected the state the function returned, got {turn}"
        );
        let report = hook_report(case, &turn);
        assert_eq!(
            (
                report["marker"].as_str(),
                report["alias"].as_str(),
                report["version"].as_str(),
                report["source"].as_str(),
                report["messageVersion"].as_str(),
            ),
            (
                Some(row.marker),
                Some(row.alias_id.as_str()),
                Some(row.bot_version.as_str()),
                Some(row.invocation_source),
                Some(MESSAGE_VERSION),
            ),
            "case {case:?}: expected the alias's own function to report the alias, its \
             version and the pass it was invoked for, got {report}"
        );
        assert_eq!(
            turn["sessionState"]["sessionAttributes"]["handledBy"].as_str(),
            Some(row.marker),
            "case {case:?}: expected the attribute the function wrote, got {turn}"
        );

        // ROUND TRIP: the state the hook left is the session's, so the next read of the
        // conversation reports it.
        let read = dispatch(&router, "GET", &path, "").await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the session the turn started must read back, got {} {:?}: {}",
            read.status, read.error_code, read.raw_body
        );
        assert_eq!(
            (
                read.body["sessionState"]["intent"]["state"].as_str(),
                read.body["sessionState"]["sessionAttributes"]["handledBy"].as_str(),
            ),
            (Some("Fulfilled"), Some(row.marker)),
            "case {case:?}: expected the hook's own state on the stored session, got {}",
            read.body
        );
    }

    // And the intent whose FULFILMENT is the hook's, through the alias that names no
    // function: the bot asks for a function at the point of fulfilment and the alias names
    // none, so the turn cannot be served at all. The refusal names the intent, the alias and
    // the locale, and nothing is stored — the session it addressed was never started.
    let case = "the fulfilment intent through the alias that names no function";
    let path = fixture.session_path(&fixture.plain_alias, "code-hook-unattached");
    let refused = dispatch(
        &router,
        "POST",
        &format!("{path}/text"),
        &json!({"text": FULFILLED_UTTERANCE}).to_string(),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected the modelled refusal, got {} {:?}: {}",
        refused.status,
        refused.error_code,
        refused.raw_body
    );
    assert_eq!(
        refused.body["message"].as_str(),
        Some(
            format!(
                "Cannot call FulfillmentCodeHook for Intent {FULFILLED_INTENT}. \
                 BotAlias/LocaleId {PLAIN_ALIAS_NAME}/{LOCALE} doesn't have an associated \
                 Lambda Function."
            )
            .as_str()
        ),
        "case {case:?}: the sentence the refusal carries, got {}",
        refused.raw_body
    );
    let read = dispatch(&router, "GET", &path, "").await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: a refused turn must start no session, got {} {:?}: {}",
        read.status, read.error_code, read.raw_body
    );
}

/// RULE, after the alias is REPOINTED: because the function is the alias's setting and not
/// the intent's, repointing that setting with `UpdateBotAlias` — "the new Lambda functions to
/// use in each locale for the bot alias" — moves the SAME alias's next turn onto the other
/// function, with no change to the bot, the version or the intent.
#[tokio::test]
async fn repointing_an_alias_moves_its_next_turn_onto_the_other_function() {
    let router = build_router();
    let north = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-repoint-north",
        &handler_source("north"),
    )
    .await;
    let south = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-repoint-south",
        &handler_source("south"),
    )
    .await;
    let fixture = Fixture::create(&router, &north, &south).await;
    let alias = fixture.north_alias.clone();

    // Before: the alias names the first function, so that is the one its turn invokes.
    let before = turn(&router, &fixture, &alias, "repoint-before").await;
    let report = hook_report("before the repointing", &before);
    assert_eq!(
        (report["marker"].as_str(), report["version"].as_str()),
        (Some("north"), Some(fixture.north_version.as_str())),
        "case \"before the repointing\": expected the function the alias named, got {report}"
    );

    // The repointing: the same alias, the same version, the same name — only the function
    // its `en_US` settings name changes.
    let updated = lex_ok(
        &router,
        "UpdateBotAlias",
        "PUT",
        &format!("/bots/{}/botaliases/{alias}", fixture.bot_id),
        &json!({
            "botAliasName": "north",
            "botVersion": fixture.north_version,
            "botAliasLocaleSettings": {
                LOCALE: {
                    "enabled": true,
                    "codeHookSpecification": {
                        "lambdaCodeHook": {
                            "lambdaARN": south,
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
    assert_eq!(
        updated["botAliasLocaleSettings"][LOCALE]["codeHookSpecification"]["lambdaCodeHook"]
            ["lambdaARN"]
            .as_str(),
        Some(south.as_str()),
        "the update must report the function it stored, got {updated}"
    );
    // ROUND TRIP: the control plane's own read reports the repointed settings.
    let described = lex_ok(
        &router,
        "DescribeBotAlias",
        "GET",
        &format!("/bots/{}/botaliases/{alias}", fixture.bot_id),
        "",
        200,
    )
    .await;
    assert_eq!(
        (
            described["botAliasLocaleSettings"][LOCALE]["codeHookSpecification"]
                ["lambdaCodeHook"]["lambdaARN"]
                .as_str(),
            described["botVersion"].as_str(),
        ),
        (Some(south.as_str()), Some(fixture.north_version.as_str())),
        "the repointed alias must read back with its new function and its own version, \
         got {described}"
    );

    // After: the very same alias, addressed the same way, now invokes the other function —
    // and still reports its own alias id and version.
    let after = turn(&router, &fixture, &alias, "repoint-after").await;
    let report = hook_report("after the repointing", &after);
    assert_eq!(
        (
            report["marker"].as_str(),
            report["alias"].as_str(),
            report["version"].as_str(),
        ),
        (
            Some("south"),
            Some(alias.as_str()),
            Some(fixture.north_version.as_str()),
        ),
        "case \"after the repointing\": expected the alias's new function to serve the turn, \
         got {report}"
    );

    // The repointing is a write of an EXISTING alias, so an update naming one the bot does
    // not have changes nothing, and a rename onto a name another alias of the bot already
    // holds conflicts with that alias — the refusals the operation models for them.
    let settings = json!({LOCALE: {"enabled": true}});
    let absent = dispatch(
        &router,
        "PUT",
        &format!("/bots/{}/botaliases/ZZZZZZZZZZ", fixture.bot_id),
        &json!({
            "botAliasName": "north",
            "botVersion": fixture.north_version,
            "botAliasLocaleSettings": settings,
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (absent.status, absent.error_code.as_str()),
        (412, "PreconditionFailedException"),
        "case \"an update of an alias the bot does not have\": expected the modelled \
         precondition failure, got {} {:?}: {}",
        absent.status,
        absent.error_code,
        absent.raw_body
    );
    let conflicting = dispatch(
        &router,
        "PUT",
        &format!("/bots/{}/botaliases/{alias}", fixture.bot_id),
        &json!({
            "botAliasName": "south",
            "botVersion": fixture.north_version,
            "botAliasLocaleSettings": settings,
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (conflicting.status, conflicting.error_code.as_str()),
        (409, "ConflictException"),
        "case \"a rename onto another alias's name\": expected the modelled conflict, got {} \
         {:?}: {}",
        conflicting.status,
        conflicting.error_code,
        conflicting.raw_body
    );
}

/// One served turn of [`FULFILLED_UTTERANCE`] on `alias_id`, as its body.
async fn turn(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    alias_id: &str,
    session_id: &str,
) -> Value {
    let answer = dispatch(
        router,
        "POST",
        &format!("{}/text", fixture.session_path(alias_id, session_id)),
        &json!({"text": FULFILLED_UTTERANCE}).to_string(),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {session_id:?}: the turn must be served, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    answer.body
}

/// RULE's other half: a turn whose code hook answers something that is not an Amazon Lex V2
/// code-hook response is REFUSED — the modelled `DependencyFailedException` (HTTP 424), since
/// nothing the function was to decide is known — rather than answered as if no hook were
/// configured.
#[tokio::test]
async fn a_turn_whose_hook_answers_no_response_is_refused() {
    let router = build_router();
    // A handler that returns a bare JSON string: a reply with no `sessionState` and no
    // `messages` in it, which is not the response format at all.
    let broken = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        "lex-hook-broken",
        "\ndef handler(event, context):\n    return \"fulfilled\"\n",
    )
    .await;
    let fixture = Fixture::create(&router, &broken, &broken).await;

    let case = "a hook that answers a bare JSON string";
    let answer = dispatch(
        &router,
        "POST",
        &format!(
            "{}/text",
            fixture.session_path(&fixture.north_alias, "broken-hook")
        ),
        &json!({"text": FULFILLED_UTTERANCE}).to_string(),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (424, "DependencyFailedException"),
        "case {case:?}: expected the modelled dependency failure, got {} {:?}: {}",
        answer.status,
        answer.error_code,
        answer.raw_body
    );
    assert!(
        answer.body["message"]
            .as_str()
            .unwrap_or_default()
            .starts_with("Invalid Lambda Response: Received invalid response from Lambda: "),
        "case {case:?}: expected the refusal to state what it could not read, got {}",
        answer.raw_body
    );
}
