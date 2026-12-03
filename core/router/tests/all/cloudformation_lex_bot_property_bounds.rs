// SPDX-License-Identifier: CC0-1.0

//! What CloudFormation does with an Amazon Lex V2 declaration whose property value its
//! resource schema will not admit, and with one whose NAME the model-building plane already
//! holds — over the two wires a client uses, with both services mounted on one engine.
//!
//! RULE 1 — a property whose resource schema publishes LENGTH BOUNDS (the `@length` the owning
//! API publishes for the member the property is passed to) is held to those bounds by the
//! pre-provision validation stage: a value outside them refuses the stack operation before any
//! resource is provisioned, which the stack reports as the stage's own summary over its errors
//! on its own `CREATE_FAILED` event, with one `VALIDATION_ERROR` operation event per condition
//! the value breaks — naming the judged member's pointer, the bound it was held to and the
//! length it had — and no resource of the stack created at all; a value AT either bound is
//! admitted and deployed.
//!
//! RULE 2 — a create that same service refuses because the name is already in use is reported
//! on the failed resource's event as that service's own sentence for THAT call, quoted in the
//! resource provider's envelope, under the `HandlerErrorCode` class for a resource that ALREADY
//! EXISTS: a name collision is cleared by renaming, never by retrying, and that class is what a
//! client branches on.
//!
//! Why it matters: a deployer (a CLI waiter, a CDK/SAM deploy, a CI gate) reads the stack's own
//! failure reason and then `DescribeEvents` for the property detail AWS's reason points it at,
//! and keys its retry decision on the `HandlerErrorCode` of a failed resource.
//!
//! The rows differ along what each rule generalises over: RULE 1 over which resource TYPE and
//! which PROPERTY of it is judged, which of the two bounds the value is outside, and whether it
//! is at the bound, one past it or far from it; RULE 2 over the shape of the colliding bot name.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{blocks_of, elements, form_encode, members_of, opt_element};

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// How long the suite waits for a stack operation to reach a terminal status, and how often it
/// looks again. Generous: the transition is the service's own clock's, and the suite waits for
/// the CONDITION rather than for a fixed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The signing name the Amazon Lex V2 model-building plane publishes (`sigv4Name: lex`).
const LEX: &str = "lex";

/// The resource types under test, spelled as the "AWS resource and property types reference"
/// spells them.
const BOT: &str = "AWS::Lex::Bot";
const BOT_ALIAS: &str = "AWS::Lex::BotAlias";

/// The logical ids the templates below declare their resources under.
const BOT_ID: &str = "Bot";
const ALIAS_ID: &str = "Alias";
const ROLE_ID: &str = "BotRole";

/// The validation CloudFormation names for the check that holds a declaration's properties to
/// its type's contract, the `EventType` its results are reported under, and the status and
/// failure mode a failed one carries. Source: the model's own `EventType` enum
/// (`smithy_query(query="shape", shape="EventType")`) and `OperationEvent`'s own members.
const PROPERTY_VALIDATION: &str = "PROPERTY_VALIDATION";
const VALIDATION_ERROR: &str = "VALIDATION_ERROR";
const FAILED: &str = "FAILED";
const FAIL: &str = "FAIL";

/// The bounds the AWS::Lex::* resource schemas publish for the properties judged below, which
/// are the `@length` bounds the owning API publishes for the members they are passed to:
/// `CreateBot$botName` (1..100), `CreateBot$description` (0..2000), `CreateBot$roleArn`
/// (32..2048) and `CreateBotAlias$description` (0..2000)
/// (`smithy_query(query="operation", operation="CreateBot,CreateBotAlias",
/// model_path="services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/\
/// smithy-model/com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2.json")`).
const NAME_MAX: usize = 100;
const DESCRIPTION_MAX: usize = 2000;
const ROLE_ARN_MIN: usize = 32;

/// The whole sentence the model-building plane refuses a `CreateBot` with when the account
/// already holds a bot under the requested name — fixed text, with nothing of the request in
/// it. Written out here rather than read off a crate, so the suite pins the wording.
const BOT_NAME_TAKEN: &str = "Couldn't create the bot. A bot with the same name already \
                              exists. Use a different name and try your request again.";

/// The `HandlerErrorCode` class a provider that maps the owning service's name-collision
/// exception reports such a failure under — a value of the CloudFormation model's own
/// `HandlerErrorCode` enum.
const ALREADY_EXISTS: &str = "AlreadyExists";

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

/// The `DescribeStacks` body read once the stack rests in a status that is not in progress, or
/// the last one read when the deadline passes.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeStacks must answer 200, got {status} {body}"
        );
        let settled = opt_element(&body, "StackStatus")
            .is_some_and(|status| !status.ends_with("_IN_PROGRESS"));
        if settled || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Create the stack and answer its settled `DescribeStacks` body.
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
        "case {case:?}: CreateStack must answer 200 — the request is valid and the stack exists \
         — got {status} {body}"
    );
    settled_stack(router, case, stack_name).await
}

/// Every validation result `DescribeEvents` reports for the stack's operation, as the members
/// one such result carries.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
) -> Vec<Vec<String>> {
    let (status, body) =
        cloudformation(router, "DescribeEvents", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeEvents must answer 200, got {status} {body}"
    );
    members_of(&body)
        .into_iter()
        .filter(|event| opt_element(event, "ValidationName").is_some())
        .map(|event| {
            [
                "LogicalResourceId",
                "ResourceType",
                "EventType",
                "ValidationName",
                "ValidationStatus",
                "ValidationFailureMode",
                "ValidationStatusReason",
                "ValidationPath",
            ]
            .iter()
            .map(|field| opt_element(event, field).unwrap_or_default())
            .collect()
        })
        .collect()
}

/// The `(ResourceStatus, ResourceStatusReason)` of every event the stack recorded about ONE
/// logical id — the stack's own id for its own events, a resource's for that resource's.
async fn events_about(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    logical_id: &str,
) -> Vec<(String, String)> {
    let (status, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeStackEvents must answer 200, got {status} {body}"
    );
    let events = blocks_of(&body, "StackEvents")
        .into_iter()
        .next()
        .unwrap_or_default();
    members_of(events)
        .into_iter()
        .filter(|event| opt_element(event, "LogicalResourceId").as_deref() == Some(logical_id))
        .map(|event| {
            (
                opt_element(event, "ResourceStatus").unwrap_or_default(),
                // Decoded, because a reason quoting a provider's sentence carries the entities
                // the XML serializer escaped its quotation marks and apostrophes as.
                elements(event, "ResourceStatusReason")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// Every logical id `DescribeStackResources` reports the stack as managing.
async fn stack_resources(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
) -> Vec<String> {
    let (status, body) = cloudformation(
        router,
        "DescribeStackResources",
        &[("StackName", stack_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeStackResources must answer 200, got {status} {body}"
    );
    let mut reported: Vec<String> = members_of(&body)
        .into_iter()
        .filter_map(|member| opt_element(member, "LogicalResourceId"))
        .collect();
    reported.sort();
    reported
}

/// Every bot the model-building plane holds under `bot_name`, read through `ListBots` — the
/// service that OWNS the resource being the authority on whether anything was created.
///
/// The listing asks for no filter and matches the name here, because a name a declaration was
/// REFUSED for can be longer than the filter value that service admits: what is asked is what
/// the account holds, which is the same question either way.
async fn bots_named(router: &MultiServiceRouter, case: &str, bot_name: &str) -> Vec<Value> {
    let (status, listed) = lex(router, "POST", "/bots", Some(json!({}))).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListBots must answer 200, got {status} {listed}"
    );
    listed
        .get("botSummaries")
        .and_then(Value::as_array)
        .map(|summaries| {
            summaries
                .iter()
                .filter(|summary| summary.get("botName").and_then(Value::as_str) == Some(bot_name))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// What a stack reports for a failure of a pre-deployment validation: the count of errors the
/// stage found and where their detail is read. AWS's own sentence, whose one variable part is
/// the count.
fn validation_summary(errors: usize) -> String {
    format!(
        "Validation failed with {errors} error(s). Call DescribeEvents to retrieve the full \
         list of issues with resource and property details, resolve each error, then retry \
         the operation."
    )
}

/// How the schema validator words a value outside the length bounds its property publishes:
/// the pointer of the judged member, the bound it was held to and the length it had.
fn length_reason(pointer: &str, keyword: &str, bound: usize, actual: usize) -> String {
    format!("#/{pointer}: expected {keyword}: {bound}, actual: {actual}")
}

/// The role a Lex bot runs as, declared beside every bot below so its `RoleArn` is read off a
/// role the SAME stack creates — which is how the canonical template states it.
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

/// A template declaring the role and ONE bot whose properties are `properties`.
fn bot_template(properties: Value) -> String {
    json!({
        "Resources": {
            ROLE_ID: role_declaration(),
            BOT_ID: {"Type": BOT, "Properties": properties},
        },
    })
    .to_string()
}

/// The properties of a deployable bot, with the role read off the stack's own role resource.
fn bot_properties(name: &str) -> Value {
    json!({
        "Name": name,
        "RoleArn": {"Fn::GetAtt": [ROLE_ID, "Arn"]},
        "DataPrivacy": {"ChildDirected": false},
        "IdleSessionTTLInSeconds": 300,
    })
}

/// One row of RULE 1's refused table: the template submitted, and the one validation error the
/// stage owes it.
struct Refused {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    /// The logical id and type of the resource the error is about.
    logical_id: &'static str,
    resource_type: &'static str,
    /// The member chain the judged value sits at, as the pointer and the path spell it.
    pointer: &'static str,
    reason: String,
    /// The bot name the template declares, where it declares a bot — so the suite can ask the
    /// owning service whether anything was created under it.
    declared_bot: Option<String>,
}

fn refused_rows() -> Vec<Refused> {
    let name_past_max = "N".repeat(NAME_MAX + 1);
    let description_past_max = "A".repeat(DESCRIPTION_MAX + 1);
    // A role ARN one character short of the published minimum, which is still an ARN shape.
    let short_role = format!("arn:aws:iam::1:role/{}", "r".repeat(ROLE_ARN_MIN - 21));
    vec![
        // The reported case: a description one character past the maximum the bot's own
        // schema publishes for it.
        Refused {
            case: "a bot description one character past its published maximum",
            stack_name: "xsvc-lex-bot-description-too-long",
            template: {
                let mut properties = bot_properties("XsvcDescriptionTooLong");
                properties["Description"] = Value::String(description_past_max.clone());
                bot_template(properties)
            },
            logical_id: BOT_ID,
            resource_type: BOT,
            pointer: "Description",
            reason: length_reason(
                "Description",
                "maxLength",
                DESCRIPTION_MAX,
                DESCRIPTION_MAX + 1,
            ),
            declared_bot: Some("XsvcDescriptionTooLong".to_string()),
        },
        // The same bound, far from it rather than one past it: the stage reports the length the
        // value had, whatever it is.
        Refused {
            case: "a bot description far past its published maximum",
            stack_name: "xsvc-lex-bot-description-far-too-long",
            template: {
                let mut properties = bot_properties("XsvcDescriptionWayTooLong");
                properties["Description"] = Value::String("A".repeat(DESCRIPTION_MAX * 2));
                bot_template(properties)
            },
            logical_id: BOT_ID,
            resource_type: BOT,
            pointer: "Description",
            reason: length_reason(
                "Description",
                "maxLength",
                DESCRIPTION_MAX,
                DESCRIPTION_MAX * 2,
            ),
            declared_bot: Some("XsvcDescriptionWayTooLong".to_string()),
        },
        // ANOTHER property of the same type, held to its own maximum.
        Refused {
            case: "a bot name one character past its published maximum",
            stack_name: "xsvc-lex-bot-name-too-long",
            template: bot_template(bot_properties(&name_past_max)),
            logical_id: BOT_ID,
            resource_type: BOT,
            pointer: "Name",
            reason: length_reason("Name", "maxLength", NAME_MAX, NAME_MAX + 1),
            declared_bot: Some(name_past_max.clone()),
        },
        // The OTHER bound: a value shorter than the minimum its property publishes.
        Refused {
            case: "a bot role ARN one character short of its published minimum",
            stack_name: "xsvc-lex-bot-role-too-short",
            template: {
                let mut properties = bot_properties("XsvcRoleTooShort");
                properties["RoleArn"] = Value::String(short_role.clone());
                bot_template(properties)
            },
            logical_id: BOT_ID,
            resource_type: BOT,
            pointer: "RoleArn",
            reason: length_reason(
                "RoleArn",
                "minLength",
                ROLE_ARN_MIN,
                short_role.chars().count(),
            ),
            declared_bot: Some("XsvcRoleTooShort".to_string()),
        },
        // ANOTHER resource type of the same estate, whose own schema publishes the same bound
        // for its description: the rule is the stage's, not one type's.
        Refused {
            case: "a bot alias description one character past its published maximum",
            stack_name: "xsvc-lex-alias-description-too-long",
            template: json!({
                "Resources": {
                    ALIAS_ID: {
                        "Type": BOT_ALIAS,
                        "Properties": {
                            "BotId": "AAAAAAAAAA",
                            "BotAliasName": "XsvcAlias",
                            "Description": description_past_max,
                        },
                    },
                },
            })
            .to_string(),
            logical_id: ALIAS_ID,
            resource_type: BOT_ALIAS,
            pointer: "Description",
            reason: length_reason(
                "Description",
                "maxLength",
                DESCRIPTION_MAX,
                DESCRIPTION_MAX + 1,
            ),
            declared_bot: None,
        },
    ]
}

/// RULE 1, the refusing half: a value outside the bounds its property publishes refuses the
/// operation before anything is provisioned — the stack carrying the stage's summary, the
/// operation's own events carrying the one error's detail, and no resource existing anywhere.
#[tokio::test]
async fn a_lex_property_outside_its_published_length_bounds_refuses_the_deployment() {
    for row in refused_rows() {
        let case = row.case;
        // A router of its own per row: what each case is about is its own operation, not what
        // another row left behind.
        let router = build_router();
        let body = create_and_settle(&router, case, row.stack_name, &row.template).await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the refused operation to leave the stack rolled back, got \
             {body}"
        );

        // The DETAIL: one validation result about the resource NOTHING was done to, naming the
        // validation, its status, how its failure was handled, the condition the value broke
        // and the element of the template the validation was applied to.
        let results = validation_results(&router, case, row.stack_name).await;
        let expected = vec![vec![
            row.logical_id.to_string(),
            row.resource_type.to_string(),
            VALIDATION_ERROR.to_string(),
            PROPERTY_VALIDATION.to_string(),
            FAILED.to_string(),
            FAIL.to_string(),
            row.reason.clone(),
            format!("/Resources/{}/Properties/{}", row.logical_id, row.pointer),
        ]];
        assert_eq!(
            results, expected,
            "case {case:?}: expected the one validation result the bound owes, got {results:?}"
        );

        // ...and the SUMMARY, on the stack's OWN failure event: exactly one such event, under
        // the stack's own logical id, carrying the count of errors and the pointer at the
        // detail above rather than the error's own wording.
        let own_failures: Vec<String> = events_about(&router, case, row.stack_name, row.stack_name)
            .await
            .into_iter()
            .filter(|(status, _)| status == "CREATE_FAILED")
            .map(|(_, reason)| reason)
            .collect();
        assert_eq!(
            own_failures,
            vec![validation_summary(1)],
            "case {case:?}: expected exactly one stack-level CREATE_FAILED carrying the stage's \
             summary, got {own_failures:?}"
        );

        // Nothing was provisioned: the stack manages no resource at all, and the service that
        // OWNS the bot holds none under the name the declaration stated.
        let managed = stack_resources(&router, case, row.stack_name).await;
        assert!(
            managed.is_empty(),
            "case {case:?}: expected a refused validation to provision nothing, got {managed:?}"
        );
        if let Some(bot_name) = &row.declared_bot {
            let held = bots_named(&router, case, bot_name).await;
            assert!(
                held.is_empty(),
                "case {case:?}: expected Amazon Lex to hold no bot named {bot_name:?}, got \
                 {held:?}"
            );
        }
    }
}

/// RULE 1, the admitting half: a value AT a published bound is inside it, so the declaration is
/// deployed and the value reaches the bot the owning service holds — read back through that
/// service's own describe.
#[tokio::test]
async fn a_lex_property_at_its_published_bound_is_admitted_and_deployed() {
    let case = "a bot description of exactly the published maximum length";
    let router = build_router();
    let stack_name = "xsvc-lex-bot-description-at-max";
    let bot_name = "XsvcDescriptionAtMax";
    let description = "A".repeat(DESCRIPTION_MAX);
    let mut properties = bot_properties(bot_name);
    properties["Description"] = Value::String(description.clone());
    let template = bot_template(properties);

    let body = create_and_settle(&router, case, stack_name, &template).await;
    assert_eq!(
        opt_element(&body, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected a value at the bound to deploy, got {body} with reasons {:?}",
        events_about(&router, case, stack_name, BOT_ID).await
    );
    let results = validation_results(&router, case, stack_name).await;
    assert!(
        results.is_empty(),
        "case {case:?}: expected a value inside the bounds to pass the stage, got {results:?}"
    );

    // The ROUND TRIP: the bot the stack created is the bot the model-building plane reports,
    // carrying the description the template stated.
    let managed = stack_resources(&router, case, stack_name).await;
    assert_eq!(
        managed,
        vec![BOT_ID.to_string(), ROLE_ID.to_string()],
        "case {case:?}: expected the stack to manage the role and the bot, got {managed:?}"
    );
    let held = bots_named(&router, case, bot_name).await;
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: expected Amazon Lex to hold the one bot the stack created, got {held:?}"
    );
    let bot_id = held[0]["botId"].as_str().unwrap_or_default().to_string();
    let (status, described) = lex(&router, "GET", &format!("/bots/{bot_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeBot to resolve the created bot, got {status} {described}"
    );
    assert_eq!(
        described.get("description").and_then(Value::as_str),
        Some(description.as_str()),
        "case {case:?}: expected the bot to carry the description the template stated, got {:?}",
        described.get("description")
    );
}

/// RULE 2: a second stack declaring a bot under a name the first stack's bot already holds
/// fails that resource with the owning service's own sentence for the refused call, under the
/// class for a resource that already exists — and leaves the original bot the only one.
#[tokio::test]
async fn a_taken_lex_bot_name_fails_the_resource_as_already_existing() {
    // The rows differ in the shape of the colliding name: the separators the published pattern
    // allows, and a name of digits beside letters.
    let rows: [(&str, &str, &str, &str); 2] = [
        (
            "a plain name taken by the first stack's bot",
            "XsvcTakenBotName",
            "xsvc-lex-bot-first",
            "xsvc-lex-bot-duplicate",
        ),
        (
            "a name carrying the separators the pattern allows",
            "Xsvc_Taken-Bot2",
            "xsvc-lex-bot-first-separated",
            "xsvc-lex-bot-duplicate-separated",
        ),
    ];

    for (case, bot_name, first_stack, second_stack) in rows {
        let router = build_router();
        let first = create_and_settle(
            &router,
            case,
            first_stack,
            &bot_template(bot_properties(bot_name)),
        )
        .await;
        assert_eq!(
            opt_element(&first, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the first stack to deploy its bot, got {first}"
        );

        let second = create_and_settle(
            &router,
            case,
            second_stack,
            &bot_template(bot_properties(bot_name)),
        )
        .await;
        assert_eq!(
            opt_element(&second, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the colliding stack to roll back, got {second}"
        );

        // The reason on the BOT's own failed event: the service's sentence, quoted in the
        // provider's envelope, under the class a name collision falls in. The token is this
        // resource request's own per-run value, so only its shape is asserted.
        let failures: Vec<String> = events_about(&router, case, second_stack, BOT_ID)
            .await
            .into_iter()
            .filter(|(status, _)| status == "CREATE_FAILED")
            .map(|(_, reason)| reason)
            .collect();
        assert_eq!(
            failures.len(),
            1,
            "case {case:?}: expected exactly one CREATE_FAILED event for the bot, got {failures:?}"
        );
        let reason = &failures[0];
        assert!(
            reason.starts_with(&format!(
                "Resource handler returned message: \"{BOT_NAME_TAKEN}\" (RequestToken: "
            )),
            "case {case:?}: expected the service's own sentence inside the provider envelope, \
             got {reason:?}"
        );
        assert!(
            reason.ends_with(&format!(", HandlerErrorCode: {ALREADY_EXISTS})")),
            "case {case:?}: expected the failure classified as {ALREADY_EXISTS}, got {reason:?}"
        );
        assert!(
            !reason.contains(bot_name),
            "case {case:?}: the service's sentence carries no value of the request, got {reason:?}"
        );

        // The original bot is untouched and still the only one of that name: the refused
        // create left nothing behind.
        let held = bots_named(&router, case, bot_name).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: expected the one original bot named {bot_name:?}, got {held:?}"
        );
        let first_bot = held[0]["botId"].as_str().unwrap_or_default().to_string();
        let (status, described) = lex(&router, "GET", &format!("/bots/{first_bot}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the original bot to still resolve, got {status} {described}"
        );
        assert_eq!(
            described.get("botName").and_then(Value::as_str),
            Some(bot_name),
            "case {case:?}: expected the original bot to keep its name, got {described}"
        );
    }
}
