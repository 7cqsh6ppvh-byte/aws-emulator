// SPDX-License-Identifier: CC0-1.0

//! The app and environment lifecycle, end to end over HTTP.
//!
//! Every case drives the real wire path — an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the `restJson1` protocol, the boundary
//! constraint validation and the handlers all run — and asserts the response BODY, not
//! just the status. The store is the one shared engine, so what one request writes is
//! what the next request reads.
//!
//! The rules under test:
//!
//! * an app is PERSISTED under the name it is created with, and every member `GetApp`
//!   and `ListApps` report comes from that stored app — the same ARN, the same source,
//!   web and backend settings, the same creation instant — until `DeleteApp` removes it;
//! * `CreateApp` MATERIALISES the two environments `DefaultEnvironmentsConfiguration`
//!   describes, so each is served by `GetEnvironment` exactly as one
//!   `CreateEnvironment` added is;
//! * a name already in use is a 409, a name that resolves to nothing is a 404, and a
//!   listing resumes exactly after the app its previous `NextToken` named.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_amplifygen3_omega::EmulatedService;

/// The region every request below signs for, and so the region segment of every ARN
/// those requests mint.
const REGION: &str = "us-east-1";

/// The region `state::DEFAULT_REGION` mints an ARN in when the request carries no usable
/// credential scope.
const DEFAULT_REGION: &str = "us-east-1";

/// The account id every ARN this emulator mints carries (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// The names `CreateApp` gives the two environments it creates, from
/// `state::default_environment_name`: the lowercased `AppEnvironmentType` value, whose
/// members are `PRODUCTION` and `PREVIEW` (`smithy_query shape=AppEnvironmentType`).
const PRODUCTION_ENVIRONMENT: &str = "production";
const PREVIEW_ENVIRONMENT: &str = "preview";

/// The build commands an app stores when the request names none, from
/// `state::DEFAULT_INSTALL_COMMAND` and its siblings.
const DEFAULT_INSTALL_COMMAND: &str = "npm ci";
const DEFAULT_BUILD_COMMAND: &str = "npm run build";
const DEFAULT_OUTPUT_DIRECTORY: &str = ".amplify-hosting";

/// The migrations directory an app's backend takes when the request names none or names
/// the empty string, from `state::DEFAULT_MIGRATIONS_DIRECTORY`.
const DEFAULT_MIGRATIONS_DIRECTORY: &str = "migrations";

/// The permission mode an environment's role takes when the request names none, from
/// `state::DEFAULT_PERMISSION_MODE`.
const DEFAULT_PERMISSION_MODE: &str = "SCOPED";

/// How long a case may wait for a transition the clock owes before giving up. Generous
/// against `state::BACKEND_SETTLE_DELAY` so a loaded or slow host does not fail a case
/// that is only waiting for a condition to hold.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between two looks at a condition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// An emulator holding only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    // These requests carry an unverifiable placeholder signature: this suite tests the
    // operations, not SigV4.
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// What a dispatched request answered.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype`; empty on success.
    error_code: String,
    body: Value,
}

impl Reply {
    /// The response body, asserting the call succeeded.
    fn ok(&self, case: &str) -> &Value {
        assert_eq!(
            self.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?} {:?}",
            self.status, self.error_code, self.body
        );
        &self.body
    }

    /// Assert the call was refused with `status` and `code`, and that the message says
    /// something.
    fn refused(&self, case: &str, status: u16, code: &str) {
        assert_eq!(
            (self.status, self.error_code.as_str()),
            (status, code),
            "case {case:?}: expected HTTP {status} {code}, got {} {:?} {:?}",
            self.status,
            self.error_code,
            self.body
        );
        assert!(
            !self.message().is_empty(),
            "case {case:?}: expected a refusal message, got {:?}",
            self.body
        );
    }

    /// The refusal's `message` member.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// Send one request through the router, exactly as the server front door does. The
/// credential scope's region is what the handlers mint ARNs in.
async fn send(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    region: &str,
    body: Option<&Value>,
) -> Reply {
    send_with_scope(router, method, path, region, Some(region), body).await
}

/// Send one request whose `Host` names `host_region`'s endpoint and whose SigV4
/// credential scope names `scope_region` — or, for `None`, that carries no
/// `Authorization` header at all, the unsigned form a service claims by its endpoint
/// host alone.
async fn send_with_scope(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    host_region: &str,
    scope_region: Option<&str>,
    body: Option<&Value>,
) -> Reply {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://amplifygen3.{host_region}.amazonaws.com{path}"
        ));
    if let Some(scope_region) = scope_region {
        request = request.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{scope_region}/amplifygen3/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        );
    }
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&raw)}))
    };
    Reply {
        status,
        error_code,
        body,
    }
}

/// `CreateApp`: `POST /apps`.
async fn create_app(router: &MultiServiceRouter, body: &Value) -> Reply {
    send(router, "POST", "/apps", REGION, Some(body)).await
}

/// `GetApp`: `GET /apps/{AppName}`.
async fn get_app(router: &MultiServiceRouter, app_name: &str) -> Reply {
    send(router, "GET", &format!("/apps/{app_name}"), REGION, None).await
}

/// `ListApps`: `GET /apps`, with `maxResults` and `nextToken` when they are given.
async fn list_apps(
    router: &MultiServiceRouter,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> Reply {
    let mut query: Vec<String> = Vec::new();
    if let Some(max_results) = max_results {
        query.push(format!("maxResults={max_results}"));
    }
    if let Some(next_token) = next_token {
        query.push(format!("nextToken={}", percent_encoded(next_token)));
    }
    let path = if query.is_empty() {
        "/apps".to_string()
    } else {
        format!("/apps?{}", query.join("&"))
    };
    send(router, "GET", &path, REGION, None).await
}

/// `value` as a query-string parameter carries it: RFC 3986 percent-encoding over
/// everything but the unreserved set, which is what an AWS SDK applies to a
/// `@httpQuery` member and what a base64 continuation token needs. The encoder is
/// `percent_encoding`'s, not one written here.
fn percent_encoded(value: &str) -> String {
    ::percent_encoding::utf8_percent_encode(value, ::percent_encoding::NON_ALPHANUMERIC)
        .to_string()
}

/// `CreateEnvironment`: `POST /apps/{AppName}/environments`.
async fn create_environment(
    router: &MultiServiceRouter,
    app_name: &str,
    body: &Value,
) -> Reply {
    send(
        router,
        "POST",
        &format!("/apps/{app_name}/environments"),
        REGION,
        Some(body),
    )
    .await
}

/// `GetEnvironment`: `GET /apps/{AppName}/environments/{EnvironmentName}`.
async fn get_environment(
    router: &MultiServiceRouter,
    app_name: &str,
    environment_name: &str,
) -> Reply {
    send(
        router,
        "GET",
        &format!("/apps/{app_name}/environments/{environment_name}"),
        REGION,
        None,
    )
    .await
}

/// `DeleteApp`: `DELETE /apps/{AppName}`.
async fn delete_app(router: &MultiServiceRouter, app_name: &str) -> Reply {
    send(router, "DELETE", &format!("/apps/{app_name}"), REGION, None).await
}

/// The IAM role an environment of `app_name` runs under. Any value within
/// `EnvironmentRoleArn`'s `@length(min: 20, max: 2048)`.
fn role_arn(app_name: &str, suffix: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{app_name}-{suffix}")
}

/// A `DefaultEnvironmentsConfiguration` naming one entry per `AppEnvironmentType`
/// value, each with the role that type's environment runs under.
fn default_environments(app_name: &str) -> Value {
    json!([
        {
            "EnvironmentType": "PRODUCTION",
            "EnvironmentPermissionsConfig": {"ExecutionRoleArn": role_arn(app_name, "prod")},
        },
        {
            "EnvironmentType": "PREVIEW",
            "EnvironmentPermissionsConfig": {
                "ExecutionRoleArn": role_arn(app_name, "preview"),
                "PermissionMode": "FULL",
            },
        },
    ])
}

/// The smallest `CreateApp` request for `app_name`: the two members the model makes
/// `@required`.
fn minimal_app(app_name: &str) -> Value {
    json!({
        "AppName": app_name,
        "DefaultEnvironmentsConfiguration": default_environments(app_name),
    })
}

/// The ARN `CreateApp` mints for `app_name` in `region`, as `state::app_arn` builds it:
/// the `app/<AppName>` prefix of the model's own `BranchArn` pattern
/// (`smithy_query shape=BranchArn`).
fn expected_app_arn(region: &str, app_name: &str) -> String {
    format!("arn:aws:amplifygen3:{region}:{ACCOUNT}:app/{app_name}")
}

/// The build settings a response reports for an app created with none.
fn default_build_config() -> Value {
    json!({
        "InstallCommand": DEFAULT_INSTALL_COMMAND,
        "BuildCommand": DEFAULT_BUILD_COMMAND,
        "OutputDirectory": DEFAULT_OUTPUT_DIRECTORY,
    })
}

/// An app round-trips: every member `GetApp` reports comes from what `CreateApp`
/// stored, over the whole span of request shapes — no source at all, a GitHub source, a
/// GitLab source, build settings given in part and in full.
#[tokio::test]
async fn an_app_round_trips_through_get_app() {
    let router = emulator();

    // Rows differ along what the rule generalises over: which source union member the
    // app carries (or none), how much of the build configuration the request names, and
    // whether the app has a backend.
    let rows: Vec<(&str, Value, Value, Value)> = vec![
        (
            "no source and no web settings",
            minimal_app("frontend-only"),
            Value::Null,
            json!({"BuildConfig": default_build_config()}),
        ),
        (
            "a GitHub source and no web settings",
            json!({
                "AppName": "github-app",
                "DefaultEnvironmentsConfiguration": default_environments("github-app"),
                "SourceConfig": {"GitHubSource": {
                    "RepositoryUrl": "https://github.com/example/site",
                    "ProductionBranch": "main",
                }},
            }),
            // `ProductionBranch` is NOT reported: "CreateApp uses this only to set the
            // branch patterns of the Production and Preview environments that it
            // creates. The app doesn't store it."
            json!({"GitHubSource": {"RepositoryUrl": "https://github.com/example/site"}}),
            json!({"BuildConfig": default_build_config()}),
        ),
        (
            "a GitLab source and a part of the build settings",
            json!({
                "AppName": "gitlab-app",
                "DefaultEnvironmentsConfiguration": default_environments("gitlab-app"),
                "SourceConfig": {"GitLabSource": {
                    "RepositoryUrl": "https://gitlab.com/team/site",
                    "Owner": "team",
                    "ProductionBranch": "release",
                }},
                "Web": {"BuildConfig": {"BuildCommand": "pnpm build"}},
            }),
            json!({"GitLabSource": {
                "RepositoryUrl": "https://gitlab.com/team/site",
                "Owner": "team",
            }}),
            json!({"BuildConfig": {
                "InstallCommand": DEFAULT_INSTALL_COMMAND,
                "BuildCommand": "pnpm build",
                "OutputDirectory": DEFAULT_OUTPUT_DIRECTORY,
            }}),
        ),
        (
            "every build setting named",
            json!({
                "AppName": "fully-configured",
                "DefaultEnvironmentsConfiguration": default_environments("fully-configured"),
                "Web": {"BuildConfig": {
                    "InstallCommand": "yarn install --immutable",
                    "BuildCommand": "yarn build",
                    "RootDirectory": "apps/web",
                    "OutputDirectory": "dist",
                }},
                "Tags": {"team": "web"},
            }),
            Value::Null,
            json!({"BuildConfig": {
                "InstallCommand": "yarn install --immutable",
                "BuildCommand": "yarn build",
                "RootDirectory": "apps/web",
                "OutputDirectory": "dist",
            }}),
        ),
    ];

    for (case, request, expected_source, expected_web) in rows {
        let app_name = request["AppName"].as_str().expect("the row names the app");
        let created = create_app(&router, &request).await;
        let app_arn = created.ok(case)["AppArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            app_arn,
            expected_app_arn(REGION, app_name),
            "case {case:?}: expected the ARN the model's pattern describes, got {app_arn:?}"
        );

        let read = get_app(&router, app_name).await;
        let app = read.ok(case).clone();
        assert_eq!(
            app["AppArn"].as_str(),
            Some(app_arn.as_str()),
            "case {case:?}: GetApp must report the ARN CreateApp minted, got {:?}",
            app["AppArn"]
        );
        assert_eq!(
            app["AppName"].as_str(),
            Some(app_name),
            "case {case:?}: expected the stored app name, got {:?}",
            app["AppName"]
        );
        assert_eq!(
            app.get("SourceConfig").cloned().unwrap_or(Value::Null),
            expected_source,
            "case {case:?}: expected the stored source settings, got {:?}",
            app.get("SourceConfig")
        );
        assert_eq!(
            app["Web"], expected_web,
            "case {case:?}: expected the stored web settings, got {:?}",
            app["Web"]
        );
        // "Omitted when the app has no web ACL association", and nothing has associated
        // one.
        assert!(
            app.get("WafConfigs").is_none(),
            "case {case:?}: expected no WafConfigs, got {:?}",
            app.get("WafConfigs")
        );
        // Created without a `Backend`: "Omit this for a frontend-only app."
        assert!(
            app.get("Backend").is_none(),
            "case {case:?}: expected no Backend, got {:?}",
            app.get("Backend")
        );
        assert!(
            app["CreatedAt"].as_f64().is_some_and(|at| at > 0.0),
            "case {case:?}: expected a CreatedAt instant, got {:?}",
            app["CreatedAt"]
        );
        assert!(
            app.get("UpdatedAt").is_none(),
            "case {case:?}: expected no UpdatedAt on an app nothing has updated, got {:?}",
            app.get("UpdatedAt")
        );

        // Two reads of one app agree: nothing a read does changes what the next caller
        // sees.
        let again = get_app(&router, app_name).await;
        assert_eq!(
            again.ok(case),
            &app,
            "case {case:?}: two reads of one app must report the same thing"
        );
    }
}

/// The two environments `CreateApp` describes are MATERIALISED: `GetEnvironment` serves
/// each with the type it is for, the role its permissions config named, and the branch
/// patterns the app's production branch implies.
#[tokio::test]
async fn create_app_materialises_the_two_default_environments() {
    let router = emulator();

    // One app with a source repository and one without, because the branch patterns a
    // default environment tracks exist only for an app that has a source.
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            "an app with a GitHub source",
            json!({
                "AppName": "sourced",
                "DefaultEnvironmentsConfiguration": default_environments("sourced"),
                "SourceConfig": {"GitHubSource": {
                    "RepositoryUrl": "https://github.com/example/site",
                    "ProductionBranch": "trunk",
                }},
            }),
            true,
        ),
        ("an app with no source", minimal_app("sourceless"), false),
    ];

    for (case, request, has_source) in rows {
        let app_name = request["AppName"].as_str().expect("the row names the app");
        create_app(&router, &request).await.ok(case);

        for (environment_name, environment_type, role_suffix, permission_mode) in [
            (PRODUCTION_ENVIRONMENT, "PRODUCTION", "prod", DEFAULT_PERMISSION_MODE),
            (PREVIEW_ENVIRONMENT, "PREVIEW", "preview", "FULL"),
        ] {
            let case = format!("{case}: its {environment_name} environment");
            let read = get_environment(&router, app_name, environment_name).await;
            let environment = read.ok(&case).clone();
            assert_eq!(
                environment["Type"].as_str(),
                Some(environment_type),
                "case {case:?}: expected Type {environment_type}, got {:?}",
                environment["Type"]
            );
            assert_eq!(
                environment["EnvironmentArn"].as_str(),
                Some(
                    format!(
                        "{}/environment/{environment_name}",
                        expected_app_arn(REGION, app_name)
                    )
                    .as_str()
                ),
                "case {case:?}: expected the environment ARN under the app's, got {:?}",
                environment["EnvironmentArn"]
            );
            assert_eq!(
                environment["EnvironmentRoleArn"].as_str(),
                Some(role_arn(app_name, role_suffix).as_str()),
                "case {case:?}: expected the role the permissions config named, got {:?}",
                environment["EnvironmentRoleArn"]
            );
            assert_eq!(
                environment["EnvironmentRolePermissionMode"].as_str(),
                Some(permission_mode),
                "case {case:?}: expected permission mode {permission_mode}, got {:?}",
                environment["EnvironmentRolePermissionMode"]
            );
            assert_eq!(
                environment["AppName"].as_str(),
                Some(app_name),
                "case {case:?}: expected the holding app's name, got {:?}",
                environment["AppName"]
            );
            assert!(
                environment["CreatedAt"].as_f64().is_some_and(|at| at > 0.0),
                "case {case:?}: expected a CreatedAt instant, got {:?}",
                environment["CreatedAt"]
            );
            // An app with no source has no branches to track, so its default
            // environments carry no source settings at all.
            let expected_source = if !has_source {
                Value::Null
            } else if environment_type == "PRODUCTION" {
                json!({"GitSource": {
                    "BranchMatchPatterns": ["trunk"],
                    "DeploymentTriggerEvents": ["PUSH"],
                }})
            } else {
                json!({"GitSource": {
                    "BranchMatchPatterns": ["*"],
                    "DeploymentTriggerEvents": ["PULL_REQUEST"],
                }})
            };
            assert_eq!(
                environment
                    .get("SourceConfig")
                    .cloned()
                    .unwrap_or(Value::Null),
                expected_source,
                "case {case:?}: expected the source settings the app's production branch \
                 implies, got {:?}",
                environment.get("SourceConfig")
            );
            // The app has no backend, so neither does its environment: "Present only
            // when the app has a backend."
            assert!(
                environment.get("Backend").is_none(),
                "case {case:?}: expected no Backend, got {:?}",
                environment.get("Backend")
            );
        }
    }
}

/// An environment a caller adds round-trips, and is always `CUSTOM`: the app's two
/// typed environments are the ones `CreateApp` created.
#[tokio::test]
async fn an_environment_round_trips_through_get_environment() {
    let router = emulator();
    const APP: &str = "env-host";
    create_app(&router, &minimal_app(APP)).await.ok("the app");

    // Rows differ along which optional member groups the request carries.
    let rows: Vec<(&str, Value)> = vec![
        (
            "only the required members",
            json!({
                "EnvironmentName": "staging",
                "EnvironmentRoleArn": role_arn(APP, "staging"),
            }),
        ),
        (
            "a permission mode, a source and trigger events",
            json!({
                "EnvironmentName": "qa",
                "EnvironmentRoleArn": role_arn(APP, "qa"),
                "EnvironmentRolePermissionMode": "FULL",
                "SourceConfig": {"GitSource": {
                    "BranchMatchPatterns": ["qa/*", "hotfix/*"],
                    "DeploymentTriggerEvents": ["PUSH", "PULL_REQUEST"],
                }},
            }),
        ),
        (
            "a gradual rollout, web settings, a network config and tags",
            json!({
                "EnvironmentName": "canary-1",
                "EnvironmentRoleArn": role_arn(APP, "canary"),
                "GradualRolloutConfig": {"PresetConfig": {
                    "Preset": "CANARY_10_PERCENT_5_MINUTES",
                }},
                "Web": {
                    "EnvironmentAliasConfig": {"RoutingMode": "MANUAL"},
                    "SkewProtectionConfig": {"Status": "ENABLED", "CookieMaxAgeSeconds": 3600},
                },
                "NetworkConfig": {
                    "BuildNetworkConnectorArn": format!(
                        "arn:aws:amplifygen3:{REGION}:{ACCOUNT}:network-connector/build"
                    ),
                },
                "Tags": {"tier": "canary"},
            }),
        ),
    ];

    for (case, request) in rows {
        let environment_name = request["EnvironmentName"]
            .as_str()
            .expect("the row names the environment");
        let created = create_environment(&router, APP, &request).await;
        let environment_arn = created.ok(case)["EnvironmentArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            environment_arn,
            format!(
                "{}/environment/{environment_name}",
                expected_app_arn(REGION, APP)
            ),
            "case {case:?}: expected the environment ARN under the app's, got \
             {environment_arn:?}"
        );

        let read = get_environment(&router, APP, environment_name).await;
        let environment = read.ok(case).clone();
        assert_eq!(
            environment["EnvironmentArn"].as_str(),
            Some(environment_arn.as_str()),
            "case {case:?}: GetEnvironment must report the ARN CreateEnvironment minted, \
             got {:?}",
            environment["EnvironmentArn"]
        );
        assert_eq!(
            environment["EnvironmentName"].as_str(),
            Some(environment_name),
            "case {case:?}: expected the stored environment name, got {:?}",
            environment["EnvironmentName"]
        );
        // An environment a caller adds is neither the app's production nor its preview
        // environment.
        assert_eq!(
            environment["Type"].as_str(),
            Some("CUSTOM"),
            "case {case:?}: expected Type CUSTOM, got {:?}",
            environment["Type"]
        );
        assert_eq!(
            environment["EnvironmentRoleArn"].as_str(),
            request["EnvironmentRoleArn"].as_str(),
            "case {case:?}: expected the role the request named, got {:?}",
            environment["EnvironmentRoleArn"]
        );
        assert_eq!(
            environment["EnvironmentRolePermissionMode"].as_str(),
            Some(
                request["EnvironmentRolePermissionMode"]
                    .as_str()
                    .unwrap_or(DEFAULT_PERMISSION_MODE)
            ),
            "case {case:?}: expected the permission mode the request named or the default, \
             got {:?}",
            environment["EnvironmentRolePermissionMode"]
        );
        for member in [
            "SourceConfig",
            "GradualRolloutConfig",
            "NetworkConfig",
        ] {
            assert_eq!(
                environment.get(member).cloned().unwrap_or(Value::Null),
                request.get(member).cloned().unwrap_or(Value::Null),
                "case {case:?}: expected {member} as it was stored, got {:?}",
                environment.get(member)
            );
        }
        // `Web` is reported with the access-log settings this create does not take left
        // absent, so the request's two members are what comes back.
        match request.get("Web") {
            None => assert!(
                environment.get("Web").is_none(),
                "case {case:?}: expected no Web, got {:?}",
                environment.get("Web")
            ),
            Some(web) => {
                for member in ["EnvironmentAliasConfig", "SkewProtectionConfig"] {
                    assert_eq!(
                        environment["Web"].get(member).cloned().unwrap_or(Value::Null),
                        web.get(member).cloned().unwrap_or(Value::Null),
                        "case {case:?}: expected Web.{member} as it was stored, got {:?}",
                        environment["Web"].get(member)
                    );
                }
            }
        }
        assert!(
            environment["CreatedAt"].as_f64().is_some_and(|at| at > 0.0),
            "case {case:?}: expected a CreatedAt instant, got {:?}",
            environment["CreatedAt"]
        );
    }
}

/// A name already in use is refused, and the refusal leaves what is stored alone: the
/// second `CreateApp` neither replaces the first app nor adds a second, and an
/// environment name the app already has — including one of the two `CreateApp` created —
/// is refused the same way.
#[tokio::test]
async fn a_name_already_in_use_is_refused_and_changes_nothing() {
    let router = emulator();
    const APP: &str = "taken";

    let first = create_app(&router, &minimal_app(APP)).await;
    let app_arn = first.ok("the first create")["AppArn"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // A second create of the same name, with DIFFERENT settings, so a create that
    // silently overwrote would be visible in the read below.
    let second = create_app(
        &router,
        &json!({
            "AppName": APP,
            "DefaultEnvironmentsConfiguration": default_environments(APP),
            "Web": {"BuildConfig": {"BuildCommand": "make"}},
        }),
    )
    .await;
    second.refused("a second app of the same name", 409, "ConflictException");
    assert!(
        second.message().contains(APP),
        "case a second app of the same name: expected the refusal to name the app, got {:?}",
        second.message()
    );

    let read = get_app(&router, APP).await;
    let app = read.ok("the app after the refused create").clone();
    assert_eq!(
        app["AppArn"].as_str(),
        Some(app_arn.as_str()),
        "case the app after the refused create: expected the first app's ARN, got {:?}",
        app["AppArn"]
    );
    assert_eq!(
        app["Web"]["BuildConfig"]["BuildCommand"].as_str(),
        Some(DEFAULT_BUILD_COMMAND),
        "case the app after the refused create: the refused create must not have written, \
         got {:?}",
        app["Web"]
    );
    let listed = list_apps(&router, None, None).await;
    assert_eq!(
        listed.ok("the listing after the refused create")["Apps"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "case the listing after the refused create: expected exactly one app, got {:?}",
        listed.body["Apps"]
    );

    // Every environment name the app already has, however it came to have it.
    create_environment(
        &router,
        APP,
        &json!({
            "EnvironmentName": "staging",
            "EnvironmentRoleArn": role_arn(APP, "staging"),
        }),
    )
    .await
    .ok("the first staging environment");
    for environment_name in [PRODUCTION_ENVIRONMENT, PREVIEW_ENVIRONMENT, "staging"] {
        let request = json!({
            "EnvironmentName": environment_name,
            "EnvironmentRoleArn": role_arn(APP, "again"),
        });
        let case = format!("a second {environment_name} environment");
        let reply = create_environment(&router, APP, &request).await;
        reply.refused(&case, 409, "ConflictException");
        assert!(
            reply.message().contains(environment_name),
            "case {case:?}: expected the refusal to name the environment, got {:?}",
            reply.message()
        );
        // The environment that was already there is untouched.
        let read = get_environment(&router, APP, environment_name).await;
        let stored = read.ok(&case).clone();
        assert_ne!(
            stored["EnvironmentRoleArn"].as_str(),
            Some(role_arn(APP, "again").as_str()),
            "case {case:?}: the refused create must not have written, got {:?}",
            stored["EnvironmentRoleArn"]
        );
    }
}

/// `ListApps` walks every stored app exactly once, in the order apps are addressed by
/// name, and a `NextToken` resumes exactly after the app the previous page stopped at.
#[tokio::test]
async fn list_apps_pages_over_every_app_exactly_once() {
    let router = emulator();

    // Created in an order that is NOT the name order, so a listing that reported
    // insertion order would fail.
    let names = ["delta", "alpha", "charlie", "bravo", "echo"];
    for name in names {
        create_app(&router, &minimal_app(name)).await.ok(name);
    }
    let mut expected: Vec<&str> = names.to_vec();
    expected.sort_unstable();

    // Page sizes spanning the span of pagings: one at a time, two unequal pages, a
    // whole page at once, a page larger than the collection, and no `MaxResults` at
    // all.
    for max_results in [Some(1), Some(2), Some(3), Some(5), Some(50), None] {
        let case = format!("maxResults {max_results:?}");
        let mut walked: Vec<String> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut token: Option<String> = None;
        // One more look than there can be pages, so a listing that never ends is a
        // failure rather than a hang.
        for page in 0..=names.len() + 1 {
            let reply = list_apps(&router, max_results, token.as_deref()).await;
            let body = reply.ok(&case).clone();
            let apps = body["Apps"].as_array().cloned().unwrap_or_default();
            assert!(
                apps.len() <= max_results.unwrap_or(50) as usize,
                "case {case:?}: page {page} holds more than the page size, got {}",
                apps.len()
            );
            for app in &apps {
                let name = app["AppName"].as_str().unwrap_or_default().to_string();
                assert!(
                    seen.insert(name.clone()),
                    "case {case:?}: app {name:?} was reported twice"
                );
                assert_eq!(
                    app["AppArn"].as_str(),
                    Some(expected_app_arn(REGION, &name).as_str()),
                    "case {case:?}: expected the stored ARN for {name:?}, got {:?}",
                    app["AppArn"]
                );
                assert!(
                    app["CreatedAt"].as_f64().is_some_and(|at| at > 0.0),
                    "case {case:?}: expected a CreatedAt instant for {name:?}, got {:?}",
                    app["CreatedAt"]
                );
                walked.push(name);
            }
            match body.get("NextToken").and_then(Value::as_str) {
                None => break,
                Some(next) => {
                    assert!(
                        !apps.is_empty(),
                        "case {case:?}: page {page} handed back a token for an empty page"
                    );
                    token = Some(next.to_string());
                }
            }
        }
        assert_eq!(
            walked,
            expected.iter().map(|name| name.to_string()).collect::<Vec<_>>(),
            "case {case:?}: expected every app once in name order, got {walked:?}"
        );
    }
}

/// A `NextToken` this listing did not issue names no position in it, so it is refused
/// rather than silently restarting the walk.
#[tokio::test]
async fn list_apps_refuses_a_next_token_it_did_not_issue() {
    let router = emulator();
    for name in ["one", "two", "three"] {
        create_app(&router, &minimal_app(name)).await.ok(name);
    }

    // A real token, so the suite knows what an accepted one looks like.
    let issued = list_apps(&router, Some(1), None)
        .await
        .ok("the first page")["NextToken"]
        .as_str()
        .expect("a token for a page that stopped early")
        .to_string();
    list_apps(&router, Some(1), Some(&issued))
        .await
        .ok("the page the issued token resumes");

    // Values with the SHAPE of a token but not this store's authenticator over a
    // cursor: a name, a base64 cursor with no authenticator, and an issued token with
    // one character changed.
    let tampered = {
        let mut characters: Vec<char> = issued.chars().collect();
        let last = characters.len() - 1;
        characters[last] = if characters[last] == 'A' { 'B' } else { 'A' };
        characters.into_iter().collect::<String>()
    };
    for (case, token) in [
        ("a plain app name", "alpha".to_string()),
        (
            "a base64 cursor with no authenticator",
            aws_smithy_types::base64::encode("alpha"),
        ),
        ("an issued token with one character changed", tampered),
    ] {
        let reply = list_apps(&router, Some(1), Some(&token)).await;
        reply.refused(case, 400, "ValidationException");
    }
}

/// A name that resolves to nothing is a 404 — from the read, from the create that would
/// attach to it, and from the delete.
#[tokio::test]
async fn a_name_that_resolves_to_nothing_is_refused() {
    let router = emulator();
    const APP: &str = "present";
    create_app(&router, &minimal_app(APP)).await.ok("the app");

    let rows: Vec<(&str, Reply)> = vec![
        ("GetApp on an app nothing created", get_app(&router, "absent").await),
        (
            "GetEnvironment on an app nothing created",
            get_environment(&router, "absent", PRODUCTION_ENVIRONMENT).await,
        ),
        (
            "GetEnvironment on an environment the app does not have",
            get_environment(&router, APP, "absent").await,
        ),
        (
            "CreateEnvironment on an app nothing created",
            create_environment(
                &router,
                "absent",
                &json!({
                    "EnvironmentName": "staging",
                    "EnvironmentRoleArn": role_arn("absent", "staging"),
                }),
            )
            .await,
        ),
        ("DeleteApp on an app nothing created", delete_app(&router, "absent").await),
    ];

    for (case, reply) in rows {
        reply.refused(case, 404, "ResourceNotFoundException");
    }
}

/// `DeleteApp` removes the app AND the environments it holds, so the next caller finds
/// none of it — and deleting it twice is refused the second time, because there is
/// nothing left to address.
#[tokio::test]
async fn delete_app_removes_the_app_and_its_environments() {
    let router = emulator();
    const APP: &str = "ephemeral";
    const KEPT: &str = "kept";

    for name in [APP, KEPT] {
        create_app(&router, &minimal_app(name)).await.ok(name);
    }
    create_environment(
        &router,
        APP,
        &json!({
            "EnvironmentName": "staging",
            "EnvironmentRoleArn": role_arn(APP, "staging"),
        }),
    )
    .await
    .ok("the environment to delete with the app");

    delete_app(&router, APP).await.ok("the delete");

    // Everything the app held is gone with it.
    get_app(&router, APP)
        .await
        .refused("GetApp after the delete", 404, "ResourceNotFoundException");
    for environment_name in [PRODUCTION_ENVIRONMENT, PREVIEW_ENVIRONMENT, "staging"] {
        let case = format!("GetEnvironment on {environment_name} after the delete");
        get_environment(&router, APP, environment_name)
            .await
            .refused(&case, 404, "ResourceNotFoundException");
    }
    delete_app(&router, APP).await.refused(
        "a second delete of the same app",
        404,
        "ResourceNotFoundException",
    );

    // And nothing else is: the delete removed one app, not the store.
    let listed = list_apps(&router, None, None).await;
    let names: Vec<&str> = listed.ok("the listing after the delete")["Apps"]
        .as_array()
        .map(|apps| {
            apps.iter()
                .filter_map(|app| app["AppName"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        names,
        vec![KEPT],
        "case the listing after the delete: expected only the app that was kept, got \
         {names:?}"
    );

    // The name is free again, and the app created under it is a new one.
    create_app(&router, &minimal_app(APP))
        .await
        .ok("re-creating the deleted app");
    get_app(&router, APP).await.ok("the re-created app");
}

/// An app's backend is created asynchronously, so it reports `CREATING` until the clock
/// has made `READY` due — and the migrations directory it reports is the one the request
/// named, or the default when the request named none.
#[tokio::test]
async fn an_apps_backend_reports_creating_until_the_clock_makes_it_ready() {
    let router = emulator();

    // Rows differ along what `MigrationsDirectory` carried: absent, so the app takes
    // the default, and a directory of its own.
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "no migrations directory",
            "backend-default",
            json!({}),
            DEFAULT_MIGRATIONS_DIRECTORY,
        ),
        (
            "a migrations directory of its own",
            "backend-named",
            json!({"MigrationsDirectory": "db/migrations"}),
            "db/migrations",
        ),
    ];

    for (case, app_name, backend, expected_directory) in rows {
        let mut request = minimal_app(app_name);
        request["Backend"] = backend;
        create_app(&router, &request).await.ok(case);

        let read = get_app(&router, app_name).await;
        let app = read.ok(case).clone();
        assert_eq!(
            app["Backend"]["MigrationsDirectory"].as_str(),
            Some(expected_directory),
            "case {case:?}: expected the migrations directory {expected_directory:?}, got \
             {:?}",
            app["Backend"]
        );
        assert_eq!(
            app["Backend"]["Status"].as_str(),
            Some("CREATING"),
            "case {case:?}: a backend read straight after the create is still being \
             created, got {:?}",
            app["Backend"]
        );

        // Wait for the CONDITION the clock owes, not for a span: look again until the
        // backend reports READY or a generous deadline passes.
        let deadline = Instant::now() + SETTLE_DEADLINE;
        let mut status = String::new();
        while Instant::now() < deadline {
            let app = get_app(&router, app_name).await;
            status = app.ok(case)["Backend"]["Status"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if status == "READY" {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        assert_eq!(
            status, "READY",
            "case {case:?}: expected the backend to report READY once the clock made it \
             due, got {status:?}"
        );

        // An app WITH a backend gives every environment one, defaulted when the request
        // named nothing for it.
        for environment_name in [PRODUCTION_ENVIRONMENT, PREVIEW_ENVIRONMENT] {
            let case = format!("{case}: the backend of its {environment_name} environment");
            let read = get_environment(&router, app_name, environment_name).await;
            assert!(
                read.ok(&case).get("Backend").is_some(),
                "case {case:?}: an environment of an app with a backend has one, got {:?}",
                read.body
            );
        }
    }
}

/// The rules the model cannot state, each refused as a `ValidationException` rather
/// than stored: a name an ARN cannot carry, and a default-environments list that does
/// not describe both environment types.
#[tokio::test]
async fn a_request_the_model_cannot_refuse_is_refused_here() {
    let router = emulator();
    const APP: &str = "validations";
    create_app(&router, &minimal_app(APP)).await.ok("the app");

    // Names outside `[a-zA-Z0-9]([a-zA-Z0-9_-]*[a-zA-Z0-9])?`, the charset the model's
    // own ARN patterns give an app and environment segment
    // (`smithy_query shape=BranchArn`), plus the forms just inside it.
    let names: Vec<(&str, &str, bool)> = vec![
        ("a name with a slash", "team/site", false),
        ("a name with a dot", "my.site", false),
        ("a name opening with a hyphen", "-site", false),
        ("a name closing with a hyphen", "site-", false),
        ("a name with a space", "my site", false),
        ("one character", "a", true),
        ("hyphens and underscores inside", "a-b_c9", true),
    ];
    // What the store must hold at the end: the app this suite opened with, plus every
    // name the rule accepts and nothing else. A refused name cannot be read back
    // through `GetApp` (several of these cannot be spelled in a URI path at all), so
    // the listing is what proves nothing was stored for it.
    let mut accepted_names: Vec<String> = vec![APP.to_string()];
    for (case, name, accepted) in names {
        let reply = create_app(&router, &minimal_app(name)).await;
        if accepted {
            reply.ok(case);
            accepted_names.push(name.to_string());
        } else {
            reply.refused(case, 400, "ValidationException");
            assert!(
                reply.message().contains(name),
                "case {case:?}: expected the refusal to name the value, got {:?}",
                reply.message()
            );
        }

        let environment = json!({
            "EnvironmentName": name,
            "EnvironmentRoleArn": role_arn(APP, "probe"),
        });
        let reply = create_environment(&router, APP, &environment).await;
        if accepted {
            reply.ok(case);
            get_environment(&router, APP, name).await.ok(case);
        } else {
            reply.refused(case, 400, "ValidationException");
        }
    }

    // "Specify one entry for each environment": a two-entry list that names one type
    // twice describes only one of the app's two environments.
    let rows: Vec<(&str, Value)> = vec![
        (
            "two PRODUCTION entries",
            json!([
                {"EnvironmentType": "PRODUCTION",
                 "EnvironmentPermissionsConfig": {"ExecutionRoleArn": role_arn("x", "a")}},
                {"EnvironmentType": "PRODUCTION",
                 "EnvironmentPermissionsConfig": {"ExecutionRoleArn": role_arn("x", "b")}},
            ]),
        ),
        (
            "two PREVIEW entries",
            json!([
                {"EnvironmentType": "PREVIEW",
                 "EnvironmentPermissionsConfig": {"ExecutionRoleArn": role_arn("x", "a")}},
                {"EnvironmentType": "PREVIEW",
                 "EnvironmentPermissionsConfig": {"ExecutionRoleArn": role_arn("x", "b")}},
            ]),
        ),
    ];
    for (case, configuration) in rows {
        let reply = create_app(
            &router,
            &json!({
                "AppName": "two-of-a-kind",
                "DefaultEnvironmentsConfiguration": configuration,
            }),
        )
        .await;
        reply.refused(case, 400, "ValidationException");
        get_app(&router, "two-of-a-kind")
            .await
            .refused(case, 404, "ResourceNotFoundException");
    }

    // Nothing a refusal above touched was stored.
    let listed = list_apps(&router, None, None).await;
    let stored: Vec<&str> = listed.ok("the listing after every refusal")["Apps"]
        .as_array()
        .map(|apps| {
            apps.iter()
                .filter_map(|app| app["AppName"].as_str())
                .collect()
        })
        .unwrap_or_default();
    accepted_names.sort();
    assert_eq!(
        stored,
        accepted_names,
        "case the listing after every refusal: expected only the accepted names, got \
         {stored:?}"
    );

    // "You can specify this only when the app has a backend": an environment's backend
    // settings on an app that has none.
    let reply = create_app(
        &router,
        &json!({
            "AppName": "no-backend",
            "DefaultEnvironmentsConfiguration": json!([
                {"EnvironmentType": "PRODUCTION",
                 "EnvironmentPermissionsConfig": {"ExecutionRoleArn": role_arn("x", "a")},
                 "Backend": {"Database": {"BackupRetentionDays": 7}}},
                {"EnvironmentType": "PREVIEW",
                 "EnvironmentPermissionsConfig": {"ExecutionRoleArn": role_arn("x", "b")}},
            ]),
        }),
    )
    .await;
    reply.refused(
        "an environment backend on an app with no backend",
        400,
        "ValidationException",
    );
    let reply = create_environment(
        &router,
        APP,
        &json!({
            "EnvironmentName": "with-backend",
            "EnvironmentRoleArn": role_arn(APP, "backend"),
            "Backend": {"Auth": "{}"},
        }),
    )
    .await;
    reply.refused(
        "CreateEnvironment with a backend on an app with no backend",
        400,
        "ValidationException",
    );
}

/// Every ARN a create mints carries the region of the caller's credential scope, so the
/// ARNs a read reports are the ones the request that created them asked for.
#[tokio::test]
async fn a_minted_arn_carries_the_requests_region() {
    let router = emulator();

    // Regions spanning the partitions' spellings.
    for region in ["us-east-1", "eu-west-3", "ap-southeast-4"] {
        let app_name = format!("app-{}", region.replace('-', ""));
        let request = minimal_app(&app_name);
        let created = send(&router, "POST", "/apps", region, Some(&request)).await;
        assert_eq!(
            created.ok(region)["AppArn"].as_str(),
            Some(expected_app_arn(region, &app_name).as_str()),
            "case {region:?}: expected the ARN in the scope's region, got {:?}",
            created.body["AppArn"]
        );

        let read = send(
            &router,
            "GET",
            &format!("/apps/{app_name}/environments/{PRODUCTION_ENVIRONMENT}"),
            region,
            None,
        )
        .await;
        assert_eq!(
            read.ok(region)["EnvironmentArn"].as_str(),
            Some(
                format!(
                    "{}/environment/{PRODUCTION_ENVIRONMENT}",
                    expected_app_arn(region, &app_name)
                )
                .as_str()
            ),
            "case {region:?}: expected the environment ARN in the scope's region, got {:?}",
            read.body["EnvironmentArn"]
        );
    }

    // And what a region the scope cannot name falls back to: a value outside the region
    // label's grammar (`service_common::arn::region_label` — uppercase is not a label,
    // and neither is a value past its 20-character bound) and a request carrying no
    // credential scope at all both mint in `state::DEFAULT_REGION`.
    for (case, app_name, scope_region) in [
        (
            "an uppercase region, which is no region label",
            "fallback-uppercase",
            Some("US-EAST-1"),
        ),
        (
            "a region past the label's length bound",
            "fallback-overlong",
            Some("a-region-far-too-long-to-be-one"),
        ),
        ("no credential scope at all", "fallback-unsigned", None),
    ] {
        let request = minimal_app(app_name);
        let created = send_with_scope(
            &router,
            "POST",
            "/apps",
            DEFAULT_REGION,
            scope_region,
            Some(&request),
        )
        .await;
        assert_eq!(
            created.ok(case)["AppArn"].as_str(),
            Some(expected_app_arn(DEFAULT_REGION, app_name).as_str()),
            "case {case:?}: expected the ARN in the default region, got {:?}",
            created.body["AppArn"]
        );
    }
}
