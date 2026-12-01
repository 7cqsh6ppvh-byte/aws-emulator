// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack whose `AWS::Lex::Bot` declares, inside one of its `BotLocales`, the
//! intent Amazon Lex itself provisions into every new locale — the locale's fallback intent,
//! named `FallbackIntent` and based on `AMAZON.FallbackIntent`.
//!
//! The rule under test: **CloudFormation provisions the children a resource declaration states
//! inside a resource whose own service populates it by RECONCILING a child that service already
//! provisioned — through that service's own update call — rather than creating it a second
//! time**, since the child's name is in use by that very child and a create under it is refused
//! as a taken name. A locale therefore ends up holding exactly the intents the declaration
//! states (its fallback intent among them, once), configured as declared, and the stack reaches
//! `CREATE_COMPLETE`.
//!
//! Two crates have to agree for that to hold (CloudFormation submits the template and makes the
//! calls, the Lex V2 model-building plane serves them, and IAM serves the role the bot runs as),
//! so the suite lives here.
//!
//! The rows differ along what the rule generalises over: where in the declared `Intents` list
//! the already-provisioned child sits (alone, first, last), how many other intents the locale
//! declares beside it, how many locales declare it, which locale ids they are, what the
//! declaration configures on it, and — the negative row — a locale that declares no fallback
//! intent at all, which still holds the one its service provisioned.
//!
//! The boundary the rule does NOT cross is asserted too: a name the locale holds as a DISTINCT
//! intent is still refused, both for a template that declares one name twice and for a
//! `CreateIntent` call a client makes directly against a locale's fallback intent.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, opt_element, outputs_of};

/// The region every request here is signed for, and so the region the stack and its bot belong
/// to.
const REGION: &str = "us-east-1";

/// The signing name the Amazon Lex V2 model-building plane publishes (`sigv4Name: lex`).
const LEX: &str = "lex";

/// The resource type under test, spelled as the "AWS resource and property types reference"
/// spells it.
const BOT: &str = "AWS::Lex::Bot";

/// The intent Amazon Lex provisions into every locale it creates, and the built-in intent that
/// intent is based on — the shape a CloudFormation-defined locale declares it in
/// (`ParentIntentSignature` of the modelled `IntentSignature`).
const FALLBACK_INTENT: &str = "FallbackIntent";
const FALLBACK_SIGNATURE: &str = "AMAZON.FallbackIntent";

/// The working copy every locale and intent is defined in: the modelled `DraftBotVersion` is
/// `^DRAFT$`.
const DRAFT: &str = "DRAFT";

/// How long the suite is willing to wait for a stack operation to settle, and how often it
/// looks again. Generous: settling is a transition the owning service's own clock owes, and the
/// suite waits for the CONDITION rather than for a fixed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one operation of the Lex V2 model-building plane over its restJson1 wire.
async fn lex(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(&value).expect("the request body serializes"))
    });
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("models-v2-lex.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization(LEX))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The `DescribeStacks` answer once the stack rests in a status that is not in progress, or the
/// last one read when the generous deadline passes.
async fn settled_stack(router: &MultiServiceRouter, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        let settled = status != 200
            || opt_element(&body, "StackStatus")
                .is_some_and(|stack_status| !stack_status.ends_with("_IN_PROGRESS"));
        if settled || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Submit the stack and answer its settled `DescribeStacks` body.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    settled_stack(router, stack_name).await
}

/// Every reason the stack's own events carry for a resource that did not come up, which is what
/// a failed deployment has to be diagnosed from.
async fn failure_reasons(router: &MultiServiceRouter, stack_name: &str) -> Vec<String> {
    let (_, events) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
    elements(&events, "ResourceStatusReason")
}

/// The role a Lex bot runs as, declared in every template here so the bot's `RoleArn` is read
/// off a role the SAME stack creates — which is how the canonical template states it.
fn role_declaration() -> Value {
    json!({
        "Type": "AWS::IAM::Role",
        "Properties": {
            "AssumeRolePolicyDocument": {
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": "lexv2.amazonaws.com" },
                    "Action": "sts:AssumeRole",
                }],
            },
        },
    })
}

/// The locale's fallback intent as a CloudFormation-defined locale declares it, optionally
/// carrying the description and the closing response the declaration configures on it.
fn fallback_declaration(description: Option<&str>, closing_message: Option<&str>) -> Value {
    let mut declared = json!({
        "Name": FALLBACK_INTENT,
        "ParentIntentSignature": FALLBACK_SIGNATURE,
    });
    if let Some(text) = description {
        declared["Description"] = json!(text);
    }
    if let Some(message) = closing_message {
        declared["IntentClosingSetting"] = json!({
            "ClosingResponse": {
                "MessageGroupsList": [{
                    "Message": { "PlainTextMessage": { "Value": message } },
                }],
            },
        });
    }
    declared
}

/// One ordinary, caller-defined intent of a locale.
fn caller_intent(name: &str) -> Value {
    json!({
        "Name": name,
        "Description": format!("the {name} intent the stack declares"),
        "SampleUtterances": [{ "Utterance": format!("I want to {name}") }],
    })
}

/// The declared `Name` of one intent declaration.
fn declared_name(intent: &Value) -> String {
    intent
        .get("Name")
        .and_then(Value::as_str)
        .expect("every declaration here states a name")
        .to_string()
}

/// A stack declaring one `AWS::Lex::Bot` with the locales given, each carrying the intents given
/// — the whole template, as JSON.
fn template(bot_name: &str, locales: &[(&str, Vec<Value>)]) -> String {
    let declared: Vec<Value> = locales
        .iter()
        .map(|(locale_id, intents)| {
            json!({
                "LocaleId": locale_id,
                "NluConfidenceThreshold": 0.4,
                "Description": format!("the {locale_id} locale"),
                "Intents": intents,
            })
        })
        .collect();
    json!({
        "Resources": {
            "BotRole": role_declaration(),
            "Bot": {
                "Type": BOT,
                "Properties": {
                    "Name": bot_name,
                    "RoleArn": { "Fn::GetAtt": ["BotRole", "Arn"] },
                    "DataPrivacy": { "ChildDirected": false },
                    "IdleSessionTTLInSeconds": 300,
                    "BotLocales": declared,
                },
            },
        },
        "Outputs": {
            "BotId": { "Value": { "Fn::GetAtt": ["Bot", "Id"] } },
        },
    })
    .to_string()
}

/// `ListIntents`' URI, which `CreateIntent` shares under `PUT`.
fn intents_uri(bot_id: &str, locale_id: &str) -> String {
    format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales/{locale_id}/intents")
}

/// Every intent the locale holds, keyed by name, as `ListIntents` reports them.
async fn held_intents(
    router: &MultiServiceRouter,
    case: &str,
    bot_id: &str,
    locale_id: &str,
) -> Vec<(String, String)> {
    let (status, listed) = lex(
        router,
        "POST",
        &intents_uri(bot_id, locale_id),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListIntents on {locale_id} to answer 200, got {status} with \
         {listed}"
    );
    listed
        .get("intentSummaries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|summary| {
            let name = summary.get("intentName").and_then(Value::as_str)?;
            let intent_id = summary.get("intentId").and_then(Value::as_str)?;
            Some((name.to_string(), intent_id.to_string()))
        })
        .collect()
}

/// The `intentsCount` `DescribeBotLocale` reports for the locale.
async fn intents_count(
    router: &MultiServiceRouter,
    case: &str,
    bot_id: &str,
    locale_id: &str,
) -> i64 {
    let (status, locale) = lex(
        router,
        "GET",
        &format!("/bots/{bot_id}/botversions/{DRAFT}/botlocales/{locale_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeBotLocale on {locale_id} to answer 200, got {status} \
         with {locale}"
    );
    locale
        .get("intentsCount")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {case:?}: no intentsCount reported in {locale}"))
}

/// What one row declares, and so what the locales it declares must end up holding.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    bot_name: &'static str,
    /// `(localeId, the intents the locale declares, in the declared order)`.
    locales: Vec<(&'static str, Vec<Value>)>,
    /// The description the declaration configures on the fallback intent, where it does.
    fallback_description: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        // The shape AWS accepts for a CloudFormation-defined locale at its smallest: the locale
        // declares its fallback intent and nothing else.
        Row {
            case: "the fallback intent alone in one locale",
            stack_name: "lex-fallback-only",
            bot_name: "FallbackOnlyBot",
            locales: vec![("en_US", vec![fallback_declaration(None, None)])],
            fallback_description: None,
        },
        // The fallback intent FIRST, before the caller's own intent.
        Row {
            case: "the fallback intent declared before a caller intent",
            stack_name: "lex-fallback-first",
            bot_name: "FallbackFirstBot",
            locales: vec![(
                "en_US",
                vec![fallback_declaration(None, None), caller_intent("BookTrip")],
            )],
            fallback_description: None,
        },
        // The fallback intent LAST, after two caller intents, in a locale that is not en_US.
        Row {
            case: "the fallback intent declared after two caller intents, in de_DE",
            stack_name: "lex-fallback-last",
            bot_name: "FallbackLastBot",
            locales: vec![(
                "de_DE",
                vec![
                    caller_intent("BookHotel"),
                    caller_intent("BookCar"),
                    fallback_declaration(None, None),
                ],
            )],
            fallback_description: None,
        },
        // The fallback intent CONFIGURED by the declaration, in two locales at once: what the
        // declaration states about it has to reach the intent the locale holds.
        Row {
            case: "a configured fallback intent in each of two locales",
            stack_name: "lex-fallback-configured",
            bot_name: "ConfiguredFallbackBot",
            locales: vec![
                (
                    "en_US",
                    vec![
                        fallback_declaration(
                            Some("the fallback the template configures"),
                            Some("Sorry, I did not understand."),
                        ),
                        caller_intent("OrderPizza"),
                    ],
                ),
                (
                    "fr_FR",
                    vec![fallback_declaration(
                        Some("the fallback the template configures"),
                        Some("Sorry, I did not understand."),
                    )],
                ),
            ],
            fallback_description: Some("the fallback the template configures"),
        },
        // The negative row: a locale that declares NO fallback intent still holds the one its
        // own service provisioned into it, and nothing is reconciled.
        Row {
            case: "a locale declaring no fallback intent",
            stack_name: "lex-no-fallback-declared",
            bot_name: "NoFallbackDeclaredBot",
            locales: vec![("en_US", vec![caller_intent("CheckBalance")])],
            fallback_description: None,
        },
    ]
}

#[tokio::test]
async fn a_declared_fallback_intent_is_reconciled_into_the_locale_that_already_holds_it() {
    for row in rows() {
        let router = build_router();
        let case = row.case;
        let body = create_and_settle(
            &router,
            case,
            row.stack_name,
            &template(row.bot_name, &row.locales),
        )
        .await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the create to complete, got {:?} with reasons {:?}",
            opt_element(&body, "StackStatus"),
            failure_reasons(&router, row.stack_name).await
        );
        let outputs = outputs_of(&body);
        let bot_id = outputs
            .get("BotId")
            .unwrap_or_else(|| panic!("case {case:?}: no BotId output in {body}"))
            .clone();

        for (locale_id, declared) in &row.locales {
            // The locale holds exactly the intents the declaration states, with its fallback
            // intent among them whether the declaration named it or not — and it holds that
            // fallback intent ONCE, so nothing was created beside it.
            let held = held_intents(&router, case, &bot_id, locale_id).await;
            let expected: BTreeSet<String> = declared
                .iter()
                .map(declared_name)
                .chain([FALLBACK_INTENT.to_string()])
                .collect();
            let reported: BTreeSet<String> =
                held.iter().map(|(name, _)| name.clone()).collect();
            assert_eq!(
                reported, expected,
                "case {case:?}: locale {locale_id} must hold exactly the declared intents and \
                 its fallback intent, got {held:?}"
            );
            assert_eq!(
                held.len(),
                expected.len(),
                "case {case:?}: locale {locale_id} must hold each intent once, got {held:?}"
            );
            assert_eq!(
                intents_count(&router, case, &bot_id, locale_id).await,
                i64::try_from(expected.len()).expect("the count is small"),
                "case {case:?}: locale {locale_id} must report the intents it holds, got {held:?}"
            );

            // The fallback intent the locale holds is the locale's fallback intent — based on
            // the built-in it is declared with — and carries what the declaration configured.
            let (_, fallback_id) = held
                .iter()
                .find(|(name, _)| name == FALLBACK_INTENT)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: locale {locale_id} holds no {FALLBACK_INTENT}")
                });
            let (status, described) = lex(
                &router,
                "GET",
                &format!("{}/{fallback_id}", intents_uri(&bot_id, locale_id)),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the fallback intent of {locale_id} to be readable, got \
                 {status} with {described}"
            );
            assert_eq!(
                described.get("parentIntentSignature").and_then(Value::as_str),
                Some(FALLBACK_SIGNATURE),
                "case {case:?}: locale {locale_id}'s fallback intent must be based on the \
                 built-in it is declared with, got {described}"
            );
            assert_eq!(
                described.get("description").and_then(Value::as_str),
                row.fallback_description,
                "case {case:?}: locale {locale_id}'s fallback intent must carry the description \
                 the declaration configured, got {described}"
            );

            // Every caller-declared intent of the locale is its own record, read back under its
            // own id.
            for intent in declared {
                let name = declared_name(intent);
                if name == FALLBACK_INTENT {
                    continue;
                }
                let (_, intent_id) = held
                    .iter()
                    .find(|(held_name, _)| *held_name == name)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: locale {locale_id} holds no {name}")
                    });
                let (status, described) = lex(
                    &router,
                    "GET",
                    &format!("{}/{intent_id}", intents_uri(&bot_id, locale_id)),
                    None,
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected {name} of {locale_id} to be readable, got {status} \
                     with {described}"
                );
                assert_eq!(
                    described.get("intentName").and_then(Value::as_str),
                    Some(name.as_str()),
                    "case {case:?}: expected {name} to be read back under its own id, got \
                     {described}"
                );
            }
        }
    }
}

/// The message the Lex V2 model-building plane answers for a name the locale already holds as a
/// distinct intent, written out here rather than read off the crate so the test pins the
/// wording independently of the code under test: the fixed text, with the requested name as its
/// one substitution.
fn name_taken_message(name: &str) -> String {
    format!("Intent with name {name} already exists. Use another name.")
}

#[tokio::test]
async fn a_name_the_locale_holds_as_a_distinct_intent_is_still_refused() {
    let router = build_router();
    let case = "the same caller intent name declared twice in one locale";
    let stack_name = "lex-duplicate-intent-name";
    let duplicated = "BookTrip";
    let body = create_and_settle(
        &router,
        case,
        stack_name,
        &template(
            "DuplicateIntentBot",
            &[(
                "en_US",
                vec![
                    fallback_declaration(None, None),
                    caller_intent(duplicated),
                    caller_intent(duplicated),
                ],
            )],
        ),
    )
    .await;
    let status = opt_element(&body, "StackStatus").unwrap_or_default();
    assert_ne!(
        status, "CREATE_COMPLETE",
        "case {case:?}: a locale cannot hold one name twice, so the create must not complete, \
         got {body}"
    );
    let reasons = failure_reasons(&router, stack_name).await;
    assert!(
        reasons
            .iter()
            .any(|reason| reason.contains(&name_taken_message(duplicated))),
        "case {case:?}: expected the stack to record the name-taken refusal, got {reasons:?}"
    );

    // And the rule the reconcile does not loosen: a client's OWN `CreateIntent` under the name
    // the locale's fallback intent holds is refused, as any name in use in the locale is.
    let deployed = create_and_settle(
        &router,
        "a locale whose fallback intent a client then re-creates",
        "lex-fallback-then-create",
        &template(
            "FallbackThenCreateBot",
            &[("en_US", vec![fallback_declaration(None, None)])],
        ),
    )
    .await;
    assert_eq!(
        opt_element(&deployed, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "expected the single-locale stack to complete, got {deployed}"
    );
    let bot_id = outputs_of(&deployed)
        .get("BotId")
        .unwrap_or_else(|| panic!("no BotId output in {deployed}"))
        .clone();
    let (status, refused) = lex(
        &router,
        "PUT",
        &intents_uri(&bot_id, "en_US"),
        Some(json!({
            "intentName": FALLBACK_INTENT,
            "parentIntentSignature": FALLBACK_SIGNATURE,
        })),
    )
    .await;
    assert_eq!(
        status, 400,
        "a CreateIntent under the name the locale's fallback intent holds must be refused, got \
         {status} with {refused}"
    );
    assert_eq!(
        refused.get("message").and_then(Value::as_str),
        Some(name_taken_message(FALLBACK_INTENT).as_str()),
        "expected the name-taken refusal, got {refused}"
    );

    // The refusal left the locale as it was: one fallback intent, and no second record.
    let held = held_intents(&router, "the locale after the refusal", &bot_id, "en_US").await;
    let names: Vec<String> = held.iter().map(|(name, _)| name.clone()).collect();
    assert_eq!(
        names,
        vec![FALLBACK_INTENT.to_string()],
        "the refused create must have added nothing, got {held:?}"
    );
}
