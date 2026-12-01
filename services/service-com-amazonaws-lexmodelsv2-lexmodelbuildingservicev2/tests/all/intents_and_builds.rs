// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the Lex Models V2 intent and build slice: `CreateIntent`,
//! `DescribeIntent` and `BuildBotLocale`, plus the two counts `DescribeBotLocale` reports
//! off them.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator
//! serves on its socket, so the restJson1 routing, the modelled constraints and the
//! error envelopes are exercised exactly as a client sees them. The harness and the
//! bot/locale setup are the bot lifecycle and bot locale suites', reused rather than
//! copied.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one case:
//!
//! * a create mints an `intentId` matching the modelled `Id` shape and stores the intent
//!   under the bot, bot version and locale the URI names, so a read of that id reports
//!   back what was stored;
//! * a locale is created with the fallback intent Amazon Lex adds to it, and
//!   `DescribeBotLocale` reports the number of intents and slot types the locale holds —
//!   never an absent count;
//! * an intent name is unique inside its locale, and an intent is reachable only under
//!   its own triple, so deleting the bot takes its intents with it;
//! * a submitted build is recorded on the locale: it is `Building` from the submission,
//!   which is what `lastBuildSubmittedDateTime` reports, and the `Built` the clock owes
//!   is materialised once the span has elapsed;
//! * a listing is built from the stored intents of the one locale the URI names: filtered,
//!   ordered by the attribute the request asks for, and paged through an opaque token;
//! * every entry of a listing reports the stored definition of an intent of that locale
//!   and reads back under the `intentId` it carries, no page holds more than the page size
//!   asked for, paging walks the listing once in the order asked for, a page size outside
//!   the published range is refused rather than clamped, and a listing leaves the store as
//!   it found it.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::bot_lifecycle::{call, emulator, error_code, member, seconds, text};
use crate::bot_locale::{host_bot, locale_body, locale_uri, locales_uri};

/// The members `CreateIntent` accepts that both it and `DescribeIntent` report back
/// unchanged, the optional collections of the intent included: a member the request named
/// is reported as it was given, and one it did not name is reported not at all.
const ECHOED_BY_DESCRIBE: [&str; 8] = [
    "intentName",
    "intentDisplayName",
    "description",
    "parentIntentSignature",
    "dialogCodeHook",
    "fulfillmentCodeHook",
    "intentConfirmationSetting",
    "intentClosingSetting",
];

/// The list members of an intent, which both a create and a describe echo back exactly as
/// the request supplied them.
const HELD_LISTS: [&str; 3] = ["sampleUtterances", "inputContexts", "outputContexts"];

/// `CreateIntent`'s URI:
/// `PUT /bots/{botId}/botversions/{botVersion}/botlocales/{localeId}/intents`.
pub(crate) fn intents_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    format!("/bots/{bot_id}/botversions/{bot_version}/botlocales/{locale_id}/intents")
}

/// `DescribeIntent`'s URI, which adds the `intentId` to [`intents_uri`]. `UpdateIntent`
/// is the same URI under `PUT`.
pub(crate) fn intent_uri(
    bot_id: &str,
    bot_version: &str,
    locale_id: &str,
    intent_id: &str,
) -> String {
    format!("{}/{intent_id}", intents_uri(bot_id, bot_version, locale_id))
}

/// `BuildBotLocale`'s URI, which is `DescribeBotLocale`'s under `POST`.
pub(crate) fn build_uri(bot_id: &str, bot_version: &str, locale_id: &str) -> String {
    locale_uri(bot_id, bot_version, locale_id)
}

/// A `CreateIntent` request body carrying the required `intentName` plus `extra`.
pub(crate) fn intent_body(name: &str, extra: Value) -> Value {
    let mut body = json!({ "intentName": name });
    let object = body.as_object_mut().expect("the body is a JSON object");
    for (key, value) in extra.as_object().expect("extras are a JSON object") {
        object.insert(key.clone(), value.clone());
    }
    body
}

/// Create a bot and one locale on its `DRAFT` version, and return the minted `botId`.
async fn host_locale(router: &MultiServiceRouter, bot_name: &str, locale_id: &str) -> String {
    let bot_id = host_bot(router, bot_name).await;
    let (status, created) = call(
        router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body(locale_id, 0.4, json!({}))),
    )
    .await;
    assert_eq!(
        status, 202,
        "locale {locale_id}: expected CreateBotLocale to answer 202, got {status} {created:?}"
    );
    bot_id
}

/// Create an intent, assert it was accepted, and return its minted id.
pub(crate) async fn create_intent(
    router: &MultiServiceRouter,
    bot_id: &str,
    locale_id: &str,
    body: &Value,
) -> String {
    let (status, created) = call(
        router,
        "PUT",
        &intents_uri(bot_id, "DRAFT", locale_id),
        Some(body.clone()),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateIntent {body:?}: expected 200, got {status} {created:?}"
    );
    text(&created, "intentId")
}

/// One count `DescribeBotLocale` reports for a locale, or `i64::MIN` when it reports
/// none — which is itself a divergence, since the member is a NUMBER of records.
async fn locale_count(
    router: &MultiServiceRouter,
    bot_id: &str,
    locale_id: &str,
    name: &str,
) -> i64 {
    let (status, described) =
        call(router, "GET", &locale_uri(bot_id, "DRAFT", locale_id), None).await;
    assert_eq!(
        status, 200,
        "expected DescribeBotLocale to answer 200, got {status} {described:?}"
    );
    member(&described, name).as_i64().unwrap_or(i64::MIN)
}

/// An intent name of exactly `len` characters satisfying the modelled `Name` pattern
/// `^([0-9a-zA-Z][_-]?){1,100}$` (`smithy_query(query="shape",shape="Name")`).
fn name_of_length(len: usize) -> String {
    "OrderPizza".chars().cycle().take(len).collect()
}

/// The table every round-trip assertion runs over: rows differ in which optional members
/// are set, in how many sample utterances and contexts the intent carries, in the length
/// of its name and description (each at its published maximum) and in whether it is based
/// on a built-in intent.
fn intent_cases() -> Vec<(&'static str, Value)> {
    let many_utterances: Value = (0..25)
        .map(|index| json!({ "utterance": format!("I want option {index}") }))
        .collect();

    vec![
        (
            "only the required member",
            intent_body("MinimalIntent", json!({})),
        ),
        (
            "sample utterances and a description",
            intent_body(
                "OrderPizza",
                json!({
                    "description": "order a pizza",
                    "sampleUtterances": [
                        { "utterance": "I want to order a pizza" },
                        { "utterance": "Can I order a {PizzaSize} pizza" },
                    ],
                }),
            ),
        ),
        (
            "a display name and many sample utterances",
            intent_body(
                "PickOption",
                json!({
                    "intentDisplayName": "Pick an option",
                    "sampleUtterances": many_utterances,
                }),
            ),
        ),
        (
            "code hooks on both sides of fulfillment",
            intent_body(
                "BookTrip",
                json!({
                    "dialogCodeHook": { "enabled": true },
                    "fulfillmentCodeHook": { "enabled": true },
                }),
            ),
        ),
        (
            "input and output contexts at their published maxima",
            intent_body(
                "ResumeOrder",
                json!({
                    "inputContexts": (0..5)
                        .map(|index| json!({ "name": format!("InputContext{index}") }))
                        .collect::<Value>(),
                    "outputContexts": (0..10)
                        .map(|index| json!({
                            "name": format!("OutputContext{index}"),
                            "timeToLiveInSeconds": 60,
                            "turnsToLive": 2,
                        }))
                        .collect::<Value>(),
                }),
            ),
        ),
        (
            "an intent based on a built-in intent",
            intent_body(
                "Help_Intent",
                json!({ "parentIntentSignature": "AMAZON.HelpIntent" }),
            ),
        ),
        (
            "a closing response the bot sends when the intent is done",
            intent_body(
                "CancelOrder",
                json!({
                    "intentClosingSetting": {
                        "closingResponse": {
                            "messageGroups": [{
                                "message": { "plainTextMessage": { "value": "Your order is cancelled." } },
                            }],
                            "allowInterrupt": true,
                        },
                        "active": true,
                    },
                }),
            ),
        ),
        (
            "a name and a description at their published maximum lengths",
            intent_body(
                &name_of_length(100),
                json!({ "description": "d".repeat(2_000) }),
            ),
        ),
    ]
}

#[tokio::test]
async fn a_created_intent_is_stored_and_read_back_through_its_own_triple() {
    let router = emulator();
    let bot_id = host_locale(&router, "IntentRoundTripBot", "en_US").await;

    let mut created: Vec<(String, String)> = Vec::new();

    for (case, request) in intent_cases() {
        let (status, answered) = call(
            &router,
            "PUT",
            &intents_uri(&bot_id, "DRAFT", "en_US"),
            Some(request.clone()),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateIntent to answer 200, got {status} {answered:?}"
        );
        let intent_id = text(&answered, "intentId");
        // The modelled `Id` shape: exactly 10 characters from `[0-9a-zA-Z]`.
        assert!(
            intent_id.len() == 10 && intent_id.chars().all(char::is_alphanumeric),
            "case {case:?}: expected a 10-character alphanumeric intentId, got {intent_id:?}"
        );
        assert_eq!(
            text(&answered, "botId"),
            bot_id,
            "case {case:?}: CreateIntent must report the bot it was called on, got {answered:?}"
        );
        assert_eq!(
            text(&answered, "localeId"),
            "en_US",
            "case {case:?}: CreateIntent must report the locale it was called on, got {answered:?}"
        );
        let created_at = seconds(&answered, "creationDateTime");
        assert!(
            created_at > 0.0,
            "case {case:?}: creationDateTime must be recorded, got {answered:?}"
        );
        for name in ECHOED_BY_DESCRIBE {
            assert_eq!(
                member(&answered, name),
                member(&request, name),
                "case {case:?}: CreateIntent must report the stored {name}, got {answered:?}"
            );
        }
        for name in HELD_LISTS {
            assert_eq!(
                member(&answered, name),
                member(&request, name),
                "case {case:?}: CreateIntent must report the {name} it was given, got \
                 {answered:?}"
            );
        }

        // READ BACK — the stored record, member for member.
        let (status, described) = call(
            &router,
            "GET",
            &intent_uri(&bot_id, "DRAFT", "en_US", &intent_id),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeIntent to answer 200, got {status} {described:?}"
        );
        for name in ECHOED_BY_DESCRIBE {
            assert_eq!(
                member(&described, name),
                member(&request, name),
                "case {case:?}: DescribeIntent must report the stored {name}, got {described:?}"
            );
        }
        for name in HELD_LISTS {
            assert_eq!(
                member(&described, name),
                member(&request, name),
                "case {case:?}: DescribeIntent must report the stored {name}, got \
                 {described:?}"
            );
        }
        assert_eq!(
            text(&described, "intentId"),
            intent_id,
            "case {case:?}: DescribeIntent must report the id it was asked about"
        );
        assert!(
            (seconds(&described, "creationDateTime") - created_at).abs() < 1e-3,
            "case {case:?}: creationDateTime must be the stored one, got {described:?}"
        );
        assert!(
            seconds(&described, "lastUpdatedDateTime") >= created_at,
            "case {case:?}: lastUpdatedDateTime must not precede creationDateTime, got \
             {described:?}"
        );

        created.push((intent_id, text(&request, "intentName")));
    }

    // Every id minted is distinct, and each intent is still its own record: creating
    // later ones changed none of the earlier.
    let ids: BTreeSet<&str> = created.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        ids.len(),
        created.len(),
        "every CreateIntent must mint its own intentId, got {created:?}"
    );
    for (intent_id, intent_name) in &created {
        let (status, described) = call(
            &router,
            "GET",
            &intent_uri(&bot_id, "DRAFT", "en_US", intent_id),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "intent {intent_id}: every intent of the locale stays readable, got {status} \
             {described:?}"
        );
        assert_eq!(
            &text(&described, "intentName"),
            intent_name,
            "intent {intent_id}: expected the name it was created with, got {described:?}"
        );
    }
}

#[tokio::test]
async fn a_locale_is_created_with_its_fallback_intent_and_counts_what_it_holds() {
    let router = emulator();
    let bot_id = host_locale(&router, "IntentCountingBot", "en_US").await;

    // A locale nothing was added to already holds the fallback intent Amazon Lex adds
    // as it creates the locale, and no slot type.
    assert_eq!(
        locale_count(&router, &bot_id, "en_US", "intentsCount").await,
        1,
        "a new locale must report the fallback intent it was created with"
    );
    assert_eq!(
        locale_count(&router, &bot_id, "en_US", "slotTypesCount").await,
        0,
        "a new locale holds no slot type, which is a count of zero rather than no count"
    );

    // Each create adds exactly one to the count of the locale it was called on.
    let names = ["First_Intent", "Second_Intent", "Third_Intent"];
    for (added, name) in names.iter().enumerate() {
        create_intent(&router, &bot_id, "en_US", &intent_body(name, json!({}))).await;
        let expected = i64::try_from(added).expect("the row index is small") + 2;
        assert_eq!(
            locale_count(&router, &bot_id, "en_US", "intentsCount").await,
            expected,
            "after creating {name} the locale must report {expected} intents"
        );
    }

    // Another locale of the same bot counts only its own.
    let (status, created) = call(
        &router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body("de_DE", 0.4, json!({}))),
    )
    .await;
    assert_eq!(status, 202, "the second locale must be created, got {created:?}");
    assert_eq!(
        locale_count(&router, &bot_id, "de_DE", "intentsCount").await,
        1,
        "a second locale holds its own fallback intent and none of the first locale's"
    );

    // The name Amazon Lex gave that fallback intent is taken, like any other.
    let (status, refused) = call(
        &router,
        "PUT",
        &intents_uri(&bot_id, "DRAFT", "en_US"),
        Some(intent_body(state::FALLBACK_INTENT_NAME, json!({}))),
    )
    .await;
    assert_eq!(
        status, 400,
        "the fallback intent's name is already in the locale, got {status} {refused:?}"
    );
    assert_eq!(
        error_code(&refused),
        "ValidationException",
        "expected ValidationException for a name the locale carries, got {refused:?}"
    );
}

#[tokio::test]
async fn an_intent_is_created_once_per_locale_and_only_on_a_locale_that_exists() {
    let router = emulator();
    let bot_id = host_locale(&router, "ScopedIntentBot", "en_US").await;
    let other_bot_id = host_locale(&router, "OtherScopedIntentBot", "en_US").await;

    let first = intent_body("OrderPizza", json!({ "description": "the stored intent" }));
    let intent_id = create_intent(&router, &bot_id, "en_US", &first).await;

    // A second create under the same name in the same locale is refused, and the stored
    // intent is left as it was.
    let (status, refused) = call(
        &router,
        "PUT",
        &intents_uri(&bot_id, "DRAFT", "en_US"),
        Some(intent_body("OrderPizza", json!({ "description": "the losing intent" }))),
    )
    .await;
    assert_eq!(
        status, 400,
        "a duplicate intentName must be refused, got {status} {refused:?}"
    );
    let (_, described) = call(
        &router,
        "GET",
        &intent_uri(&bot_id, "DRAFT", "en_US", &intent_id),
        None,
    )
    .await;
    assert_eq!(
        text(&described, "description"),
        "the stored intent",
        "the refused create must not have overwritten the stored intent, got {described:?}"
    );

    // The same name in ANOTHER locale, or on another bot, is a different intent.
    let (status, created) = call(
        &router,
        "PUT",
        &locales_uri(&bot_id, "DRAFT"),
        Some(locale_body("ja_JP", 0.4, json!({}))),
    )
    .await;
    assert_eq!(status, 202, "the second locale must be created, got {created:?}");
    for (case, bot, locale) in [
        ("another locale of the same bot", bot_id.as_str(), "ja_JP"),
        ("another bot", other_bot_id.as_str(), "en_US"),
    ] {
        let (status, created) = call(
            &router,
            "PUT",
            &intents_uri(bot, "DRAFT", locale),
            Some(first.clone()),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the same intentName elsewhere must be accepted, got {status} \
             {created:?}"
        );
    }

    // Every triple but its own misses.
    let misses: [(&str, String); 3] = [
        (
            "another bot",
            intent_uri(&other_bot_id, "DRAFT", "en_US", &intent_id),
        ),
        (
            "another locale of the same bot",
            intent_uri(&bot_id, "DRAFT", "ja_JP", &intent_id),
        ),
        (
            "an intent id never minted",
            intent_uri(&bot_id, "DRAFT", "en_US", "ABCDEFGHIJ"),
        ),
    ];
    for (case, uri) in misses {
        let (status, response) = call(&router, "GET", &uri, None).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected DescribeIntent to answer 404, got {status} {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {response:?}"
        );
    }

    // An intent can only be added to a locale that exists.
    let (status, refused) = call(
        &router,
        "PUT",
        &intents_uri(&bot_id, "DRAFT", "nl_NL"),
        Some(first.clone()),
    )
    .await;
    assert_eq!(
        status, 412,
        "an intent for a locale that does not exist must be refused, got {status} {refused:?}"
    );
    assert_eq!(
        error_code(&refused),
        "PreconditionFailedException",
        "expected PreconditionFailedException for an unknown locale, got {refused:?}"
    );

    // An intent is defined inside its bot, so deleting the bot takes it too.
    let (status, _) = call(&router, "DELETE", &format!("/bots/{bot_id}"), None).await;
    assert_eq!(status, 202, "deleting the host bot must succeed");
    let (status, response) = call(
        &router,
        "GET",
        &intent_uri(&bot_id, "DRAFT", "en_US", &intent_id),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "a deleted bot's intent must be gone, got {status} {response:?}"
    );
}

#[tokio::test]
async fn a_submitted_build_is_recorded_and_settles_from_building_to_built() {
    let router = emulator();
    let bot_id = host_locale(&router, "BuildingBot", "en_US").await;
    // This suite's subject is the transition a submitted build makes, so the locale is
    // given the one thing a build needs to succeed: a custom intent with an utterance.
    // The buildability rule itself is asserted in the `locale_build_outcome` suite.
    create_intent(
        &router,
        &bot_id,
        "en_US",
        &intent_body(
            "OrderPizza",
            json!({ "sampleUtterances": [{ "utterance": "I want to order a pizza" }] }),
        ),
    )
    .await;

    // Nothing has been submitted for a freshly created locale.
    let (_, described) = call(&router, "GET", &locale_uri(&bot_id, "DRAFT", "en_US"), None).await;
    assert_eq!(
        member(&described, "lastBuildSubmittedDateTime"),
        Value::Null,
        "a locale never submitted for building has no build timestamp, got {described:?}"
    );

    let (status, built) = call(
        &router,
        "POST",
        &build_uri(&bot_id, "DRAFT", "en_US"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 202,
        "expected BuildBotLocale to answer 202, got {status} {built:?}"
    );
    assert_eq!(
        text(&built, "botLocaleStatus"),
        state::BOT_LOCALE_STATUS_BUILDING,
        "a submitted build reports the transient status, got {built:?}"
    );
    let submitted_at = seconds(&built, "lastBuildSubmittedDateTime");
    assert!(
        submitted_at > 0.0,
        "the submission instant must be reported, got {built:?}"
    );
    for name in ["botId", "botVersion", "localeId"] {
        assert_eq!(
            text(&built, name),
            match name {
                "botId" => bot_id.clone(),
                "botVersion" => "DRAFT".to_string(),
                _ => "en_US".to_string(),
            },
            "BuildBotLocale must report the {name} it was called on, got {built:?}"
        );
    }

    // Straight after the submission the caller still observes the transient status, and
    // the build timestamp is the one the submission reported.
    let (_, described) = call(&router, "GET", &locale_uri(&bot_id, "DRAFT", "en_US"), None).await;
    assert_eq!(
        text(&described, "botLocaleStatus"),
        state::BOT_LOCALE_STATUS_BUILDING,
        "a locale read back immediately must still be Building, got {described:?}"
    );
    assert!(
        (seconds(&described, "lastBuildSubmittedDateTime") - submitted_at).abs() < 1e-3,
        "DescribeBotLocale must report the stored build timestamp, got {described:?}"
    );

    // Past the due instant the transition the clock owed is materialised.
    tokio::time::sleep(state::BUILD_SETTLES_AFTER + Duration::from_millis(150)).await;
    let (_, described) = call(&router, "GET", &locale_uri(&bot_id, "DRAFT", "en_US"), None).await;
    assert_eq!(
        text(&described, "botLocaleStatus"),
        state::BOT_LOCALE_STATUS_BUILT,
        "a built locale past its due instant must be Built, got {described:?}"
    );

    // A second build is submitted from the settled locale, and moves it back to Building
    // under a timestamp no earlier than the first.
    let (status, rebuilt) = call(
        &router,
        "POST",
        &build_uri(&bot_id, "DRAFT", "en_US"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 202,
        "a locale that was built can be built again, got {status} {rebuilt:?}"
    );
    assert_eq!(
        text(&rebuilt, "botLocaleStatus"),
        state::BOT_LOCALE_STATUS_BUILDING,
        "a resubmitted build reports the transient status, got {rebuilt:?}"
    );
    assert!(
        seconds(&rebuilt, "lastBuildSubmittedDateTime") >= submitted_at,
        "the second submission cannot precede the first, got {rebuilt:?}"
    );

    // A locale the store holds nothing under is not built.
    for (case, uri) in [
        ("a locale never created", build_uri(&bot_id, "DRAFT", "nl_NL")),
        ("a bot that does not exist", build_uri("ABCDEFGHIJ", "DRAFT", "en_US")),
    ] {
        let (status, refused) = call(&router, "POST", &uri, Some(json!({}))).await;
        assert_eq!(
            status, 412,
            "case {case:?}: expected BuildBotLocale to refuse with 412, got {status} {refused:?}"
        );
        assert_eq!(
            error_code(&refused),
            "PreconditionFailedException",
            "case {case:?}: expected PreconditionFailedException, got {refused:?}"
        );
    }
}

/// The intent names `ListIntents` reports for one locale, in the order it reports them,
/// together with the `nextToken` it handed back.
async fn listed_intents(
    router: &MultiServiceRouter,
    bot_id: &str,
    locale_id: &str,
    request: Value,
) -> (Vec<String>, Option<String>) {
    let (status, listed) = call(
        router,
        "POST",
        &intents_uri(bot_id, "DRAFT", locale_id),
        Some(request.clone()),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListIntents {request:?}: expected 200, got {status} {listed:?}"
    );
    assert_eq!(
        (text(&listed, "botId"), text(&listed, "localeId")),
        (bot_id.to_string(), locale_id.to_string()),
        "ListIntents {request:?}: the response must name the locale it listed, got {listed:?}"
    );
    let names = member(&listed, "intentSummaries")
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|summary| text(summary, "intentName"))
        .collect();
    let next = member(&listed, "nextToken").as_str().map(str::to_string);
    (names, next)
}

/// A listing is built from the stored intents of the one locale the URI names: filtered,
/// ordered by the attribute the request asks for and paged, with the remainder reachable
/// through the opaque token it hands back.
///
/// The table spans what the rule generalises over — no filter and each modelled filter
/// operator, each modelled sort attribute in each order, and a page size smaller than what
/// the locale holds — and the rows that name another locale cover the scoping.
#[tokio::test]
async fn a_listing_reports_the_stored_intents_filtered_ordered_and_paged() {
    let router = emulator();
    let bot_id = host_bot(&router, "ListIntentsBot").await;
    for locale_id in ["en_US", "de_DE"] {
        let (status, created) = call(
            &router,
            "PUT",
            &locales_uri(&bot_id, "DRAFT"),
            Some(locale_body(locale_id, 0.4, json!({}))),
        )
        .await;
        assert_eq!(
            status, 202,
            "expected locale {locale_id} to be created, got {status} {created:?}"
        );
    }
    // The locale is created with the fallback intent Amazon Lex adds to it, so these three
    // are what a listing reports beside it.
    for intent_name in ["Alpha", "Beta", "Gamma"] {
        create_intent(&router, &bot_id, "en_US", &intent_body(intent_name, json!({}))).await;
    }
    create_intent(&router, &bot_id, "de_DE", &intent_body("Delta", json!({}))).await;

    let fallback = state::FALLBACK_INTENT_NAME.to_string();
    // (case, the locale listed, the request, the names it must report in that order)
    let cases: [(&str, &str, Value, Vec<String>); 6] = [
        (
            "every intent of the locale, in the default order",
            "en_US",
            json!({}),
            vec![
                "Alpha".to_string(),
                "Beta".to_string(),
                fallback.clone(),
                "Gamma".to_string(),
            ],
        ),
        (
            "by name, descending",
            "en_US",
            json!({ "sortBy": { "attribute": "IntentName", "order": "Descending" } }),
            vec![
                "Gamma".to_string(),
                fallback.clone(),
                "Beta".to_string(),
                "Alpha".to_string(),
            ],
        ),
        (
            "by the instant each was last updated, which is the order they were created in",
            "en_US",
            json!({ "sortBy": { "attribute": "LastUpdatedDateTime", "order": "Ascending" } }),
            vec![
                fallback.clone(),
                "Alpha".to_string(),
                "Beta".to_string(),
                "Gamma".to_string(),
            ],
        ),
        (
            "the one intent whose name equals the filter",
            "en_US",
            json!({
                "filters": [{ "name": "IntentName", "values": ["Beta"], "operator": "EQ" }],
            }),
            vec!["Beta".to_string()],
        ),
        (
            "the intents whose name contains the filter",
            "en_US",
            json!({
                "filters": [{ "name": "IntentName", "values": ["mm"], "operator": "CO" }],
            }),
            vec!["Gamma".to_string()],
        ),
        (
            "another locale of the same bot, which holds its own intents alone",
            "de_DE",
            json!({}),
            vec!["Delta".to_string(), fallback.clone()],
        ),
    ];

    for (case, locale_id, request, expected) in cases {
        let (names, next) = listed_intents(&router, &bot_id, locale_id, request).await;
        assert_eq!(
            (names, next),
            (expected, None),
            "case {case:?}: the listing must report the stored intents in that order"
        );
    }

    // A page smaller than what the locale holds is handed back with a token, and the token
    // resumes the listing at the entry after the page.
    let (first, token) = listed_intents(&router, &bot_id, "en_US", json!({ "maxResults": 2 })).await;
    assert_eq!(
        first,
        vec!["Alpha".to_string(), "Beta".to_string()],
        "a page must hold no more than the size asked for"
    );
    let token = token.unwrap_or_else(|| panic!("a page that left a remainder must hand back a token"));
    let (rest, next) = listed_intents(
        &router,
        &bot_id,
        "en_US",
        json!({ "maxResults": 2, "nextToken": token }),
    )
    .await;
    assert_eq!(
        (rest, next),
        (vec![fallback, "Gamma".to_string()], None),
        "the token must resume the listing at the entry after the page"
    );

    // A value outside a modelled enumeration, or outside the modelled `maxResults` range,
    // is refused rather than ignored.
    let refusals: [(&str, Value); 5] = [
        (
            "a sort attribute outside the modelled enum",
            json!({ "sortBy": { "attribute": "IntentId", "order": "Ascending" } }),
        ),
        (
            "a sort order outside the modelled enum",
            json!({ "sortBy": { "attribute": "IntentName", "order": "Rising" } }),
        ),
        (
            "a filter name outside the modelled enum",
            json!({
                "filters": [{ "name": "IntentId", "values": ["Beta"], "operator": "EQ" }],
            }),
        ),
        (
            "a filter operator outside the modelled enum",
            json!({
                "filters": [{ "name": "IntentName", "values": ["Beta"], "operator": "NE" }],
            }),
        ),
        (
            "a next token this operation did not issue",
            json!({ "nextToken": "not-a-token" }),
        ),
    ];
    for (case, request) in refusals {
        let (status, refused) = call(
            &router,
            "POST",
            &intents_uri(&bot_id, "DRAFT", "en_US"),
            Some(request),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused)),
            (400, "ValidationException"),
            "case {case:?}: expected the listing to be refused, got {status} {refused:?}"
        );
    }
}

/// `ListIntents` is a POST on `CreateIntent`'s URI; `body` carries the sort, filter and
/// paging members of the listing.
async fn list_intents(
    router: &MultiServiceRouter,
    bot_id: &str,
    locale_id: &str,
    body: Value,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &intents_uri(bot_id, "DRAFT", locale_id),
        Some(body),
    )
    .await
}

/// The `intentName`s a listing reported, in the order it put them in.
fn listed_names(listed: &Value) -> Vec<String> {
    member(listed, "intentSummaries")
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| text(entry, "intentName"))
                .collect()
        })
        .unwrap_or_default()
}

/// The `intentId`s a listing reported.
fn listed_ids(listed: &Value) -> BTreeSet<String> {
    member(listed, "intentSummaries")
        .as_array()
        .map(|entries| entries.iter().map(|entry| text(entry, "intentId")).collect())
        .unwrap_or_default()
}

/// The one summary of a listing carrying that `intentName`, or `Value::Null` when the
/// listing reported none — which is itself a divergence wherever it is asserted on.
fn summary_named(listed: &Value, intent_name: &str) -> Value {
    member(listed, "intentSummaries")
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| text(entry, "intentName") == intent_name)
                .cloned()
        })
        .unwrap_or(Value::Null)
}

/// The intent definitions every summary assertion runs over: rows differ in which of the
/// members a summary carries the create supplied — the display name, the description, the
/// built-in intent an intent is based on, and the two context lists
/// (`smithy_query(query="shape",shape="IntentSummary")`).
fn summarised_intents() -> Vec<(&'static str, Value)> {
    vec![
        (
            "only the required member",
            intent_body("Alpha_Intent", json!({})),
        ),
        (
            "a description and a display name",
            intent_body(
                "Beta_Intent",
                json!({
                    "description": "what the caller asked for",
                    "intentDisplayName": "Beta",
                }),
            ),
        ),
        (
            "an intent based on a built-in intent",
            intent_body(
                "Gamma_Intent",
                json!({ "parentIntentSignature": "AMAZON.HelpIntent" }),
            ),
        ),
        (
            "the contexts that gate the intent and the ones it activates",
            intent_body(
                "Delta_Intent",
                json!({
                    "inputContexts": [{ "name": "OrderStarted" }],
                    "outputContexts": [{
                        "name": "OrderPlaced",
                        "timeToLiveInSeconds": 60,
                        "turnsToLive": 2,
                    }],
                }),
            ),
        ),
    ]
}

/// Every entry of a listing reports the stored definition of an intent of the one bot and
/// locale the URI names, and its `intentId` is the id that intent reads back under — so a
/// listed entry is a stored record rather than something the listing made up.
///
/// A second bot holds the SAME locale under the SAME intent names, which is what makes the
/// scoping observable: the two listings report the same names and no shared id.
#[tokio::test]
async fn every_summary_reports_the_stored_definition_of_an_intent_of_the_listed_locale() {
    let router = emulator();
    let bot_id = host_locale(&router, "SummarisedIntentBot", "en_US").await;
    let other_bot = host_locale(&router, "OtherSummarisedIntentBot", "en_US").await;
    for (_, body) in summarised_intents() {
        create_intent(&router, &bot_id, "en_US", &body).await;
        create_intent(&router, &other_bot, "en_US", &body).await;
    }

    let (status, listed) = list_intents(&router, &bot_id, "en_US", json!({})).await;
    assert_eq!(
        status, 200,
        "expected ListIntents to answer 200, got {status} {listed:?}"
    );

    for (case, body) in summarised_intents() {
        let intent_name = text(&body, "intentName");
        let summary = summary_named(&listed, &intent_name);
        // A member the create did not supply has no value anywhere, so comparing the
        // summary against the request body covers both what is reported and what is not.
        for field in [
            "intentDisplayName",
            "description",
            "parentIntentSignature",
            "inputContexts",
            "outputContexts",
        ] {
            assert_eq!(
                member(&summary, field),
                member(&body, field),
                "case {case:?}: the summary must report the stored {field}, got {summary:?}"
            );
        }
        assert!(
            member(&summary, "lastUpdatedDateTime").as_f64().is_some(),
            "case {case:?}: the summary must report when the intent was last updated, got {summary:?}"
        );

        let intent_id = text(&summary, "intentId");
        let (status, described) = call(
            &router,
            "GET",
            &intent_uri(&bot_id, "DRAFT", "en_US", &intent_id),
            None,
        )
        .await;
        assert_eq!(
            (status, text(&described, "intentName")),
            (200, intent_name.clone()),
            "case {case:?}: a listed intentId must read back as that intent, got {status} {described:?}"
        );
    }

    let (_, other_listed) = list_intents(&router, &other_bot, "en_US", json!({})).await;
    assert_eq!(
        listed_names(&listed).into_iter().collect::<BTreeSet<_>>(),
        listed_names(&other_listed)
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "both bots hold the same intent names, got {listed:?} and {other_listed:?}"
    );
    let shared: Vec<String> = listed_ids(&listed)
        .intersection(&listed_ids(&other_listed))
        .cloned()
        .collect();
    assert!(
        shared.is_empty(),
        "an intent of another bot must not be listed, shared ids {shared:?}"
    );
}

/// Paging walks the listing ONCE, in the order the request asked for, whatever the page
/// size: rows differ in the page size — one entry per page, a few, exactly what the locale
/// holds and more than that — and in the attribute and the direction the order is taken
/// from, which is what makes the total order the token resumes against observable.
#[tokio::test]
async fn paging_walks_the_listing_once_whatever_the_page_size() {
    let router = emulator();
    let bot_id = host_locale(&router, "PagedIntentListingBot", "en_US").await;
    for index in 0..6 {
        create_intent(
            &router,
            &bot_id,
            "en_US",
            &intent_body(&format!("Intent_{index}"), json!({})),
        )
        .await;
    }
    // The locale was created with the fallback intent Amazon Lex adds to it, so that is
    // one more than the intents created here.
    let held = 7_usize;

    let orders: [(&str, Value); 4] = [
        (
            "by name, ascending",
            json!({ "attribute": "IntentName", "order": "Ascending" }),
        ),
        (
            "by name, descending",
            json!({ "attribute": "IntentName", "order": "Descending" }),
        ),
        (
            "by last update, ascending",
            json!({ "attribute": "LastUpdatedDateTime", "order": "Ascending" }),
        ),
        (
            "by last update, descending",
            json!({ "attribute": "LastUpdatedDateTime", "order": "Descending" }),
        ),
    ];

    for (order_case, sort_by) in &orders {
        let (status, whole) = list_intents(
            &router,
            &bot_id,
            "en_US",
            json!({ "sortBy": sort_by.clone() }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {order_case:?}: expected 200, got {status} {whole:?}"
        );
        let expected = listed_names(&whole);
        assert_eq!(
            expected.len(),
            held,
            "case {order_case:?}: the locale holds {held} intents, got {expected:?}"
        );

        for page_size in [1_usize, 2, 3, held, held + 5] {
            let case = format!("{order_case} in pages of {page_size}");
            let mut walked: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0_usize;
            loop {
                let mut body = json!({ "maxResults": page_size, "sortBy": sort_by.clone() });
                if let Some(token) = &token {
                    body["nextToken"] = json!(token);
                }
                let (status, page) = list_intents(&router, &bot_id, "en_US", body).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200, got {status} {page:?}"
                );
                let names = listed_names(&page);
                assert!(
                    names.len() <= page_size,
                    "case {case:?}: a page holds at most {page_size} entries, got {names:?}"
                );
                walked.extend(names);
                pages += 1;
                assert!(
                    pages <= held + 1,
                    "case {case:?}: paging must terminate, walked {walked:?}"
                );
                match member(&page, "nextToken").as_str() {
                    Some(next) => token = Some(next.to_string()),
                    None => break,
                }
            }
            assert_eq!(
                walked, expected,
                "case {case:?}: paging must walk the listing once, in order, got {walked:?}"
            );
        }
    }
}

/// A page size is served at each published bound of the modelled `maxResults` range
/// (`MaxResults`, range 1..1000) and refused outside it rather than clamped, and a token
/// is handed back only when the page left a remainder.
#[tokio::test]
async fn a_page_size_is_served_at_each_published_bound_and_refused_outside_it() {
    let router = emulator();
    let bot_id = host_locale(&router, "BoundedIntentListingBot", "en_US").await;
    for index in 0..3 {
        create_intent(
            &router,
            &bot_id,
            "en_US",
            &intent_body(&format!("Bounded_{index}"), json!({})),
        )
        .await;
    }
    // Those three plus the fallback intent the locale was created with.
    let held = 4_usize;

    // (case, the page size asked for, how many entries that page holds)
    let served: [(&str, usize, usize); 3] = [
        ("the published minimum", 1, 1),
        ("a size the whole listing fits in", held, held),
        ("the published maximum", 1_000, held),
    ];
    for (case, page_size, expected) in served {
        let (status, page) = list_intents(
            &router,
            &bot_id,
            "en_US",
            json!({ "maxResults": page_size }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} {page:?}"
        );
        assert_eq!(
            listed_names(&page).len(),
            expected,
            "case {case:?}: expected {expected} entries, got {page:?}"
        );
        assert_eq!(
            member(&page, "nextToken").is_string(),
            expected < held,
            "case {case:?}: a token is handed back only for a remainder, got {page:?}"
        );
    }

    for (case, page_size) in [
        ("one below the published minimum", 0),
        ("one above the published maximum", 1_001),
    ] {
        let (status, refused) = list_intents(
            &router,
            &bot_id,
            "en_US",
            json!({ "maxResults": page_size }),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused)),
            (400, "ValidationException"),
            "case {case:?}: a page size outside the published range must be refused, got {status} {refused:?}"
        );
    }
}

/// A listing REPORTS: it leaves the store as it found it, so what a later caller sees —
/// the listing itself and the count the locale reports — does not depend on how many
/// listings ran, nor on whether one of them was refused, nor on how often a token is used.
#[tokio::test]
async fn listing_the_intents_does_not_change_what_a_later_caller_sees() {
    let router = emulator();
    let bot_id = host_locale(&router, "ReportingIntentListingBot", "en_US").await;
    for name in ["Alpha_Intent", "Beta_Intent", "Gamma_Intent"] {
        create_intent(&router, &bot_id, "en_US", &intent_body(name, json!({}))).await;
    }
    let by_name = json!({ "sortBy": { "attribute": "IntentName", "order": "Ascending" } });
    let (_, before) = list_intents(&router, &bot_id, "en_US", by_name.clone()).await;
    let count_before = locale_count(&router, &bot_id, "en_US", "intentsCount").await;

    // Rows differ in what the listing was asked for, a refused request included.
    let requests: [(&str, Value); 4] = [
        ("the whole listing", json!({})),
        ("one page of it", json!({ "maxResults": 1 })),
        (
            "a filtered listing",
            json!({
                "filters": [{ "name": "IntentName", "values": ["Alpha_Intent"], "operator": "EQ" }],
            }),
        ),
        ("a refused listing", json!({ "nextToken": "not-a-token" })),
    ];
    for (case, request) in requests {
        let (_, answered) = list_intents(&router, &bot_id, "en_US", request).await;
        let (_, after) = list_intents(&router, &bot_id, "en_US", by_name.clone()).await;
        assert_eq!(
            member(&after, "intentSummaries"),
            member(&before, "intentSummaries"),
            "case {case:?}: the listing must leave the stored intents as they were, got {after:?} after {answered:?}"
        );
        assert_eq!(
            locale_count(&router, &bot_id, "en_US", "intentsCount").await,
            count_before,
            "case {case:?}: the listing must not change the count the locale reports"
        );
    }

    // The same token resumes the same page however often it is used.
    let paged = json!({
        "maxResults": 2,
        "sortBy": { "attribute": "IntentName", "order": "Ascending" },
    });
    let (_, first) = list_intents(&router, &bot_id, "en_US", paged).await;
    let token = member(&first, "nextToken")
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!("a page that left a remainder must hand back a token, got {first:?}")
        });
    let resumed = json!({
        "maxResults": 2,
        "sortBy": { "attribute": "IntentName", "order": "Ascending" },
        "nextToken": token,
    });
    let (_, once) = list_intents(&router, &bot_id, "en_US", resumed.clone()).await;
    let (_, twice) = list_intents(&router, &bot_id, "en_US", resumed).await;
    assert_eq!(
        member(&once, "intentSummaries"),
        member(&twice, "intentSummaries"),
        "a token must resume the same page each time it is used, got {once:?} then {twice:?}"
    );
}
