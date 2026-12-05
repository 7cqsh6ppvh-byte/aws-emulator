// SPDX-License-Identifier: CC0-1.0

//! The VOICE this control plane states a refused member in, asserted end to end over the
//! restJson1 wire.
//!
//! RULE: which of the two voices a member's refusal takes is a property of the MEMBER and of
//! the OPERATION carrying it, not of the constraint class — a member AppSync words itself
//! takes that sentence under the operation's own modelled client error, and a member whose
//! refusal is the validating layer's CONSTRAINT REPORT takes the report that layer builds,
//! under the code that layer answers with. Four readings of that rule are asserted here:
//!
//! 1. a member whose value set the report RECITES recites it in the order the service states
//!    those values in, which is not the order the model declares them;
//! 2. a map's KEYS are the one constraint class no walk ahead of a handler reports, so the
//!    key shape's whole declared set — its bounds AND its expression — is stated as the
//!    report at the map member, quoting the map the request carried;
//! 3. a member the call REQUIRES that arrived EMPTY is stated as NOT SPECIFIED rather than as
//!    invalid: an empty value supplies nothing to be invalid about;
//! 4. a configuration that belongs to one authentication TYPE is judged only by a resource
//!    that authenticates with that type — another resource is not judged on it at all, keeps
//!    none of it, and the call that carried it still echoes it.
//!
//! Each table spans what its reading generalises over: the OPERATION, the member, the class
//! of value (a value outside an enumerated set, a key outside each published bound and
//! outside the expression, an empty value against a well-formed one) and, for the last, the
//! authentication type the resource is created with.
//!
//! Every bound, alphabet and value set below is the model's, named on the constant that
//! carries it. The harness is the error-contract suite's `call`/`router`/`create_api`, with
//! the event-API suite's `eventConfig` builder.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::error_contract::{call, create_api, router, Answer};
use crate::event_api::event_config;

/// The status and error shape a refusal this service words ITSELF takes: the one client
/// error these operations model (`BadRequestException`, `@httpError` 400).
const BAD_REQUEST: (u16, &str) = (400, "BadRequestException");

/// The error code the validating layer in front of this service answers with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The order this service recites `HandlerBehavior`'s values in when a report states that
/// member's permitted set. The model declares `CODE`, `DIRECT`
/// (`smithy_query(query="shape", shape="HandlerBehavior")`), so the order below is the
/// SERVICE's and not the model's.
const RECITED_HANDLER_BEHAVIORS: &str = "[DIRECT, CODE]";

/// `EnvironmentVariableKey`'s modelled bounds and expression
/// (`smithy_query(query="shape", shape="EnvironmentVariableKey")`).
const ENVIRONMENT_VARIABLE_KEY_MIN_LEN: usize = 2;
const ENVIRONMENT_VARIABLE_KEY_MAX_LEN: usize = 64;
const ENVIRONMENT_VARIABLE_KEY_PATTERN: &str = r"^[A-Za-z]+\w*$";

/// `Code`'s modelled bounds (`smithy_query(query="shape", shape="Code")`).
const CODE_MIN_LEN: usize = 1;
const CODE_MAX_LEN: usize = 32_768;

/// `DefaultAction`'s declared value set, in the order the model declares it
/// (`smithy_query(query="shape", shape="DefaultAction")`).
const DEFAULT_ACTIONS: &[&str] = &["ALLOW", "DENY"];

/// AppSync's own sentences for the members it words itself. Written out here rather than
/// read off the service's own constants, so a change of wording is caught rather than
/// followed.
const DEFINITION_NOT_READABLE: &str = "Unable to parse provided type definition.";
const CODE_NOT_PROVIDED: &str = "Code must be provided for the provided runtime.";

/// The sentence a `code` past its modelled ceiling takes: fixed text whose one variable part
/// is that ceiling.
fn code_ceiling_refusal() -> String {
    format!("Code must be {CODE_MAX_LEN} bytes or less")
}

/// The report a refusal states for an `environmentVariables` map carrying a key that is no
/// `EnvironmentVariableKey`, over the map `quoted`: the key shape's whole declared set, in
/// the order a clause states it.
fn environment_key_report(quoted: &str) -> String {
    format!(
        "1 validation error detected: Value '{quoted}' at 'environmentVariables' failed to \
         satisfy constraint: Map keys must satisfy constraint: [Member must have length less \
         than or equal to {ENVIRONMENT_VARIABLE_KEY_MAX_LEN}, Member must have length greater \
         than or equal to {ENVIRONMENT_VARIABLE_KEY_MIN_LEN}, Member must satisfy regular \
         expression pattern: {ENVIRONMENT_VARIABLE_KEY_PATTERN}]"
    )
}

/// One Event API with one channel namespace's worth of data source on it, as its `apiId`.
async fn event_api(router: &MultiServiceRouter, name: &str) -> String {
    let created = call(
        router,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": name,
            "eventConfig": event_config(
                &["API_KEY"],
                &["API_KEY"],
                &["API_KEY"],
                &["API_KEY"],
                None,
            ),
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"seed the Event API\": expected 200, got {created:?}"
    );
    created.body["api"]["apiId"]
        .as_str()
        .expect("the created API carries an id")
        .to_string()
}

/// A `handlerConfigs` whose `onPublish`/`onSubscribe` handler takes `behavior`.
///
/// `HandlerConfig` requires both members, and `Integration` requires the data source it
/// names (`smithy_query(query="shape", shape="HandlerConfig,Integration")`), so each row
/// carries them.
fn handler_configs(handler: &str, behavior: &str) -> Value {
    json!({
        handler: {
            "behavior": behavior,
            "integration": {"dataSourceName": "orders"},
        }
    })
}

/// RULE: a value outside `HandlerBehavior`'s declared set is the validating layer's report,
/// which recites the permitted values in the order this service states them — and quotes
/// nothing of the rejected value.
///
/// The rows differ along the HANDLER the behaviour belongs to (`onPublish`, `onSubscribe`),
/// the OPERATION writing it (the create and the update of a namespace) and the value
/// submitted.
#[tokio::test]
async fn an_unlisted_handler_behavior_recites_the_services_own_value_order() {
    let router = router();
    let api_id = event_api(&router, "Events_handler_behavior").await;

    for handler in ["onPublish", "onSubscribe"] {
        for behavior in ["PASSTHROUGH", "STREAM", "direct", ""] {
            for (operation, path) in [
                (
                    "CreateChannelNamespace",
                    format!("/v2/apis/{api_id}/channelNamespaces"),
                ),
                (
                    "UpdateChannelNamespace",
                    format!("/v2/apis/{api_id}/channelNamespaces/default"),
                ),
            ] {
                let case = format!("{operation} with {handler} {behavior:?}");
                let answer = call(
                    &router,
                    "POST",
                    &path,
                    Some(json!({
                        "name": "default",
                        "handlerConfigs": handler_configs(handler, behavior),
                    })),
                )
                .await;
                let expected = format!(
                    "1 validation error detected: Value at 'handlerConfigs.{handler}.behavior' \
                     failed to satisfy constraint: Member must satisfy enum value set: \
                     {RECITED_HANDLER_BEHAVIORS}"
                );
                assert_eq!(
                    (
                        answer.status,
                        answer.error_type.as_str(),
                        answer.message.as_str()
                    ),
                    (BAD_REQUEST.0, VALIDATION_EXCEPTION, expected.as_str()),
                    "case {case:?}: expected {} {VALIDATION_EXCEPTION} {expected:?}, got \
                     {answer:?}",
                    BAD_REQUEST.0
                );
            }
        }
    }
}

/// RULE: a key of an `environmentVariables` map that is no `EnvironmentVariableKey` is
/// stated as the report at the map member, quoting the map the request carried — in the order
/// that request wrote its entries — and listing the key shape's whole declared set: one
/// validation error whatever the key got wrong.
///
/// The rows differ along WHICH requirement the key breaks (one character short of the
/// minimum, one past the maximum, a character the expression admits nowhere, a leading digit
/// the expression admits nowhere at the start), and along how many entries the map holds.
#[tokio::test]
async fn an_environment_variable_key_states_the_map_key_report() {
    let router = router();
    let api_id = create_api(&router, "Api_environment_keys").await;
    let path = format!("/v1/apis/{api_id}/environmentVariables");

    let over_long = "K".repeat(ENVIRONMENT_VARIABLE_KEY_MAX_LEN + 1);
    let rows: Vec<(String, Value, String)> = vec![
        (
            "one character short of the minimum".to_string(),
            json!({"Q": "x"}),
            "{Q=x}".to_string(),
        ),
        (
            "one character past the maximum".to_string(),
            json!({ over_long.clone(): "x" }),
            format!("{{{over_long}=x}}"),
        ),
        (
            "a hyphen, which the expression admits nowhere".to_string(),
            json!({"STAGE-LABEL": "beta"}),
            "{STAGE-LABEL=beta}".to_string(),
        ),
        (
            "a leading digit".to_string(),
            json!({"1STAGE": "beta"}),
            "{1STAGE=beta}".to_string(),
        ),
        (
            "a leading underscore, which the expression admits only after a letter".to_string(),
            json!({"_STAGE": "beta"}),
            "{_STAGE=beta}".to_string(),
        ),
        (
            "an offending key beside a well-formed one, quoted in the order sent".to_string(),
            json!({"STAGE-LABEL": "beta", "AREA": "eu"}),
            "{STAGE-LABEL=beta, AREA=eu}".to_string(),
        ),
    ];

    for (case, variables, quoted) in &rows {
        let expected = environment_key_report(quoted);
        let answer = call(
            &router,
            "PUT",
            &path,
            Some(json!({"environmentVariables": variables})),
        )
        .await;
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (BAD_REQUEST.0, BAD_REQUEST.1, expected.as_str()),
            "case {case:?}: expected {} {} {expected:?}, got {answer:?}",
            BAD_REQUEST.0,
            BAD_REQUEST.1
        );
    }

    // The refused writes left the API holding no variable at all, and keys on each published
    // bound of the key shape round-trip — so the refusals are about the key rule.
    let read = call(&router, "GET", &path, None).await;
    assert_eq!(
        read.body["environmentVariables"],
        json!({}),
        "case \"a refused write\": expected no variable stored, got {read:?}"
    );

    let shortest = "K".repeat(ENVIRONMENT_VARIABLE_KEY_MIN_LEN);
    let longest = "K".repeat(ENVIRONMENT_VARIABLE_KEY_MAX_LEN);
    let mut admitted = Map::new();
    admitted.insert(shortest.clone(), json!("x"));
    admitted.insert(longest.clone(), json!("y"));
    admitted.insert("STAGE_1".to_string(), json!("beta"));
    let written = call(
        &router,
        "PUT",
        &path,
        Some(json!({"environmentVariables": Value::Object(admitted.clone())})),
    )
    .await;
    assert_eq!(
        written.status, 200,
        "case \"keys on each published bound\": expected the write to be served, got {written:?}"
    );
    let read = call(&router, "GET", &path, None).await;
    assert_eq!(
        read.body["environmentVariables"],
        Value::Object(admitted),
        "case \"keys on each published bound\": expected them to round-trip, got {read:?}"
    );
}

/// RULE: an operation that READS a caller-supplied definition in a declared `format` states a
/// format it does not know as the DEFINITION it could not read, where an operation that only
/// REPORTS in that format states the member and the value.
///
/// The rows differ along the value submitted (another serialisation language, a declared
/// value in the wrong case, an empty one) and along the OPERATION that reads the definition.
#[tokio::test]
async fn an_unknown_type_definition_format_states_the_unreadable_definition() {
    let router = router();
    let api_id = create_api(&router, "Api_type_format").await;
    let definition = "type Order { id: ID! }";

    for format in ["YAML", "sdl", "JSON5", ""] {
        for (operation, method, path) in [
            (
                "CreateType",
                "POST",
                format!("/v1/apis/{api_id}/types"),
            ),
            (
                "UpdateType",
                "POST",
                format!("/v1/apis/{api_id}/types/Order"),
            ),
        ] {
            let case = format!("{operation} with format {format:?}");
            let answer = call(
                &router,
                method,
                &path,
                Some(json!({"definition": definition, "format": format})),
            )
            .await;
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, DEFINITION_NOT_READABLE),
                "case {case:?}: expected {} {} {DEFINITION_NOT_READABLE:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
        }
    }

    // A format the model declares is served, so the refusals above are about the value.
    let created = call(
        &router,
        "POST",
        &format!("/v1/apis/{api_id}/types"),
        Some(json!({"definition": definition, "format": "SDL"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"a declared format\": expected the create to be served, got {created:?}"
    );
}

/// RULE: a `code` outside the bounds its shape declares takes the service's own sentence for
/// the bound it crossed — the missing definition for an EMPTY value, and the ceiling for one
/// past it — with nothing of the submitted module in the message.
///
/// The rows differ along the OPERATION that stores a definition (a resolver's and a
/// function's) and along the bound crossed; a definition inside the bounds is stored, so each
/// refusal is about that bound.
#[tokio::test]
async fn a_code_outside_its_bounds_states_the_services_own_sentence() {
    let router = router();
    let api_id = create_api(&router, "Api_code_bounds").await;
    let created = call(
        &router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({"name": "orders", "type": "NONE"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case \"seed the data source\": expected 200, got {created:?}"
    );
    let runtime = json!({"name": "APPSYNC_JS", "runtimeVersion": "1.0.0"});

    let over_long = format!(
        "// {}\nexport function request(ctx) {{ return {{}} }}",
        "c".repeat(CODE_MAX_LEN)
    );
    for (case, code, expected) in [
        ("an empty definition", String::new(), CODE_NOT_PROVIDED.to_string()),
        (
            "a definition past the ceiling",
            over_long,
            code_ceiling_refusal(),
        ),
    ] {
        for (operation, path, body) in [
            (
                "CreateResolver",
                format!("/v1/apis/{api_id}/types/Query/resolvers"),
                json!({
                    "typeName": "Query",
                    "fieldName": "orders",
                    "dataSourceName": "orders",
                    "runtime": runtime,
                    "code": code,
                }),
            ),
            (
                "CreateFunction",
                format!("/v1/apis/{api_id}/functions"),
                json!({
                    "name": "resolve_orders",
                    "dataSourceName": "orders",
                    "runtime": runtime,
                    "code": code,
                }),
            ),
        ] {
            let case = format!("{operation} with {case}");
            let answer = call(&router, "POST", &path, Some(body)).await;
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (BAD_REQUEST.0, BAD_REQUEST.1, expected.as_str()),
                "case {case:?}: expected {} {} {expected:?}, got {answer:?}",
                BAD_REQUEST.0,
                BAD_REQUEST.1
            );
            assert!(
                !answer.message.contains("constraint"),
                "case {case:?}: expected the service's sentence rather than a constraint \
                 report, got {answer:?}"
            );
        }
    }

    // A definition on the shortest length the shape admits is stored, so the empty row above
    // is about that bound.
    let shortest = ";".repeat(CODE_MIN_LEN);
    let answer = call(
        &router,
        "POST",
        &format!("/v1/apis/{api_id}/functions"),
        Some(json!({
            "name": "resolve_shortest",
            "dataSourceName": "orders",
            "runtime": runtime,
            "code": shortest,
        })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"a definition on the shortest length admitted\": expected the create to be \
         served, got {answer:?}"
    );
}

/// RULE: a user-pool configuration belongs to the `AMAZON_COGNITO_USER_POOLS` authentication
/// type, so an API that does not authenticate with that type is NOT judged on it: the call
/// succeeds, the response echoes the configuration it was sent, and the stored API carries
/// none of it. An API that DOES authenticate with that type is judged on it and keeps it.
///
/// The rows differ along the authentication type the API is created with, and along the
/// `defaultAction` submitted (a value outside the declared set, and each value inside it).
#[tokio::test]
async fn a_user_pool_configuration_is_judged_only_by_the_api_it_configures() {
    let router = router();

    /// A `userPoolConfig` naming `action` as its default action: `UserPoolConfig` requires
    /// the pool, its Region and that action
    /// (`smithy_query(query="shape", shape="UserPoolConfig")`).
    fn user_pool_config(action: &str) -> Value {
        json!({
            "userPoolId": "eu-west-1_pool",
            "awsRegion": "eu-west-1",
            "defaultAction": action,
        })
    }

    async fn create(
        router: &MultiServiceRouter,
        name: &str,
        authentication_type: &str,
        config: Value,
    ) -> Answer {
        call(
            router,
            "POST",
            "/v1/apis",
            Some(json!({
                "name": name,
                "authenticationType": authentication_type,
                "userPoolConfig": config,
            })),
        )
        .await
    }

    // An API of a type the configuration does not configure: the create is served, echoes
    // the configuration verbatim, and the stored API carries none.
    for authentication_type in ["AWS_IAM", "API_KEY"] {
        for action in ["PERMIT", "ALLOW", "deny", ""] {
            let case = format!("{authentication_type} with defaultAction {action:?}");
            let config = user_pool_config(action);
            let created = create(
                &router,
                "Api_user_pool_unjudged",
                authentication_type,
                config.clone(),
            )
            .await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: expected the create to be served, got {created:?}"
            );
            assert_eq!(
                created.body["graphqlApi"]["userPoolConfig"], config,
                "case {case:?}: expected the configuration echoed verbatim, got {:?}",
                created.body["graphqlApi"]["userPoolConfig"]
            );

            let api_id = created.body["graphqlApi"]["apiId"]
                .as_str()
                .expect("the created API carries an id")
                .to_string();
            let read = call(&router, "GET", &format!("/v1/apis/{api_id}"), None).await;
            assert_eq!(
                read.body["graphqlApi"]["userPoolConfig"],
                Value::Null,
                "case {case:?}: expected the stored API to carry no user-pool configuration, \
                 got {read:?}"
            );
        }
    }

    // An API of the type the configuration DOES configure is judged on it: a value outside
    // the declared set is the validating layer's report, with the rejected value withheld.
    for action in ["PERMIT", "allow", ""] {
        let case = format!("AMAZON_COGNITO_USER_POOLS with defaultAction {action:?}");
        let answer = create(
            &router,
            "Api_user_pool_judged",
            "AMAZON_COGNITO_USER_POOLS",
            user_pool_config(action),
        )
        .await;
        let expected = format!(
            "1 validation error detected: Value at 'userPoolConfig.defaultAction' failed to \
             satisfy constraint: Member must satisfy enum value set: [{}]",
            DEFAULT_ACTIONS.join(", ")
        );
        assert_eq!(
            (
                answer.status,
                answer.error_type.as_str(),
                answer.message.as_str()
            ),
            (BAD_REQUEST.0, VALIDATION_EXCEPTION, expected.as_str()),
            "case {case:?}: expected {} {VALIDATION_EXCEPTION} {expected:?}, got {answer:?}",
            BAD_REQUEST.0
        );
    }

    // Each declared value is served and KEPT, so the API that is configured by it reads it
    // back.
    for action in DEFAULT_ACTIONS {
        let config = user_pool_config(action);
        let created = create(
            &router,
            "Api_user_pool_kept",
            "AMAZON_COGNITO_USER_POOLS",
            config.clone(),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case \"defaultAction {action}\": expected the create to be served, got {created:?}"
        );
        let api_id = created.body["graphqlApi"]["apiId"]
            .as_str()
            .expect("the created API carries an id")
            .to_string();
        let read = call(&router, "GET", &format!("/v1/apis/{api_id}"), None).await;
        assert_eq!(
            read.body["graphqlApi"]["userPoolConfig"], config,
            "case \"defaultAction {action}\": expected the stored configuration back, got \
             {read:?}"
        );
    }
}
