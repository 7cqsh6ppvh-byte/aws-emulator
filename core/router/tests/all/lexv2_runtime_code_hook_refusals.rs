// SPDX-License-Identifier: CC0-1.0

//! What a Lex V2 turn REFUSES about its Lambda code hook, across the three services that own
//! the halves of one: the Lex Models V2 control plane holds the bot and the alias that names a
//! function, Lambda holds the function and the resource policy that admits an invocation of it,
//! and the Lex Runtime V2 data plane takes the turn.
//!
//! The rules under test, each one level above the case that reported it:
//!
//! 1. A code hook's reply is applied only where Amazon Lex V2 can CONSTRUCT its response from
//!    it: every member whose modelled target is an enum carries one of that enum's values
//!    (`Message$contentType` is required and targets `MessageContentType`, whose members are
//!    `smithy_query(query="shape",shape="MessageContentType")`; the same holds for the dialog
//!    action's own type and the intent's states), and a dialog action carries the members that
//!    action requires — an `ElicitSlot` action, "the next action is to elicit a slot value from
//!    the user", names both the slot it elicits and the intent it elicits it for. A reply
//!    outside that is refused `DependencyFailedException` (HTTP 424, the error `RecognizeText`
//!    models for it) with the reader's own account of what it could not construct, and the turn
//!    writes nothing.
//! 2. A reply that deserializes and then names a slot the matched intent does not declare in
//!    the built locale is refused `ValidationException` (HTTP 400) — the dialog it asks for is
//!    one nothing could ever fill — and the turn writes nothing.
//! 3. A reply longer than the 50 KiB Amazon Lex V2 reads from a function is refused with the
//!    quota's own sentence, carrying the byte length the function actually answered with.
//! 4. Amazon Lex V2 invokes a code hook as its own service principal on behalf of the ADDRESSED
//!    ALIAS, so the function's own resource-based policy — the document `lambda:AddPermission`
//!    writes — is what admits the invocation: without a statement allowing
//!    `lambda:InvokeFunction` to that principal for that alias, the turn is refused
//!    `DependencyFailedException` and nothing runs; with it, the same turn is served by the
//!    function.
//!
//! Only these three services together can show any of it: the reply is a function's own run,
//! the grant is a document Lambda holds, and the turn is the runtime's. The reply reader and
//! the grant decision are pinned as units in the runtime crate
//! (`services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0`, the
//! `state::code_hook_reply` and `state::code_hook_grant` tests).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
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

/// A slot type Amazon Lex supplies, so a fixture needs none of its own.
const BUILT_IN_SLOT_TYPE: &str = "AMAZON.AlphaNumeric";

/// The intent every turn here matches, and the one slot it declares.
const INTENT: &str = "BookLocker";
/// See [`INTENT`].
const SLOT: &str = "size";
/// The utterance that matches [`INTENT`].
const UTTERANCE: &str = "book a locker";

/// A slot name [`INTENT`] does not declare, which a reply that elicits it asks for a dialog
/// nothing could fill.
const UNDECLARED_SLOT: &str = "lockerColour";

/// The attribute one turn selects the reply its function answers with by: "request-specific
/// information passed between the client application and Amazon Lex V2"
/// (`RecognizeTextRequest$requestAttributes`), which the event hands the function.
const REPLY_ATTRIBUTE: &str = "reply";

/// The session attribute the caller sends with every turn below, which a refused turn leaves on
/// the session and nothing else.
const CALLER_ATTRIBUTE: &str = "sentBy";
/// See [`CALLER_ATTRIBUTE`].
const CALLER_ATTRIBUTE_VALUE: &str = "the client";

/// The service principal Amazon Lex V2 invokes a code hook as, which a function's resource
/// policy names to admit it ("the service principal of the AWS service",
/// `AddPermission$Principal`).
const LEX_PRINCIPAL: &str = "lexv2.amazonaws.com";

/// The action such a grant carries: an invocation needs "permission for the
/// `lambda:InvokeFunction` action".
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// The Region every request of this suite is signed for
/// (`crate::lex_signing_name_routing::authorization`), which is the Region the ARN of an
/// addressed bot alias carries.
const REGION: &str = "us-east-1";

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

/// The handler every test here deploys: it answers with the reply the turn's own
/// `requestAttributes` asked for, so one function serves every row and what differs between
/// rows is only the REPLY.
fn handler_source() -> String {
    format!(
        r#"
import json


def reply(dialog_action, intent, messages):
    answered = {{"sessionState": {{"dialogAction": dialog_action}}}}
    if intent is not None:
        answered["sessionState"]["intent"] = intent
    else:
        answered["sessionState"]["sessionAttributes"] = {{"asked": "yes"}}
    if messages is not None:
        answered["messages"] = messages
    return answered


def handler(event, context):
    which = event.get("requestAttributes", {{}}).get("{REPLY_ATTRIBUTE}", "")
    name = event["sessionState"]["intent"]["name"]
    asking = {{"name": name, "state": "InProgress"}}
    closing = {{"name": name, "state": "Fulfilled"}}
    prompt = [{{"contentType": "PlainText", "content": "Which size?"}}]
    if which == "no-slot-to-elicit":
        return reply({{"type": "ElicitSlot"}}, asking, prompt)
    if which == "no-intent":
        return reply({{"type": "ElicitSlot", "slotToElicit": "{SLOT}"}}, None, prompt)
    if which == "undefined-content-type":
        return reply(
            {{"type": "Close"}},
            closing,
            [{{"contentType": "Markdown", "content": "**in transit**"}}],
        )
    if which == "undefined-dialog-action":
        return reply({{"type": "Elicit"}}, asking, prompt)
    if which == "undefined-intent-state":
        return reply({{"type": "Close"}}, {{"name": name, "state": "Complete"}}, prompt)
    if which == "undeclared-slot":
        return reply(
            {{"type": "ElicitSlot", "slotToElicit": "{UNDECLARED_SLOT}"}}, asking, prompt
        )
    if which.startswith("oversize-"):
        padding = int(which.split("-")[1])
        return reply(
            {{"type": "Close"}},
            closing,
            [{{"contentType": "PlainText", "content": "x" * padding}}],
        )
    return reply({{"type": "ElicitSlot", "slotToElicit": "{SLOT}"}}, asking, prompt)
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

/// One Lambda call, as its status and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Vec::new, |body| body.to_string().into_bytes());
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://lambda.{REGION}.amazonaws.com{path}"))
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/lambda/\
                 aws4_request, SignedHeaders=host, Signature=00000000000000000000000000000000\
                 00000000000000000000000000000000"
            ),
        )
        .body(::bytes::Bytes::from(payload))
        .expect("the test request builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The ARN of the bot alias `alias_id` of `bot_id`, which is the resource an invocation Amazon
/// Lex V2 makes for that alias is narrowed to by `aws:SourceArn`.
fn bot_alias_arn(bot_id: &str, alias_id: &str) -> String {
    format!(
        "arn:aws:lex:{REGION}:{}:bot-alias/{bot_id}/{alias_id}",
        engine::emulator_account_id()
    )
}

/// Deploy the function `name` from `source` and GRANT Amazon Lex V2 the invocation of it, which
/// is what a client does beside attaching it to a bot alias: a function whose resource policy
/// admits no such invocation is never invoked by a turn at all (the rule
/// `a_hook_is_invoked_only_where_the_function_admits_the_alias` pins).
///
/// Shared with every suite whose bot alias names a code hook, so each of them states the grant
/// once and in one way.
pub(crate) async fn create_granted_function(
    router: &MultiServiceRouter,
    name: &str,
    source: &str,
) -> String {
    let arn =
        crate::appsync_lambda_data_source_and_authorizer::create_function(router, name, source)
            .await;
    grant_lex_invoke(router, name, "lex-invoke", None).await;
    arn
}

/// Grant Amazon Lex V2 the invocation of `function` through the function's OWN resource-based
/// policy — the `AddPermission` a client makes beside each bot alias it attaches a code hook
/// to — narrowed to `source_arn` where one is given.
///
/// Shared with every suite that drives a Lex V2 code hook, so there is one reading of the grant
/// such a turn needs.
pub(crate) async fn grant_lex_invoke(
    router: &MultiServiceRouter,
    function: &str,
    statement_id: &str,
    source_arn: Option<&str>,
) {
    add_permission(router, function, statement_id, LEX_PRINCIPAL, source_arn).await;
}

/// One statement of `function`'s resource policy, as `AddPermission` writes it: who may invoke
/// it, and for which resource where the grant is narrowed to one.
async fn add_permission(
    router: &MultiServiceRouter,
    function: &str,
    statement_id: &str,
    principal: &str,
    source_arn: Option<&str>,
) {
    let mut body = json!({
        "StatementId": statement_id,
        "Action": INVOKE_ACTION,
        "Principal": principal,
    });
    if let Some(source_arn) = source_arn {
        body["SourceArn"] = json!(source_arn);
    }
    let (status, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        Some(body),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: AddPermission({statement_id:?}) on {function} must answer 201, got {status} \
         ({granted})"
    );
}

/// Take the statement `statement_id` off `function`'s resource policy — the `RemovePermission`
/// that revokes a grant.
async fn revoke(router: &MultiServiceRouter, function: &str, statement_id: &str) {
    let (status, answered) = lambda(
        router,
        "DELETE",
        &format!("/2015-03-31/functions/{function}/policy/{statement_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "setup: RemovePermission({statement_id:?}) must answer 204, got {status} ({answered})"
    );
}

/// The bot every test here addresses: one built `en_US` locale declaring [`INTENT`] with the
/// one slot [`SLOT`] and its DIALOG code hook enabled, published as a version and addressed
/// through an alias whose `en_US` settings name the function.
struct Fixture {
    bot_id: String,
    alias_id: String,
}

impl Fixture {
    async fn create(router: &MultiServiceRouter, bot_name: &str, lambda_arn: &str) -> Self {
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

        // The intent's own `dialogCodeHook` is what says a function is invoked on the turn at
        // all: it "determines whether Amazon Lex V2 invokes a Lambda function during each turn
        // of a conversation". It names no function itself.
        let intents = format!("{locales}/{LOCALE}/intents");
        let intent = json!({
            "intentName": INTENT,
            "sampleUtterances": [{"utterance": UTTERANCE}],
            "dialogCodeHook": {"enabled": true},
        });
        let authored = lex_ok(router, "CreateIntent", "PUT", &intents, &intent, 200).await;
        let intent_id = authored["intentId"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateIntent must mint an intentId, got {authored}"))
            .to_string();
        let slot = lex_ok(
            router,
            "CreateSlot",
            "PUT",
            &format!("{intents}/{intent_id}/slots"),
            &json!({
                "slotName": SLOT,
                "slotTypeId": BUILT_IN_SLOT_TYPE,
                "valueElicitationSetting": {
                    "slotConstraint": "Required",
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
        // `UpdateIntent` REPLACES the intent, so what was authored above is sent again with the
        // slot's priority beside it, which a build requires.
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

    /// Take one turn of [`UTTERANCE`], asking the function for the reply `which` and supplying
    /// the one session attribute the caller sends with it.
    async fn say(&self, router: &MultiServiceRouter, session_id: &str, which: &str) -> Answer {
        self.turn(
            router,
            session_id,
            which,
            Some(json!({
                "sessionAttributes": {CALLER_ATTRIBUTE: CALLER_ATTRIBUTE_VALUE},
            })),
        )
        .await
    }

    /// The same turn, supplying NO dialog state at all — so a refused turn of a conversation it
    /// starts has nothing of the caller's to keep.
    async fn say_bare(&self, router: &MultiServiceRouter, session_id: &str, which: &str) -> Answer {
        self.turn(router, session_id, which, None).await
    }

    /// One turn of [`UTTERANCE`] with the dialog state `state` where a case supplies one.
    async fn turn(
        &self,
        router: &MultiServiceRouter,
        session_id: &str,
        which: &str,
        state: Option<Value>,
    ) -> Answer {
        let mut body = json!({
            "text": UTTERANCE,
            "requestAttributes": {REPLY_ATTRIBUTE: which},
        });
        if let Some(state) = state {
            body["sessionState"] = state;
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

/// What a refused turn left on the conversation it was addressed to: only what the REQUEST put
/// there — the attributes it supplied — and no intent, no dialog action and nothing else of the
/// turn the hook never settled.
async fn assert_wrote_nothing(
    router: &MultiServiceRouter,
    fixture: &Fixture,
    case: &str,
    session_id: &str,
) {
    let read = fixture.read(router, session_id).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the state the request supplied must read back, got {} {:?}: {}",
        read.status, read.error_code, read.raw_body
    );
    let state = &read.body["sessionState"];
    assert_eq!(
        (
            &state["intent"],
            &state["dialogAction"],
            state["sessionAttributes"][CALLER_ATTRIBUTE].as_str(),
            read.body["messages"].as_array().map(Vec::len),
        ),
        (&Value::Null, &Value::Null, Some(CALLER_ATTRIBUTE_VALUE), Some(0)),
        "case {case:?}: a refused turn must leave only the attributes the caller sent, got {}",
        read.raw_body
    );
}

/// The function every test deploys under the name `name`, and the bot that names it: the
/// invocation is granted, since what the reply rows are about is the REPLY — the policy itself
/// is the subject of `a_hook_is_invoked_only_where_the_function_admits_the_alias`.
async fn fixture(router: &MultiServiceRouter, name: &str) -> Fixture {
    let arn = create_granted_function(router, name, &handler_source()).await;
    Fixture::create(router, "CodeHookReplyBot", &arn).await
}

/// RULES 1 and 2: a reply Amazon Lex V2 cannot construct its response from — an enum-typed
/// member outside its enum, an `ElicitSlot` action naming no slot or carrying no intent — fails
/// the turn with the modelled dependency failure and the reader's own sentence; one that names a
/// slot the intent does not declare fails it with the modelled `ValidationException`; and the
/// reply the bot accepts is applied. A refused turn writes nothing.
#[tokio::test]
async fn a_reply_lex_cannot_construct_its_response_from_fails_the_turn() {
    let router = build_router();
    let fixture = fixture(&router, "lex-reply-hook").await;

    // (case, the reply the function answers with, the HTTP status, the error code, the sentence)
    let rows: [(&str, &str, u16, &str, String); 7] = [
        (
            "an ElicitSlot reply that names no slot to elicit",
            "no-slot-to-elicit",
            424,
            "DependencyFailedException",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct \
             instance of `IntentResponse`, problem: SlotToElicit must not be null when \
             DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]"
                .to_string(),
        ),
        (
            "an ElicitSlot reply that carries no intent",
            "no-intent",
            424,
            "DependencyFailedException",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct \
             instance of `IntentResponse`, problem: Intent must not be null when \
             DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]"
                .to_string(),
        ),
        (
            "a message whose contentType is outside the modelled enum",
            "undefined-content-type",
            424,
            "DependencyFailedException",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot \
             deserialize value of type `MessageContentType` from String \"Markdown\": not one \
             of the values accepted for Enum class: [ImageResponseCard, CustomPayload, \
             PlainText, SSML] at [Source: UNKNOWN; byte offset: #UNKNOWN]"
                .to_string(),
        ),
        (
            "a dialog action whose type is outside the modelled enum",
            "undefined-dialog-action",
            424,
            "DependencyFailedException",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot \
             deserialize value of type `DialogActionType` from String \"Elicit\": not one of \
             the values accepted for Enum class: [Close, ConfirmIntent, Delegate, \
             ElicitIntent, ElicitSlot, None] at [Source: UNKNOWN; byte offset: #UNKNOWN]"
                .to_string(),
        ),
        (
            "an intent state outside the modelled enum",
            "undefined-intent-state",
            424,
            "DependencyFailedException",
            "Invalid Lambda Response: Received invalid response from Lambda: Cannot \
             deserialize value of type `IntentState` from String \"Complete\": not one of the \
             values accepted for Enum class: [Failed, Fulfilled, FulfillmentInProgress, \
             InProgress, ReadyForFulfillment, Waiting] at [Source: UNKNOWN; byte offset: \
             #UNKNOWN]"
                .to_string(),
        ),
        (
            "an ElicitSlot reply naming a slot the intent does not declare",
            "undeclared-slot",
            400,
            "ValidationException",
            "The slot to elicit is invalid.".to_string(),
        ),
        // The reply the bot ACCEPTS, which is what makes every row above a refusal of the
        // reply rather than a refusal of the hook: the same function, the same turn, and the
        // one difference is what it answered with.
        (
            "an ElicitSlot reply naming the slot the intent declares",
            "declared-slot",
            200,
            "",
            String::new(),
        ),
    ];

    for (index, (case, which, status, code, sentence)) in rows.iter().enumerate() {
        let session = format!("reply-{index}");
        let answer = fixture.say(&router, &session, which).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (*status, *code),
            "case {case:?}: expected HTTP {status} {code:?}, got {} {:?}: {}",
            answer.status,
            answer.error_code,
            answer.raw_body
        );
        if *status == 200 {
            // The accepted reply is APPLIED: the dialog action it asked for, the slot it named
            // and its own message are the turn's, and the session reports the same.
            assert_eq!(
                (
                    answer.body["sessionState"]["dialogAction"]["type"].as_str(),
                    answer.body["sessionState"]["dialogAction"]["slotToElicit"].as_str(),
                    answer.body["messages"][0]["content"].as_str(),
                ),
                (Some("ElicitSlot"), Some(SLOT), Some("Which size?")),
                "case {case:?}: expected the hook's own dialog step, got {}",
                answer.raw_body
            );
            let read = fixture.read(&router, &session).await;
            assert_eq!(
                (
                    read.body["sessionState"]["dialogAction"]["slotToElicit"].as_str(),
                    read.body["sessionState"]["intent"]["name"].as_str(),
                ),
                (Some(SLOT), Some(INTENT)),
                "case {case:?}: expected the hook's state on the stored session, got {}",
                read.raw_body
            );
            continue;
        }
        assert_eq!(
            answer.body["message"].as_str(),
            Some(sentence.as_str()),
            "case {case:?}: the sentence the refusal carries, got {}",
            answer.raw_body
        );
        assert_wrote_nothing(&router, &fixture, case, &session).await;
    }

    // And the other half of "a refused turn writes nothing", on a conversation that was ALREADY
    // there: the turn before it left the session eliciting the declared slot, and a turn the
    // hook's reply fails leaves exactly that state — none of what the refused turn recognized.
    let case = "a refused turn of a conversation that already exists";
    let session = "reply-standing";
    let accepted = fixture.say(&router, session, "declared-slot").await;
    assert_eq!(
        accepted.status, 200,
        "case {case:?}: the first turn must be served, got {} {:?}: {}",
        accepted.status, accepted.error_code, accepted.raw_body
    );
    let refused = fixture.say(&router, session, "no-slot-to-elicit").await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (424, "DependencyFailedException"),
        "case {case:?}: expected the modelled dependency failure, got {} {:?}: {}",
        refused.status,
        refused.error_code,
        refused.raw_body
    );
    let read = fixture.read(&router, session).await;
    assert_eq!(
        (
            read.status,
            read.body["sessionState"]["dialogAction"]["type"].as_str(),
            read.body["sessionState"]["dialogAction"]["slotToElicit"].as_str(),
            read.body["sessionState"]["intent"]["name"].as_str(),
            read.body["sessionState"]["sessionAttributes"][CALLER_ATTRIBUTE].as_str(),
        ),
        (
            200,
            Some("ElicitSlot"),
            Some(SLOT),
            Some(INTENT),
            Some(CALLER_ATTRIBUTE_VALUE),
        ),
        "case {case:?}: the refused turn must leave the conversation as the turn before it \
         left it, got {}",
        read.raw_body
    );

    // And a refused turn that both STARTED the conversation and supplied no state of its own
    // leaves no session at all: "Amazon Lex V2 creates a session when the user starts a
    // conversation", and a conversation the hook never settled never started.
    let case = "a refused first turn that supplied no dialog state";
    let session = "reply-bare";
    let refused = fixture.say_bare(&router, session, "no-slot-to-elicit").await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (424, "DependencyFailedException"),
        "case {case:?}: expected the modelled dependency failure, got {} {:?}: {}",
        refused.status,
        refused.error_code,
        refused.raw_body
    );
    let read = fixture.read(&router, session).await;
    assert_eq!(
        read.status, 404,
        "case {case:?}: expected no session to have been started, got {} {:?}: {}",
        read.status,
        read.error_code,
        read.raw_body
    );
}

/// RULE 3: a reply past the quota is refused with the quota's own sentence and the byte length
/// the function answered with — MEASURED, so two replies that differ by a known number of bytes
/// report byte counts that differ by exactly that number.
#[tokio::test]
async fn an_oversize_reply_reports_the_bytes_the_function_answered_with() {
    let router = build_router();
    let fixture = fixture(&router, "lex-oversize-hook").await;

    // The 50 KB "Lambda response size" the Amazon Lex V2 quotas table publishes, which the
    // sentence states in whole kibibytes.
    const QUOTA_BYTES: usize = 50 * 1024;
    // Two replies past it, differing by a known number of bytes of padding.
    let rows: [(&str, usize); 2] = [
        ("one byte of message past the quota", QUOTA_BYTES + 1),
        ("a reply with 4 KiB more padding", QUOTA_BYTES + 1 + 4096),
    ];

    let mut reported: Vec<usize> = Vec::new();
    for (index, (case, padding)) in rows.iter().enumerate() {
        let session = format!("oversize-{index}");
        let answer = fixture
            .say(&router, &session, &format!("oversize-{padding}"))
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (424, "DependencyFailedException"),
            "case {case:?}: expected the modelled dependency failure, got {} {:?}: {}",
            answer.status,
            answer.error_code,
            answer.raw_body
        );
        let message = answer.body["message"].as_str().unwrap_or_default().to_string();
        let answered = message
            .strip_prefix("Invalid Lambda Response: Lambda response exceeds maximum size (")
            .and_then(|rest| rest.strip_suffix(" vs. 50K)"))
            .and_then(|bytes| bytes.parse::<usize>().ok())
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected the quota's own sentence, got {message:?}")
            });
        assert!(
            answered > QUOTA_BYTES,
            "case {case:?}: expected a size past the {QUOTA_BYTES}-byte quota, got {answered}"
        );
        assert_wrote_nothing(&router, &fixture, case, &session).await;
        reported.push(answered);
    }

    let (small, large) = (reported[0], reported[1]);
    assert_eq!(
        large - small,
        rows[1].1 - rows[0].1,
        "the reported sizes must differ by exactly the padding the two replies differ by, got \
         {small} and {large}"
    );
}

/// RULE 4: the function's own resource policy is what admits a code-hook invocation for the
/// addressed alias — without a statement that does, the turn is refused and nothing runs; with
/// one, the same turn is served by the function; and revoking it refuses the next turn again.
#[tokio::test]
async fn a_hook_is_invoked_only_where_the_function_admits_the_alias() {
    let router = build_router();
    // The NAME the function is deployed under, which is what Lambda's own `AddPermission`
    // addresses it by, and the ARN the bot alias names it by.
    const NAME: &str = "lex-grant-hook";
    let arn = crate::appsync_lambda_data_source_and_authorizer::create_function(
        &router,
        NAME,
        &handler_source(),
    )
    .await;
    let fixture = Fixture::create(&router, "CodeHookGrantBot", &arn).await;
    let alias_arn = bot_alias_arn(&fixture.bot_id, &fixture.alias_id);
    let refusal = format!(
        "Invalid Bot Configuration: Access denied while invoking lambda function {arn} from \
         {alias_arn}. Please check the policy on this function."
    );

    // The rows differ along what the function's policy says, which is the only thing that
    // decides the turn: nothing at all, a grant to another service principal, a grant narrowed
    // to another alias of the same bot, and the grant this alias needs.
    let other_alias = bot_alias_arn(&fixture.bot_id, "ZZZZZZZZZZ");

    // 1. No policy at all: the function admits nobody, so nothing is invoked.
    let case = "a function carrying no resource policy";
    let answer = fixture.say(&router, "grant-none", "declared-slot").await;
    assert_eq!(
        (answer.status, answer.error_code.as_str()),
        (424, "DependencyFailedException"),
        "case {case:?}: expected the modelled dependency failure, got {} {:?}: {}",
        answer.status,
        answer.error_code,
        answer.raw_body
    );
    assert_eq!(
        answer.body["message"].as_str(),
        Some(refusal.as_str()),
        "case {case:?}: the sentence the refusal carries, got {}",
        answer.raw_body
    );
    assert_wrote_nothing(&router, &fixture, case, "grant-none").await;

    // 2. A grant to ANOTHER service principal: a statement that admits somebody else admits
    //    this service nothing.
    let case = "a grant to another service principal";
    add_permission(
        &router,
        NAME,
        "other-principal",
        "lex.amazonaws.com",
        None,
    )
    .await;
    let answer = fixture.say(&router, "grant-other-principal", "declared-slot").await;
    assert_eq!(
        (answer.status, answer.body["message"].as_str()),
        (424, Some(refusal.as_str())),
        "case {case:?}: expected the same refusal, got {} {:?}: {}",
        answer.status,
        answer.error_code,
        answer.raw_body
    );
    revoke(&router, NAME, "other-principal").await;

    // 3. A grant to THIS service narrowed to another alias of the same bot: "specify the ARN of
    //    the associated resource as the SourceArn" (`AddPermission`), so a grant for one alias
    //    is not a grant for another.
    let case = "a grant narrowed to another alias of the same bot";
    grant_lex_invoke(&router, NAME, "other-alias", Some(&other_alias)).await;
    let answer = fixture.say(&router, "grant-other-alias", "declared-slot").await;
    assert_eq!(
        (answer.status, answer.body["message"].as_str()),
        (424, Some(refusal.as_str())),
        "case {case:?}: expected the same refusal, got {} {:?}: {}",
        answer.status,
        answer.error_code,
        answer.raw_body
    );
    revoke(&router, NAME, "other-alias").await;

    // 4. The grant this alias needs: the same turn is now served by the function, which is what
    //    proves nothing above ran it.
    let case = "a grant narrowed to this very alias";
    grant_lex_invoke(&router, NAME, "lex-invoke", Some(&alias_arn)).await;
    let answer = fixture.say(&router, "granted", "declared-slot").await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the granted turn must be served, got {} {:?}: {}",
        answer.status, answer.error_code, answer.raw_body
    );
    assert_eq!(
        (
            answer.body["sessionState"]["dialogAction"]["slotToElicit"].as_str(),
            answer.body["messages"][0]["content"].as_str(),
        ),
        (Some(SLOT), Some("Which size?")),
        "case {case:?}: expected the function's own reply to have been applied, got {}",
        answer.raw_body
    );
    // ROUND TRIP: what the hook left is the session's.
    let read = fixture.read(&router, "granted").await;
    assert_eq!(
        (
            read.body["sessionState"]["intent"]["name"].as_str(),
            read.body["sessionState"]["dialogAction"]["slotToElicit"].as_str(),
        ),
        (Some(INTENT), Some(SLOT)),
        "case {case:?}: expected the hook's state on the stored session, got {}",
        read.raw_body
    );

    // 5. And revoking it refuses the next turn again: the grant is read on every invocation,
    //    not once.
    let case = "the grant revoked again";
    revoke(&router, NAME, "lex-invoke").await;
    let answer = fixture.say(&router, "revoked", "declared-slot").await;
    assert_eq!(
        (answer.status, answer.body["message"].as_str()),
        (424, Some(refusal.as_str())),
        "case {case:?}: expected the refusal to be back, got {} {:?}: {}",
        answer.status,
        answer.error_code,
        answer.raw_body
    );
}
