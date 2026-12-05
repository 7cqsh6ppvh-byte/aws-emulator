// SPDX-License-Identifier: CC0-1.0

//! What a poll of an ALREADY-STARTED AppConfig configuration session resolves to once the
//! record one of its identifiers named has been DELETED and another record has taken the
//! freed name — asserted across both AppConfig APIs of the assembled emulator.
//!
//! RULE: a configuration session's triple is resolved ONCE, by the call that starts the
//! session, and every poll of that session reads the records that resolution identified —
//! never whatever record carries those names at the instant of the poll. So a record the
//! control plane no longer holds withdraws the session: the poll that follows the removal
//! is served from what the session is bound to, and from one withdrawal span later every
//! poll of that chain is refused the modelled `ResourceNotFoundException` (404) naming the
//! level that is gone and the session identifier that referenced it — the same answer the
//! deletion produces when nobody claims the freed name. The record that CLAIMS the name
//! inherits neither the session nor its bytes: it is reachable by its own ids, and by name
//! to a session started after it took that name.
//!
//! Only a cross-service suite can state that. The record is deleted and re-created on the
//! `appconfig` CONTROL plane, and what a session polls is read from the `appconfigdata`
//! DATA plane, so the take-over this pins against is one API's edit changing another API's
//! answer. Both services run here on one engine, exactly as the emulator assembles them.
//!
//! The rows differ along what the rule generalises over: WHICH level of the hierarchy is
//! deleted and re-claimed, the bytes and media type each of the two records serves, and
//! whether the claimant's in-force configuration version string EQUALS the one the session
//! already holds (where a take-over would answer "nothing changed" about a configuration
//! that is gone) or differs from it (where a take-over would serve the stranger's bytes).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::form_encode;
use crate::rds_docdb_neptune_signing_name_routing::authorization;

/// The Region every request here is addressed at, which [`authorization`]'s credential
/// scope names too.
const REGION: &str = "us-east-1";

/// The media type a JSON request body travels with.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The `LocationUri` that selects AppConfig's own hosted configuration store.
const HOSTED: &str = "hosted";

/// How often an answer the clock owes is looked for again, and the ceiling on that wait.
///
/// The withdrawal span belongs to the data plane, so nothing here sleeps a fixed span on
/// its behalf: the wait is on the CONDITION, and the deadline is generous enough that a
/// loaded host cannot decide any outcome.
const LOOK: Duration = Duration::from_millis(25);
const WITHIN: Duration = Duration::from_secs(120);

/// The modelled error a withdrawn poll is refused with, and that error's `@httpError`.
const RESOURCE_NOT_FOUND_EXCEPTION: &str = "ResourceNotFoundException";
const NOT_FOUND_STATUS: u16 = 404;

/// The names the original hierarchy carries — the session is started by NAME, so one of
/// these is the name a deletion frees and the claimant takes over.
const APPLICATION_NAME: &str = "MyApp";
const ENVIRONMENT_NAME: &str = "Prod";
const PROFILE_NAME: &str = "MyProfile";

/// One level of the AppConfig hierarchy: the record the control plane deletes, and whose
/// freed name a new record then claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Application,
    Environment,
    ConfigurationProfile,
}

impl Level {
    /// The modelled `ResourceType` value a refusal reports this level as (a member of the
    /// model's `ResourceType` enum).
    fn resource_type(self) -> &'static str {
        match self {
            Level::Application => "Application",
            Level::Environment => "Environment",
            Level::ConfigurationProfile => "ConfigurationProfile",
        }
    }

    /// The session input member that named this level, which `ReferencedBy` is keyed by.
    fn member(self) -> &'static str {
        match self {
            Level::Application => "ApplicationIdentifier",
            Level::Environment => "EnvironmentIdentifier",
            Level::ConfigurationProfile => "ConfigurationProfileIdentifier",
        }
    }

    /// The name the record at this level carries, which the claimant takes over.
    fn name(self) -> &'static str {
        match self {
            Level::Application => APPLICATION_NAME,
            Level::Environment => ENVIRONMENT_NAME,
            Level::ConfigurationProfile => PROFILE_NAME,
        }
    }
}

/// One deletion, the record that claims the freed name, and what each of the two serves.
struct Row {
    /// The row's name, which every assertion of it reports.
    case: &'static str,
    level: Level,
    /// The configuration the session is bound to when its record is deleted.
    content: &'static [u8],
    content_type: &'static str,
    /// What the record that claims the freed name deploys for itself: different bytes and
    /// a different media type, so an answer taken from the claimant is visible whether it
    /// carries content or not (the media type is reported even by the no-change answer).
    claimant_content: &'static [u8],
    claimant_content_type: &'static str,
    /// How many hosted configuration versions the claimant writes before deploying the
    /// last of them. One leaves its in-force version string equal to the string the
    /// session already holds, where a take-over answers "nothing changed"; more than one
    /// makes it differ, where a take-over serves the claimant's bytes.
    claimant_versions: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "the application is deleted and a new application claims its name, whose \
               first hosted version carries the number the session already holds",
        level: Level::Application,
        content: br#"{"feature":"on"}"#,
        content_type: "application/json",
        claimant_content: br#"{"owner":"the record that claimed the name"}"#,
        claimant_content_type: "application/octet-stream",
        claimant_versions: 1,
    },
    Row {
        case: "the application is deleted and the new application claiming its name has a \
               later version in force",
        level: Level::Application,
        content: b"on",
        content_type: "text/plain",
        claimant_content: b"stranger: true\n",
        claimant_content_type: "application/x-yaml",
        claimant_versions: 2,
    },
    Row {
        case: "the configuration profile is deleted and a new profile claims its name",
        level: Level::ConfigurationProfile,
        content: &[0x00, 0x9f, 0x92, 0x96, 0xff],
        content_type: "application/octet-stream",
        claimant_content: br#"{"claimed":"profile"}"#,
        claimant_content_type: "application/json",
        claimant_versions: 1,
    },
    Row {
        case: "the environment is deleted and a new environment claims its name",
        level: Level::Environment,
        content: b"feature: on\nextra: 2\n",
        content_type: "application/x-yaml",
        claimant_content: b"claimed-environment",
        claimant_content_type: "text/plain",
        claimant_versions: 1,
    },
];

/// The emulator as it is ASSEMBLED, on one engine: the control plane the hierarchy is
/// edited on and the data plane a session polls are two services of the same router.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: each call carries a credential scope so
    // the router can name the target service, without a computed signature.
    router.set_request_authentication(false);
    router
}

/// What one dispatched request answered.
struct Answered {
    status: u16,
    headers: Vec<(String, String)>,
    body: Bytes,
}

impl Answered {
    /// The body as JSON, or `Value::Null` for an empty body.
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&self.body).to_string()))
    }

    /// The body as text, for a failure message.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    /// One top-level string member of a JSON body.
    fn string(&self, member: &str) -> Option<String> {
        self.json()
            .get(member)
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    /// One response header, by its lowercased name.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header == name)
            .map(|(_, value)| value.as_str())
    }

    /// The error code a restJson1 error response carries: that protocol names the error
    /// SHAPE in `x-amzn-errortype`, and a value may arrive namespaced.
    fn error_code(&self) -> String {
        let named = self.header("x-amzn-errortype").unwrap_or_default();
        named.rsplit('#').next().unwrap_or(named).trim().to_string()
    }
}

/// Dispatch one call to the service claiming `service`.
async fn dispatch(
    router: &MultiServiceRouter,
    service: &str,
    method: &str,
    uri: &str,
    content_type: &str,
    body: &[u8],
) -> Answered {
    let host = format!("{service}.{REGION}.amazonaws.com");
    // Both AppConfig APIs sign as `appconfig`, whichever endpoint a client addresses.
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("authorization", authorization("appconfig"))
        .header("content-type", content_type)
        .body(Bytes::from(body.to_vec()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_ascii_lowercase(),
                String::from_utf8_lossy(value.as_bytes()).to_string(),
            )
        })
        .collect();
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        headers,
        body,
    }
}

/// One AppConfig CONTROL-plane call carrying a JSON body.
async fn appconfig(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Answered {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        body.to_string().into_bytes()
    };
    dispatch(router, "appconfig", method, uri, JSON_CONTENT_TYPE, &payload).await
}

/// One minted id out of a 201 answer.
fn minted_id(case: &str, what: &str, answered: &Answered) -> String {
    assert_eq!(
        answered.status,
        201,
        "case {case:?}: {what} must be created, got {} with {}",
        answered.status,
        answered.text()
    );
    answered
        .string("Id")
        .unwrap_or_else(|| panic!("case {case:?}: {what} answered no Id: {}", answered.text()))
}

/// One AppConfig hierarchy as the control plane minted it, by the ids it answered.
#[derive(Debug, Clone)]
struct Hierarchy {
    application: String,
    environment: String,
    profile: String,
}

/// A deployment strategy that paces nothing, so the release is over by the time the call
/// that starts it answers: what this suite is about is the hierarchy, not the rollout.
async fn create_strategy(router: &MultiServiceRouter, case: &str) -> String {
    minted_id(
        case,
        "the deployment strategy",
        &appconfig(
            router,
            "POST",
            "/deploymentstrategies",
            &json!({
                "Name": "reclaimed-name-strategy",
                "DeploymentDurationInMinutes": 0,
                "FinalBakeTimeInMinutes": 0,
                "GrowthFactor": 100.0,
                "GrowthType": "LINEAR",
                "ReplicateTo": "NONE",
            }),
        )
        .await,
    )
}

/// `CreateApplication`, answered by the id it minted.
async fn create_application(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    minted_id(
        case,
        "the application",
        &appconfig(router, "POST", "/applications", &json!({"Name": name})).await,
    )
}

/// `CreateEnvironment` under an application, answered by the id it minted.
async fn create_environment(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    name: &str,
) -> String {
    minted_id(
        case,
        "the environment",
        &appconfig(
            router,
            "POST",
            &format!("/applications/{application}/environments"),
            &json!({"Name": name}),
        )
        .await,
    )
}

/// `CreateConfigurationProfile` on the hosted store, answered by the id it minted.
async fn create_profile(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    name: &str,
) -> String {
    minted_id(
        case,
        "the configuration profile",
        &appconfig(
            router,
            "POST",
            &format!("/applications/{application}/configurationprofiles"),
            &json!({"Name": name, "LocationUri": HOSTED}),
        )
        .await,
    )
}

/// `CreateHostedConfigurationVersion`, answered by the version NUMBER the control plane
/// minted for it — which is what a deployment names and what a poll compares against.
async fn write_version(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    profile: &str,
    content: &[u8],
    content_type: &str,
) -> String {
    let written = dispatch(
        router,
        "appconfig",
        "POST",
        &format!(
            "/applications/{application}/configurationprofiles/{profile}\
             /hostedconfigurationversions"
        ),
        content_type,
        content,
    )
    .await;
    assert_eq!(
        written.status,
        201,
        "case {case:?}: writing a hosted configuration version must answer 201, got {} with {}",
        written.status,
        written.text()
    );
    written
        .header("version-number")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the write answered no Version-Number header, headers {:?}",
                written.headers
            )
        })
        .to_string()
}

/// Deploy `version` of `profile` into the environment, and wait for the control plane to
/// report the release at a state it can no longer leave.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    strategy: &str,
    hierarchy: &Hierarchy,
    profile: &str,
    version: &str,
) {
    let application = &hierarchy.application;
    let environment = &hierarchy.environment;
    let started = appconfig(
        router,
        "POST",
        &format!("/applications/{application}/environments/{environment}/deployments"),
        &json!({
            "DeploymentStrategyId": strategy,
            "ConfigurationProfileId": profile,
            "ConfigurationVersion": version,
        }),
    )
    .await;
    assert_eq!(
        started.status,
        201,
        "case {case:?}: StartDeployment must answer 201, got {} with {}",
        started.status,
        started.text()
    );
    let number = started.json()["DeploymentNumber"]
        .as_i64()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: StartDeployment answered no DeploymentNumber: {}",
                started.text()
            )
        });
    // The wait is on the CONDITION the client waits on — `GetDeployment` reporting the
    // release COMPLETE — so the configuration below is read only once it is in service.
    let deadline = Instant::now() + WITHIN;
    loop {
        let read = appconfig(
            router,
            "GET",
            &format!(
                "/applications/{application}/environments/{environment}/deployments/{number}"
            ),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetDeployment({number}) must answer 200, got {} with {}",
            read.status,
            read.text()
        );
        let state = read.string("State").unwrap_or_default();
        if state == "COMPLETE" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: deployment {number} must reach COMPLETE, it is still {state:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// `StartConfigurationSession` over a triple spelled by NAME, answered by the token it
/// minted.
async fn start_session(
    router: &MultiServiceRouter,
    case: &str,
    what: &str,
    application: &str,
    environment: &str,
    profile: &str,
) -> String {
    let started = dispatch(
        router,
        "appconfigdata",
        "POST",
        "/configurationsessions",
        JSON_CONTENT_TYPE,
        json!({
            "ApplicationIdentifier": application,
            "EnvironmentIdentifier": environment,
            "ConfigurationProfileIdentifier": profile,
        })
        .to_string()
        .as_bytes(),
    )
    .await;
    assert_eq!(
        started.status,
        201,
        "case {case:?}: {what} must answer 201, got {} with {}",
        started.status,
        started.text()
    );
    started
        .string("InitialConfigurationToken")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {what} answered no InitialConfigurationToken: {}",
                started.text()
            )
        })
}

/// One `GetLatestConfiguration` for the token the client holds.
async fn poll(router: &MultiServiceRouter, token: &str) -> Answered {
    dispatch(
        router,
        "appconfigdata",
        "GET",
        &format!("/configuration?configuration_token={}", form_encode(token)),
        JSON_CONTENT_TYPE,
        &[],
    )
    .await
}

/// The successor token a served poll rotated, which the client presents next.
fn next_token(case: &str, what: &str, answered: &Answered) -> String {
    answered
        .header("next-poll-configuration-token")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {what} answered no Next-Poll-Configuration-Token, headers {:?}",
                answered.headers
            )
        })
        .to_string()
}

/// Delete the record at `level`, through AppConfig's own operations and in the order it
/// requires — a container does not cascade the records it owns — and read each removal
/// back, so what follows is asserted against a deletion the control plane performed.
async fn delete_level(
    router: &MultiServiceRouter,
    case: &str,
    hierarchy: &Hierarchy,
    level: Level,
    versions: &[String],
) {
    let application = &hierarchy.application;
    let environment = &hierarchy.environment;
    let profile = &hierarchy.profile;
    let hosted: Vec<String> = versions
        .iter()
        .map(|version| {
            format!(
                "/applications/{application}/configurationprofiles/{profile}\
                 /hostedconfigurationversions/{version}"
            )
        })
        .collect();
    let profile_path = format!("/applications/{application}/configurationprofiles/{profile}");
    let environment_path = format!("/applications/{application}/environments/{environment}");
    let mut paths: Vec<String> = Vec::new();
    match level {
        Level::Environment => paths.push(environment_path),
        Level::ConfigurationProfile => {
            paths.extend(hosted);
            paths.push(profile_path);
        }
        Level::Application => {
            paths.extend(hosted);
            paths.push(profile_path);
            paths.push(environment_path);
            paths.push(format!("/applications/{application}"));
        }
    }
    for path in paths {
        let deleted = appconfig(router, "DELETE", &path, &Value::Null).await;
        assert_eq!(
            deleted.status,
            204,
            "case {case:?}: DELETE {path} must answer 204, got {} with {}",
            deleted.status,
            deleted.text()
        );
        let read_back = appconfig(router, "GET", &path, &Value::Null).await;
        assert_eq!(
            read_back.status,
            NOT_FOUND_STATUS,
            "case {case:?}: GET {path} after its delete must answer {NOT_FOUND_STATUS}, got {} \
             with {}",
            read_back.status,
            read_back.text()
        );
    }
}

/// Create the record that takes the freed name, with a deployed configuration of its own,
/// and answer the hierarchy that addresses it by ID.
async fn claim_the_freed_name(
    router: &MultiServiceRouter,
    case: &str,
    strategy: &str,
    original: &Hierarchy,
    row: &Row,
) -> Hierarchy {
    let claimant = match row.level {
        // A whole second hierarchy, whose application carries the freed name.
        Level::Application => {
            let application = create_application(router, case, APPLICATION_NAME).await;
            let environment = create_environment(router, case, &application, ENVIRONMENT_NAME)
                .await;
            let profile = create_profile(router, case, &application, PROFILE_NAME).await;
            Hierarchy {
                application,
                environment,
                profile,
            }
        }
        // A sibling under the application the original hierarchy still has.
        Level::Environment => Hierarchy {
            environment: create_environment(
                router,
                case,
                &original.application,
                ENVIRONMENT_NAME,
            )
            .await,
            ..original.clone()
        },
        Level::ConfigurationProfile => Hierarchy {
            profile: create_profile(router, case, &original.application, PROFILE_NAME).await,
            ..original.clone()
        },
    };
    // Every version but the last is filler: what the row varies is the version string the
    // claimant has IN FORCE, which is the last one it deploys.
    let mut version = String::new();
    for round in 1..=row.claimant_versions {
        let content = if round == row.claimant_versions {
            row.claimant_content.to_vec()
        } else {
            format!(r#"{{"filler":{round}}}"#).into_bytes()
        };
        version = write_version(
            router,
            case,
            &claimant.application,
            &claimant.profile,
            &content,
            row.claimant_content_type,
        )
        .await;
    }
    deploy(router, case, strategy, &claimant, &claimant.profile, &version).await;
    claimant
}

/// The poll served from what the session is BOUND to: the no-change 200 for a client that
/// already holds that version, carrying the session's own media type and none of the
/// claimant's bytes.
fn assert_served_from_its_binding(case: &str, what: &str, row: &Row, answered: &Answered) {
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: {what} must be served, got {} with {}",
        answered.status,
        answered.text()
    );
    assert!(
        answered.body.is_empty(),
        "case {case:?}: {what} must carry no content for a client that already holds the \
         version it is bound to, got {:?}",
        answered.body.as_ref()
    );
    assert_eq!(
        answered.header("content-type"),
        Some(row.content_type),
        "case {case:?}: {what} must report the session's own media type {:?}, got {:?}",
        row.content_type,
        answered.header("content-type")
    );
}

/// RULE over the wire, across both AppConfig APIs: a session polls the records its own
/// mint resolved, so deleting one of them withdraws the session — served from its binding
/// first, then refused `ResourceNotFoundException` naming that level — however the freed
/// name is re-used, while the record that claims the name is reachable on its own.
#[tokio::test]
async fn a_name_freed_by_a_deletion_never_takes_over_a_session_already_polling() {
    for row in ROWS {
        let case = row.case;
        let router = build_router();
        let strategy = create_strategy(&router, case).await;

        // The hierarchy the session is started over, deployed through the control plane's
        // own operations.
        let application = create_application(&router, case, APPLICATION_NAME).await;
        let environment = create_environment(&router, case, &application, ENVIRONMENT_NAME).await;
        let profile = create_profile(&router, case, &application, PROFILE_NAME).await;
        let original = Hierarchy {
            application,
            environment,
            profile,
        };
        let version = write_version(
            &router,
            case,
            &original.application,
            &original.profile,
            row.content,
            row.content_type,
        )
        .await;
        deploy(
            &router,
            case,
            &strategy,
            &original,
            &original.profile,
            &version,
        )
        .await;

        // A session started by NAME, and its first poll: the bytes the triple has in
        // force, which is what the session is now bound to.
        let token = start_session(
            &router,
            case,
            "StartConfigurationSession over the original hierarchy",
            APPLICATION_NAME,
            ENVIRONMENT_NAME,
            PROFILE_NAME,
        )
        .await;
        let served = poll(&router, &token).await;
        assert_eq!(
            served.status,
            200,
            "case {case:?}: the session's first poll must be served, got {} with {}",
            served.status,
            served.text()
        );
        assert_eq!(
            served.body.as_ref(),
            row.content,
            "case {case:?}: the first poll must serve the deployed configuration {:?}, got {:?}",
            row.content,
            served.body.as_ref()
        );
        assert_eq!(
            served.header("content-type"),
            Some(row.content_type),
            "case {case:?}: the first poll must report the deployed media type {:?}, got {:?}",
            row.content_type,
            served.header("content-type")
        );
        let token = next_token(case, "the session's first poll", &served);

        // The control plane removes the record the session's own resolution identified,
        // and a NEW record takes the name it freed, with a configuration of its own.
        delete_level(&router, case, &original, row.level, &[version]).await;
        let claimant = claim_the_freed_name(&router, case, &strategy, &original, row).await;

        // THE RULE, first half: the poll that follows the removal is served from the
        // resolution the session carries — never from the record that claims the name.
        let served = poll(&router, &token).await;
        assert_served_from_its_binding(case, "the poll after the removal", row, &served);
        let mut token = next_token(case, "the poll after the removal", &served);

        // THE RULE, second half: once the withdrawal the removal owes has fallen due, the
        // poll is refused, naming the level that is gone and the identifier the session
        // referenced it by. The wait is on that refusal arriving, not on a span.
        let deadline = Instant::now() + WITHIN;
        let refused = loop {
            let answered = poll(&router, &token).await;
            if answered.status == NOT_FOUND_STATUS {
                break answered;
            }
            assert_served_from_its_binding(
                case,
                "a poll inside the withdrawal span",
                row,
                &answered,
            );
            token = next_token(case, "a poll inside the withdrawal span", &answered);
            assert!(
                Instant::now() < deadline,
                "case {case:?}: every poll of the chain must end up refused \
                 {RESOURCE_NOT_FOUND_EXCEPTION} once the record it resolved to is gone"
            );
            tokio::time::sleep(LOOK).await;
        };
        assert_eq!(
            refused.error_code(),
            RESOURCE_NOT_FOUND_EXCEPTION,
            "case {case:?}: the withdrawn poll must be refused \
             {RESOURCE_NOT_FOUND_EXCEPTION}, got {} with {}",
            refused.error_code(),
            refused.text()
        );
        let body = refused.json();
        assert_eq!(
            body["ResourceType"].as_str(),
            Some(row.level.resource_type()),
            "case {case:?}: the refusal must report the level that is gone as {:?}, got {body}",
            row.level.resource_type()
        );
        assert_eq!(
            body["Message"].as_str(),
            Some(format!("{} not found", row.level.resource_type()).as_str()),
            "case {case:?}: the refusal must carry that level's whole message, got {body}"
        );
        let referenced_by = body["ReferencedBy"]
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: the refusal carried no ReferencedBy: {body}"));
        let mut keys: Vec<&str> = referenced_by.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![row.level.member()],
            "case {case:?}: ReferencedBy must name only the member that referenced the \
             missing record, got {body}"
        );
        assert_eq!(
            referenced_by
                .get(row.level.member())
                .and_then(Value::as_str),
            Some(row.level.name()),
            "case {case:?}: ReferencedBy[{}] must carry the identifier the session was \
             started with, got {body}",
            row.level.member()
        );
        assert!(
            !refused.body.as_ref().windows(row.claimant_content.len())
                .any(|window| window == row.claimant_content),
            "case {case:?}: nothing of the claimant's configuration may reach the refused \
             poll, got {}",
            refused.text()
        );

        // And the claimant is not shut out: a session started NOW resolves the freed name
        // against the records the control plane holds, so it is served the claimant's own
        // configuration — by that name and by the claimant's own ids alike.
        for (what, triple) in [
            (
                "a session started after the claim, by name",
                (
                    APPLICATION_NAME.to_string(),
                    ENVIRONMENT_NAME.to_string(),
                    PROFILE_NAME.to_string(),
                ),
            ),
            (
                "a session started after the claim, by the claimant's ids",
                (
                    claimant.application.clone(),
                    claimant.environment.clone(),
                    claimant.profile.clone(),
                ),
            ),
        ] {
            let fresh = start_session(&router, case, what, &triple.0, &triple.1, &triple.2).await;
            let served = poll(&router, &fresh).await;
            assert_eq!(
                served.status,
                200,
                "case {case:?}: {what} must be served, got {} with {}",
                served.status,
                served.text()
            );
            assert_eq!(
                served.body.as_ref(),
                row.claimant_content,
                "case {case:?}: {what} must serve the claimant's own configuration {:?}, got {:?}",
                row.claimant_content,
                served.body.as_ref()
            );
            assert_eq!(
                served.header("content-type"),
                Some(row.claimant_content_type),
                "case {case:?}: {what} must report the claimant's media type {:?}, got {:?}",
                row.claimant_content_type,
                served.header("content-type")
            );
        }
    }
}
