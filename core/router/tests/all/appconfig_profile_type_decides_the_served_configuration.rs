// SPDX-License-Identifier: CC0-1.0

//! What a deployed configuration profile SERVES is decided by the profile's `Type`, not by
//! which store holds its bytes.
//!
//! RULE: the configuration bytes AppConfig serves for a deployed configuration version are
//! the configuration profile's own projection of that version's stored bytes, and the
//! projection is the PROFILE's `Type`: a freeform profile holds the configuration itself and
//! its bytes are served unchanged, while a profile whose `Type` is
//! `AWS.AppConfig.FeatureFlags` holds an AUTHORING document and what is served is the flag
//! document resolved from it — the `values` half keyed by flag key at the top level, with the
//! `flags` definitions and the authoring schema `version` absent and a flag that is off
//! carrying nothing but its `enabled`. The `LocationUri` says only WHERE those bytes are read
//! from — `hosted` for AppConfig's own configuration store, `ssm-parameter://<parameter
//! name>` or a parameter ARN for a Systems Manager Parameter Store parameter,
//! `s3://<bucket>/<objectKey>` for an Amazon S3 object (`smithy_query(query="doc",
//! shape="CreateConfigurationProfileRequest", member="LocationUri")`) — so two profiles of
//! different `Type` at the SAME source are served differently, and one profile is served the
//! same wherever its bytes live. Every reader of a deployed configuration answers from that
//! one projection: the data plane's `GetLatestConfiguration`, the control plane's own
//! `GetConfiguration`, and the validators that judge a version before it is deployed.
//!
//! Only a cross-service suite can state that end to end: Parameter Store owns the parameter
//! and Amazon S3 the object, AppConfig's control plane owns the profile and the deployment,
//! and what a running application receives is read where that application reads it — out of
//! the AppConfig DATA plane, through a configuration session.
//!
//! The rows differ along what the rule generalises over: which store holds the bytes and how
//! the location addresses it (the hosted store, a parameter by URI, the same parameter form
//! by ARN, an S3 object version), the authoring document (how many flags it declares, which
//! are on, which attribute values they carry, whether an entry names `enabled` at all and
//! whether the document has a `values` half), and the profile `Type` at that one source.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_appconfig_amazonappconfig::state::{
    FEATURE_FLAGS_PROFILE_TYPE, FREEFORM_PROFILE_TYPE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::form_encode;

/// The Region every call below is signed for, which is where each source is written and each
/// session is polled.
const REGION: &str = "us-east-1";

/// The `LocationUri` that selects AppConfig's own hosted configuration store.
const HOSTED: &str = "hosted";

/// The `LocationUri` prefix that selects a Parameter Store parameter by name.
const PARAMETER_URI_PREFIX: &str = "ssm-parameter://";

/// The media type a JSON body travels with.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The media type Amazon S3's own REST requests travel with.
const XML_CONTENT_TYPE: &str = "application/xml";

/// The namespace Amazon S3's own request documents carry.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The `DeploymentState` values a deployment can no longer leave
/// (`smithy_query(query="shape", shape="DeploymentState")`).
const TERMINAL_STATES: &[&str] = &["COMPLETE", "ROLLED_BACK", "REVERTED"];

/// How often work the clock owes — a deployment settling, a rollout reaching this session —
/// is looked for again, and how long the looking goes on.
///
/// Those spans belong to the services that own them, so nothing here sleeps on their behalf:
/// every wait is on the CONDITION, and each deadline is a ceiling on the WAIT and nothing
/// else, generous enough that a loaded host cannot decide any outcome. No assertion here is
/// about how long anything took.
const LOOK: Duration = Duration::from_millis(50);
/// See [`LOOK`].
const SETTLED_BY: Duration = Duration::from_secs(120);
/// See [`LOOK`].
const OBSERVED_BY: Duration = Duration::from_secs(60);

/// Where a row's configuration bytes live, and how its `LocationUri` addresses them.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// AppConfig's own hosted configuration store, the control row: the one store whose
    /// projection already held before this suite.
    Hosted,
    /// A Parameter Store parameter, addressed as `ssm-parameter://<parameter name>`.
    ParameterByUri { name: &'static str },
    /// A Parameter Store parameter addressed by its ARN — the other form the member
    /// documents.
    ParameterByArn { name: &'static str },
    /// One version of an Amazon S3 object, addressed as `s3://<bucket>/<objectKey>`.
    S3Object {
        bucket: &'static str,
        key: &'static str,
    },
}

/// One row: the store the two profiles point at, the authoring document that store holds, and
/// the flag document a feature-flags profile owes for it.
#[derive(Debug)]
struct Row {
    /// The row's name, which every assertion of it reports.
    case: &'static str,
    source: Source,
    /// The document written at the source, which is what a FREEFORM profile is served.
    authoring: &'static str,
    /// What a FEATURE-FLAGS profile at that same source is served: the resolved flag
    /// document, as JSON.
    resolved: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a parameter addressed by URI, one flag on with an attribute value and one off",
        source: Source::ParameterByUri {
            name: "/projection/by-uri",
        },
        authoring: r#"{"version":"1","flags":{"alpha":{"name":"alpha","attributes":{"limit":{"constraints":{"type":"number"}}}},"beta":{"name":"beta","attributes":{"weight":{"constraints":{"type":"number"}}}}},"values":{"alpha":{"enabled":true,"limit":7},"beta":{"enabled":false,"weight":3}}}"#,
        resolved: r#"{"alpha":{"enabled":true,"limit":7},"beta":{"enabled":false}}"#,
    },
    Row {
        case: "the same parameter form addressed by ARN, three flags and an entry naming no \
               enabled",
        source: Source::ParameterByArn {
            name: "/projection/by-arn",
        },
        authoring: r#"{"version":"1","flags":{"one":{"name":"one","attributes":{"mode":{"constraints":{"type":"string"}}}},"two":{"name":"two"},"three":{"name":"three"}},"values":{"one":{"enabled":true,"mode":"shadow"},"two":{},"three":{"enabled":true}}}"#,
        resolved: r#"{"one":{"enabled":true,"mode":"shadow"},"two":{"enabled":false},"three":{"enabled":true}}"#,
    },
    Row {
        case: "an S3 object version, a document with no values half",
        source: Source::S3Object {
            bucket: "appconfig-projection-objects",
            key: "flags/solo.json",
        },
        authoring: r#"{"version":"1","flags":{"solo":{"name":"solo"}}}"#,
        resolved: "{}",
    },
    Row {
        case: "the hosted configuration store, every attribute value type on a flag that is on",
        source: Source::Hosted,
        authoring: r#"{"version":"1","flags":{"mixed":{"name":"mixed","attributes":{"note":{"constraints":{"type":"string"}},"count":{"constraints":{"type":"number"}},"loud":{"constraints":{"type":"boolean"}},"regions":{"constraints":{"type":"array"}}}}},"values":{"mixed":{"enabled":true,"note":"hello","count":0,"loud":false,"regions":["us-east-1","eu-west-1"]}}}"#,
        resolved: r#"{"mixed":{"enabled":true,"note":"hello","count":0,"loud":false,"regions":["us-east-1","eu-west-1"]}}"#,
    },
];

/// The emulator as it is ASSEMBLED, on one engine: the parameter and the object a profile
/// points at are records of this emulator's own Systems Manager and Amazon S3, and the
/// configuration a client polls is the one AppConfig's data plane resolves against them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The suite exercises the services, not SigV4: each call carries a credential scope so
    // the router can name the target service, without a computed signature.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` and [`REGION`],
/// which is what routes the request and what each handler reads its Region from. The
/// signature is never checked: this router runs with request authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// What one dispatched request answered.
struct Answered {
    status: u16,
    headers: ::http::HeaderMap,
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

    /// One response header, as text.
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
    }
}

/// One call to make: the endpoint host it is addressed at, the credential scope that routes it
/// to the service claiming it, and how that service's protocol carries it.
struct Call<'a> {
    service: &'a str,
    signing_name: &'a str,
    method: &'a str,
    uri: &'a str,
    content_type: &'a str,
    /// The `X-Amz-Target` an RPC protocol names its operation in; `None` for a REST protocol,
    /// which names it by method and path.
    target: Option<&'a str>,
}

/// Dispatch one call with `body` as its request body.
async fn dispatch(router: &MultiServiceRouter, call: &Call<'_>, body: &[u8]) -> Answered {
    let host = format!("{}.{REGION}.amazonaws.com", call.service);
    let mut request = ::http::Request::builder()
        .method(call.method)
        .uri(format!("https://{host}{}", call.uri))
        .header("host", host.clone())
        .header("authorization", authorization(call.signing_name))
        .header("content-type", call.content_type);
    if let Some(target) = call.target {
        request = request.header("x-amz-target", target);
    }
    let request = request
        .body(Bytes::from(body.to_vec()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answered {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// One AppConfig CONTROL-plane call carrying a JSON body.
async fn appconfig(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &Value,
) -> Answered {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        body.to_string().into_bytes()
    };
    appconfig_payload(router, method, uri, JSON_CONTENT_TYPE, &payload).await
}

/// One AppConfig CONTROL-plane call whose body is the configuration's own bytes, of its own
/// media type — the form `CreateHostedConfigurationVersion` binds its `@httpPayload` content
/// and its `@required` `Content-Type` header in.
async fn appconfig_payload(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    content_type: &str,
    body: &[u8],
) -> Answered {
    dispatch(
        router,
        &Call {
            service: "appconfig",
            signing_name: "appconfig",
            method,
            uri,
            content_type,
            target: None,
        },
        body,
    )
    .await
}

/// One AppConfig DATA-plane call, as a polling client makes one. Both of AppConfig's APIs sign
/// as `appconfig`, whichever endpoint a client addresses.
async fn appconfigdata(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &Value,
) -> Answered {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        body.to_string().into_bytes()
    };
    dispatch(
        router,
        &Call {
            service: "appconfigdata",
            signing_name: "appconfig",
            method,
            uri,
            content_type: JSON_CONTENT_TYPE,
            target: None,
        },
        &payload,
    )
    .await
}

/// One Systems Manager `awsJson1_1` RPC (service shape `AmazonSSM`).
async fn ssm(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answered {
    let target = format!("AmazonSSM.{operation}");
    dispatch(
        router,
        &Call {
            service: "ssm",
            signing_name: "ssm",
            method: "POST",
            uri: "/",
            content_type: "application/x-amz-json-1.1",
            target: Some(&target),
        },
        body.to_string().as_bytes(),
    )
    .await
}

/// One call to Amazon S3's own REST wire, path-addressed.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    content_type: &str,
    body: &[u8],
) -> Answered {
    dispatch(
        router,
        &Call {
            service: "s3",
            signing_name: "s3",
            method,
            uri,
            content_type,
            target: None,
        },
        body,
    )
    .await
}

/// Write one version of a parameter through Parameter Store's own wire, and answer the version
/// number it minted.
async fn put_parameter(router: &MultiServiceRouter, case: &str, name: &str, value: &str) -> String {
    let answered = ssm(
        router,
        "PutParameter",
        &json!({"Name": name, "Type": "String", "Value": value, "Overwrite": false}),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: PutParameter({name:?}) must succeed, got {} with {}",
        answered.status,
        answered.text()
    );
    let version = answered.json()["Version"].as_i64().unwrap_or_else(|| {
        panic!(
            "case {case:?}: PutParameter({name:?}) answered no Version: {}",
            answered.text()
        )
    });
    version.to_string()
}

/// Create `bucket` with versioning on, so each write of one key is a version of that object
/// with an id of its own, and answer the `VersionId` of one write of `key`.
async fn put_object_version(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    key: &str,
    body: &str,
) -> String {
    // "If you don't specify a Region, the bucket is created in the US East (N. Virginia)
    // Region (us-east-1) by default", which is the Region every call here is signed for.
    let created = s3(router, "PUT", &format!("/{bucket}"), XML_CONTENT_TYPE, &[]).await;
    assert_eq!(
        created.status,
        200,
        "case {case:?}: CreateBucket({bucket:?}) must succeed, got {} with {}",
        created.status,
        created.text()
    );
    let versioned = s3(
        router,
        "PUT",
        &format!("/{bucket}?versioning"),
        XML_CONTENT_TYPE,
        format!(
            "<VersioningConfiguration xmlns=\"{S3_XMLNS}\"><Status>Enabled</Status>\
             </VersioningConfiguration>"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(
        versioned.status,
        200,
        "case {case:?}: PutBucketVersioning({bucket:?}) must succeed, got {} with {}",
        versioned.status,
        versioned.text()
    );
    let written = s3(
        router,
        "PUT",
        &format!("/{bucket}/{key}"),
        JSON_CONTENT_TYPE,
        body.as_bytes(),
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "case {case:?}: PutObject({bucket:?}/{key:?}) must succeed, got {} with {}",
        written.status,
        written.text()
    );
    written.header("x-amz-version-id").unwrap_or_else(|| {
        panic!("case {case:?}: PutObject({bucket:?}/{key:?}) reported no x-amz-version-id")
    })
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

/// A deployment strategy that reaches every target in one step and bakes for no time.
async fn given_strategy(router: &MultiServiceRouter, name: &str) -> String {
    let created = appconfig(
        router,
        "POST",
        "/deploymentstrategies",
        &json!({
            "Name": name,
            "DeploymentDurationInMinutes": 0,
            "FinalBakeTimeInMinutes": 0,
            "GrowthFactor": 100,
            "GrowthType": "LINEAR",
            "ReplicateTo": "NONE",
        }),
    )
    .await;
    minted_id(name, "the deployment strategy", &created)
}

/// The ARN of the role AppConfig reads an external source through. A `RetrievalRoleArn` is
/// "required for all other sources that store your configuration"
/// (`smithy_query(query="doc", shape="CreateConfigurationProfileRequest",
/// member="RetrievalRoleArn")`), so every non-hosted profile below carries one.
fn retrieval_role_arn(suffix: &str) -> String {
    ::engine::emulator_arn("iam", "", &format!("role/appconfig-projection-{suffix}"))
}

/// The `LocationUri` a profile at `source` is created with.
fn location_uri(source: &Source) -> String {
    match source {
        Source::Hosted => HOSTED.to_string(),
        Source::ParameterByUri { name } => format!("{PARAMETER_URI_PREFIX}{name}"),
        // `arn:aws:ssm:<region>:<account>:parameter/<name>`, the ARN Parameter Store reports
        // for the parameter — a hierarchical name keeps its whole path after `parameter/`.
        Source::ParameterByArn { name } => ::engine::emulator_arn(
            "ssm",
            REGION,
            &format!("parameter/{}", name.strip_prefix('/').unwrap_or(name)),
        ),
        Source::S3Object { bucket, key } => format!("s3://{bucket}/{key}"),
    }
}

/// Write the row's document where that store's own clients write it, and answer the version of
/// the SOURCE a deployment of it names. The hosted store's versions are AppConfig's own, so
/// they are written per profile once that profile exists.
async fn seed_source(router: &MultiServiceRouter, row: &Row) -> Option<String> {
    match &row.source {
        Source::Hosted => None,
        Source::ParameterByUri { name } | Source::ParameterByArn { name } => {
            Some(put_parameter(router, row.case, name, row.authoring).await)
        }
        Source::S3Object { bucket, key } => {
            Some(put_object_version(router, row.case, bucket, key, row.authoring).await)
        }
    }
}

/// One profile's place in the control plane: what a deployment is started against, and what a
/// session polls.
struct Hierarchy {
    application: String,
    environment: String,
    profile: String,
    strategy: String,
}

/// Read one deployment until it reaches a state it can no longer leave, and answer the state it
/// settled in. The wait is on the CONDITION.
async fn settled_state(
    router: &MultiServiceRouter,
    case: &str,
    hierarchy: &Hierarchy,
    number: i64,
) -> String {
    let deadline = Instant::now() + SETTLED_BY;
    let (application, environment) = (&hierarchy.application, &hierarchy.environment);
    loop {
        let read = appconfig(
            router,
            "GET",
            &format!("/applications/{application}/environments/{environment}/deployments/{number}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetDeployment({number}) must succeed, got {} with {}",
            read.status,
            read.text()
        );
        let state = read.json()["State"].as_str().unwrap_or_default().to_string();
        if TERMINAL_STATES.contains(&state.as_str()) {
            return state;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: deployment {number} never reached a terminal state, it is still \
             {state:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// `StartDeployment` of `version` of the hierarchy's profile.
async fn start_deployment(
    router: &MultiServiceRouter,
    hierarchy: &Hierarchy,
    version: &str,
) -> Answered {
    let (application, environment) = (&hierarchy.application, &hierarchy.environment);
    appconfig(
        router,
        "POST",
        &format!("/applications/{application}/environments/{environment}/deployments"),
        &json!({
            "DeploymentStrategyId": hierarchy.strategy,
            "ConfigurationProfileId": hierarchy.profile,
            "ConfigurationVersion": version,
        }),
    )
    .await
}

/// Deploy `version` of the hierarchy's profile and wait for the deployment to complete.
async fn deploy(
    router: &MultiServiceRouter,
    case: &str,
    hierarchy: &Hierarchy,
    version: &str,
    number: i64,
) {
    let started = start_deployment(router, hierarchy, version).await;
    assert_eq!(
        started.status,
        201,
        "case {case:?}: StartDeployment({version:?}) must be accepted, got {} with {}",
        started.status,
        started.text()
    );
    let state = settled_state(router, case, hierarchy, number).await;
    assert_eq!(
        state, "COMPLETE",
        "case {case:?}: the deployment of version {version:?} must complete, got {state:?}"
    );
}

/// What AppConfig's DATA plane serves one fresh client right now: a session of its own, then
/// the configuration that session is handed.
async fn served(router: &MultiServiceRouter, case: &str, hierarchy: &Hierarchy) -> Answered {
    let session = appconfigdata(
        router,
        "POST",
        "/configurationsessions",
        &json!({
            "ApplicationIdentifier": hierarchy.application,
            "EnvironmentIdentifier": hierarchy.environment,
            "ConfigurationProfileIdentifier": hierarchy.profile,
        }),
    )
    .await;
    assert_eq!(
        session.status,
        201,
        "case {case:?}: StartConfigurationSession must succeed, got {} with {}",
        session.status,
        session.text()
    );
    let token = session
        .string("InitialConfigurationToken")
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: StartConfigurationSession answered no token: {}",
                session.text()
            )
        });
    appconfigdata(
        router,
        "GET",
        &format!("/configuration?configuration_token={}", form_encode(&token)),
        &Value::Null,
    )
    .await
}

/// What the CONTROL plane's own reader of a deployed configuration answers
/// (`smithy_query(query="operation", operation="GetConfiguration")`: `ClientId` is bound to
/// the `client_id` query parameter).
async fn get_configuration(router: &MultiServiceRouter, hierarchy: &Hierarchy) -> Answered {
    let (application, environment, profile) = (
        &hierarchy.application,
        &hierarchy.environment,
        &hierarchy.profile,
    );
    appconfig(
        router,
        "GET",
        &format!(
            "/applications/{application}/environments/{environment}/configurations/{profile}\
             ?client_id=projection-client"
        ),
        &Value::Null,
    )
    .await
}

/// What the data plane's poll serves once the deployment's rollout has reached a fresh client:
/// polled again through a NEW session until the bytes are `expected` or the deadline passes,
/// then the last read, which is what the caller asserts on. A rollout reaching a client is the
/// CLOCK's work, so the wait is on the CONDITION.
async fn polled_until(
    router: &MultiServiceRouter,
    case: &str,
    hierarchy: &Hierarchy,
    expected: &[u8],
) -> Answered {
    let deadline = Instant::now() + OBSERVED_BY;
    loop {
        let answered = served(router, case, hierarchy).await;
        if answered.body.as_ref() == expected || Instant::now() >= deadline {
            return answered;
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// [`polled_until`] for the control plane's own reader.
async fn read_until(
    router: &MultiServiceRouter,
    hierarchy: &Hierarchy,
    expected: &[u8],
) -> Answered {
    let deadline = Instant::now() + OBSERVED_BY;
    loop {
        let answered = get_configuration(router, hierarchy).await;
        if answered.body.as_ref() == expected || Instant::now() >= deadline {
            return answered;
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// `authoring` as a JSON document, for a comparison that is about the document rather than
/// about its spelling.
fn document(case: &str, label: &str, bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: {label} must be a JSON document, got {:?} ({error})",
            String::from_utf8_lossy(bytes)
        )
    })
}

/// RULE: the bytes a reader of a deployed configuration serves are the profile's own
/// projection of the version's stored bytes — the resolved flag document for a feature-flags
/// profile and the stored bytes unchanged for a freeform one — whichever store those bytes
/// live in, for the data plane's poll and for the control plane's own reader alike.
#[tokio::test]
async fn a_profiles_type_decides_the_served_bytes_in_every_store() {
    let router = build_router();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let suffix = format!("proj{index}");
        let source_version = seed_source(&router, row).await;

        let application = minted_id(
            case,
            "the application",
            &appconfig(
                &router,
                "POST",
                "/applications",
                &json!({"Name": format!("projection-app-{suffix}")}),
            )
            .await,
        );
        let environment = minted_id(
            case,
            "the environment",
            &appconfig(
                &router,
                "POST",
                &format!("/applications/{application}/environments"),
                &json!({"Name": format!("projection-env-{suffix}")}),
            )
            .await,
        );
        let strategy = given_strategy(&router, &format!("projection-fast-{suffix}")).await;

        // The same source, read by two profiles that differ only in their `Type`: what each is
        // served is the projection its own Type owes.
        for (number, (kind, profile_type, expected)) in [
            (
                "feature flags",
                FEATURE_FLAGS_PROFILE_TYPE,
                row.resolved.as_bytes(),
            ),
            ("freeform", FREEFORM_PROFILE_TYPE, row.authoring.as_bytes()),
        ]
        .into_iter()
        .enumerate()
        {
            let number = i64::try_from(number + 1).expect("two profiles per row");
            let case = format!("{case} / a {kind} profile");
            let case = case.as_str();
            let mut request = json!({
                "Name": format!("projection-{kind}-{suffix}").replace(' ', "-"),
                "LocationUri": location_uri(&row.source),
                "Type": profile_type,
            });
            if source_version.is_some() {
                request["RetrievalRoleArn"] = json!(retrieval_role_arn(&suffix));
            }
            let profile = minted_id(
                case,
                "the configuration profile",
                &appconfig(
                    &router,
                    "POST",
                    &format!("/applications/{application}/configurationprofiles"),
                    &request,
                )
                .await,
            );

            // A hosted profile's versions are AppConfig's own, written through the hosted
            // store's own operation; every other row's bytes are already at their source.
            let version = match &source_version {
                Some(version) => version.clone(),
                None => {
                    let written = appconfig_payload(
                        &router,
                        "POST",
                        &format!(
                            "/applications/{application}/configurationprofiles/{profile}\
                             /hostedconfigurationversions"
                        ),
                        JSON_CONTENT_TYPE,
                        row.authoring.as_bytes(),
                    )
                    .await;
                    assert_eq!(
                        written.status,
                        201,
                        "case {case:?}: writing the hosted version must succeed, got {} with {}",
                        written.status,
                        written.text()
                    );
                    written
                        .header("version-number")
                        .unwrap_or_else(|| panic!("case {case:?}: no Version-Number header"))
                }
            };

            let hierarchy = Hierarchy {
                application: application.clone(),
                environment: environment.clone(),
                profile,
                strategy: strategy.clone(),
            };
            deploy(&router, case, &hierarchy, &version, number).await;

            // The DATA plane's poll, where a running application reads its configuration.
            let polled = polled_until(&router, case, &hierarchy, expected).await;
            assert_eq!(
                polled.status,
                200,
                "case {case:?}: GetLatestConfiguration must serve the deployed configuration, \
                 got {} with {}",
                polled.status,
                polled.text()
            );
            assert_eq!(
                document(case, "the polled configuration", &polled.body),
                document(case, "the expected configuration", expected),
                "case {case:?}: expected {:?}, got {:?}",
                String::from_utf8_lossy(expected),
                polled.text()
            );

            // And the CONTROL plane's own reader of the same deployed configuration, which
            // cannot disagree with it.
            let read = read_until(&router, &hierarchy, expected).await;
            assert_eq!(
                read.status,
                200,
                "case {case:?}: GetConfiguration must serve the deployed configuration, got {} \
                 with {}",
                read.status,
                read.text()
            );
            assert_eq!(
                document(case, "the read configuration", &read.body),
                document(case, "the expected configuration", expected),
                "case {case:?}: GetConfiguration expected {:?}, got {:?}",
                String::from_utf8_lossy(expected),
                read.text()
            );

            // A freeform profile's bytes are served BYTE for byte, which is more than the
            // documents being equal.
            if profile_type == FREEFORM_PROFILE_TYPE {
                assert_eq!(
                    polled.body.as_ref(),
                    expected,
                    "case {case:?}: a freeform profile serves its stored bytes unchanged, got \
                     {:?}",
                    polled.text()
                );
            }
        }
    }
}

/// The authoring document the validation rows hold at their shared parameter.
const VALIDATED_AUTHORING: &str = r#"{"version":"1","flags":{"alpha":{"name":"alpha","attributes":{"limit":{"constraints":{"type":"number"}}}}},"values":{"alpha":{"enabled":true,"limit":7}}}"#;

/// The schema both validated profiles carry, as the `Content` of a `JSON_SCHEMA` validator: "a
/// JSON Schema document" (`smithy_query(query="doc", shape="Validator", member="Content")`).
///
/// It admits the RESOLVED flag document of [`VALIDATED_AUTHORING`] — one top-level `alpha`
/// entry and nothing else — and so refuses the authoring document itself, whose top level is
/// the `version`/`flags`/`values` envelope.
const RESOLVED_DOCUMENT_SCHEMA: &str = r#"{
  "type": "object",
  "required": ["alpha"],
  "additionalProperties": false,
  "properties": {
    "alpha": {
      "type": "object",
      "required": ["enabled"],
      "properties": {"enabled": {"type": "boolean"}, "limit": {"type": "integer"}}
    }
  }
}"#;

/// RULE (the same one, for the reader that JUDGES a version): the document a configuration
/// profile's validators are run against is the content a consumer of that profile would be
/// served, so it is the profile's own projection of the version's bytes — the resolved flag
/// document for a feature-flags profile, the stored bytes for a freeform one — whichever store
/// holds them. So of two profiles at one parameter carrying one schema that admits only the
/// resolved document, `ValidateConfiguration` answers its modelled 204 for the feature-flags
/// profile and `BadRequestException` / HTTP 400 for the freeform one
/// (`smithy_query(query="operation", operation="ValidateConfiguration")`), and
/// `StartDeployment` of that version is accepted for the one and refused for the other.
#[tokio::test]
async fn a_validator_judges_the_bytes_the_profiles_type_would_serve() {
    let router = build_router();
    let parameter = "/projection/validated";
    put_parameter(&router, "validated", parameter, VALIDATED_AUTHORING).await;
    let application = minted_id(
        "validated",
        "the application",
        &appconfig(
            &router,
            "POST",
            "/applications",
            &json!({"Name": "projection-validated-app"}),
        )
        .await,
    );
    let environment = minted_id(
        "validated",
        "the environment",
        &appconfig(
            &router,
            "POST",
            &format!("/applications/{application}/environments"),
            &json!({"Name": "projection-validated-env"}),
        )
        .await,
    );
    let strategy = given_strategy(&router, "projection-validated-fast").await;

    for (kind, profile_type, admitted) in [
        ("feature flags", FEATURE_FLAGS_PROFILE_TYPE, true),
        ("freeform", FREEFORM_PROFILE_TYPE, false),
    ] {
        let case = format!("a {kind} profile at a parameter, judged by one schema");
        let case = case.as_str();
        let profile = minted_id(
            case,
            "the configuration profile",
            &appconfig(
                &router,
                "POST",
                &format!("/applications/{application}/configurationprofiles"),
                &json!({
                    "Name": format!("projection-validated-{kind}").replace(' ', "-"),
                    "LocationUri": format!("{PARAMETER_URI_PREFIX}{parameter}"),
                    "Type": profile_type,
                    "RetrievalRoleArn": retrieval_role_arn("validated"),
                    "Validators": [{"Type": "JSON_SCHEMA", "Content": RESOLVED_DOCUMENT_SCHEMA}],
                }),
            )
            .await,
        );

        let validated = appconfig(
            &router,
            "POST",
            &format!(
                "/applications/{application}/configurationprofiles/{profile}\
                 /validators?configuration_version=1"
            ),
            &Value::Null,
        )
        .await;
        let hierarchy = Hierarchy {
            application: application.clone(),
            environment: environment.clone(),
            profile: profile.clone(),
            strategy: strategy.clone(),
        };
        let deployed = start_deployment(&router, &hierarchy, "1").await;
        if admitted {
            assert_eq!(
                validated.status,
                204,
                "case {case:?}: the resolved flag document satisfies the schema, so \
                 ValidateConfiguration must answer 204, got {} with {}",
                validated.status,
                validated.text()
            );
            assert_eq!(
                deployed.status,
                201,
                "case {case:?}: the candidate the deployment would put in service is that same \
                 resolved document, so StartDeployment must be accepted, got {} with {}",
                deployed.status,
                deployed.text()
            );
            // The deployment that was accepted is allowed to finish, so the next profile's
            // deployment is not refused by an environment that is still busy.
            let state = settled_state(&router, case, &hierarchy, 1).await;
            assert_eq!(
                state, "COMPLETE",
                "case {case:?}: the accepted deployment must complete, got {state:?}"
            );
        } else {
            assert_eq!(
                validated.status,
                400,
                "case {case:?}: the stored authoring document fails the schema, so \
                 ValidateConfiguration must be refused with 400, got {} with {}",
                validated.status,
                validated.text()
            );
            assert_eq!(
                deployed.status,
                400,
                "case {case:?}: the candidate is that same authoring document, so StartDeployment \
                 must be refused with 400, got {} with {}",
                deployed.status,
                deployed.text()
            );
        }
    }
}
