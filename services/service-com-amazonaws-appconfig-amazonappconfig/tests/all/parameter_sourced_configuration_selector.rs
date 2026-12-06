// SPDX-License-Identifier: CC0-1.0

//! A configuration profile whose configuration lives at a Parameter Store parameter, read
//! through both readers of a deployed configuration — this service's own `GetConfiguration`
//! and the AppConfigData session poll.
//!
//! RULE: a deployment of a profile whose `LocationUri` is not the hosted store records a
//! SELECTOR of a version of that source, and a Parameter Store selector is "either the
//! version number or the label used to retrieve the parameter value" (`Parameter$Selector`
//! of the Systems Manager model) — a label being movable, because "you can move a label from
//! one version of a parameter to another" (`LabelParameterVersion`). So a reader of the
//! deployed configuration serves the content the source holds for the version that selector
//! resolves to AT THE INSTANT OF THE READ, and the version it reports — and compares to
//! decide that the caller already holds the configuration in force — is the version of the
//! source that answered, never the selector: a selector that has been moved names different
//! content at different instants, while a version of a source is immutable once written.
//!
//! The parameter is a record of Systems Manager's own store, so it is written and labelled
//! through that service's own wire, with Parameter Store itself asked what the selector
//! resolves to; AppConfig and its data plane are mounted beside it on one engine, the way the
//! assembled emulator mounts them.
//!
//! The rows differ along what the rule generalises over: which kind of selector the
//! deployment names (a version number, which pins, and a label, which follows the version it
//! is moved to), the shape of the parameter's name (top level and hierarchical), the
//! parameter's `Type` (`String` and `StringList`), and the bytes of each version.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::appconfig_workflow::{
    create_application, create_environment, create_profile_from, deployment_in_state,
    instant_deployment_strategy, json_call, send, Answer, RETRIEVAL_ROLE,
    TERMINAL_DEPLOYMENT_STATES,
};

/// The Region every call below is signed for, which is where the parameter lives too: a
/// source is resolved through the endpoint the reading request was signed for.
const REGION: &str = "us-east-1";

/// The media type a Parameter Store parameter's value is described by: a parameter's value is
/// text whatever its `ParameterType` is.
const TEXT_CONTENT_TYPE: &str = "text/plain";

/// The media type AppConfig's own JSON requests travel with.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The media type Systems Manager's `awsJson1_1` wire carries.
const SSM_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// What a row's deployment names as its `ConfigurationVersion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selector {
    /// The version NUMBER of the parameter's first version, which names that one version for
    /// as long as the store holds it.
    Version,
    /// A label, attached to the first version and MOVED to the second one later.
    Label(&'static str),
}

/// One row: the parameter a profile points at, which selector its deployment names, and the
/// two versions of the parameter the row writes.
struct Row {
    /// The row's name, which every assertion of it reports.
    case: &'static str,
    /// The name Parameter Store holds the parameter under.
    parameter_name: &'static str,
    /// A `ParameterType` value (`smithy_query(query="shape", shape="ParameterType")` of the
    /// Systems Manager model).
    parameter_type: &'static str,
    selector: Selector,
    /// The value of version 1, the one in service when the deployment is started.
    first: &'static str,
    /// The value of version 2, written while version 1 is in service.
    second: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a label on a top-level String parameter",
        parameter_name: "fleet-tier",
        parameter_type: "String",
        selector: Selector::Label("prod"),
        first: "tier-one",
        second: "tier-two",
    },
    Row {
        case: "a label on a hierarchical StringList parameter",
        parameter_name: "/fleet/eu/endpoints",
        parameter_type: "StringList",
        selector: Selector::Label("live"),
        first: "alpha,beta",
        second: "alpha,beta,gamma",
    },
    Row {
        case: "a version number, which pins the deployment to that version",
        parameter_name: "/fleet/eu/limits",
        parameter_type: "String",
        selector: Selector::Version,
        first: r#"{"limit":5,"mode":"canary"}"#,
        second: r#"{"limit":9,"mode":"wide"}"#,
    },
];

/// AppConfig, Parameter Store and AppConfig's own DATA plane on ONE engine, the way the
/// assembled emulator mounts them: the parameter a profile points at is a record of this
/// emulator's own Systems Manager, and what a running application receives is read where that
/// application reads it.
fn router_with_parameter_store() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = crate::appconfig_workflow::router_on(&engine);
    router.register_service(
        service_com_amazonaws_ssm_amazonssm::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_appconfigdata_appconfigdata::EmulatedService::new(engine),
    );
    router
}

/// One Systems Manager `awsJson1_1` RPC (service shape `AmazonSSM`). The router picks the
/// service by the credential scope, so this call carries `ssm`'s rather than AppConfig's.
async fn ssm(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answer {
    let host = format!("ssm.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host.clone())
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/ssm/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        )
        .header("content-type", SSM_CONTENT_TYPE)
        .header("x-amz-target", format!("AmazonSSM.{operation}"))
        .body(bytes::Bytes::from(body.to_string().into_bytes()))
        .expect("the test request must build");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        headers: parts.headers,
        body,
    }
}

/// Write one version of a parameter through Parameter Store's own wire, answering the version
/// number it minted.
async fn put_parameter(
    router: &MultiServiceRouter,
    case: &str,
    row: &Row,
    value: &str,
    overwrite: bool,
) -> i64 {
    let answered = ssm(
        router,
        "PutParameter",
        &json!({
            "Name": row.parameter_name,
            "Type": row.parameter_type,
            "Value": value,
            "Overwrite": overwrite,
        }),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: PutParameter({:?}) must succeed, got {} / {}",
        row.parameter_name,
        answered.status,
        String::from_utf8_lossy(&answered.body)
    );
    answered.json()["Version"].as_i64().unwrap_or_else(|| {
        panic!(
            "case {case:?}: PutParameter({:?}) answered no Version: {}",
            row.parameter_name,
            String::from_utf8_lossy(&answered.body)
        )
    })
}

/// Point `label` at the version `version` numbers, as a caller moves a label.
async fn label_version(
    router: &MultiServiceRouter,
    case: &str,
    row: &Row,
    label: &str,
    version: i64,
) {
    let answered = ssm(
        router,
        "LabelParameterVersion",
        &json!({
            "Name": row.parameter_name,
            "ParameterVersion": version,
            "Labels": [label],
        }),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: LabelParameterVersion({label:?} -> {version}) must succeed, got {} / {}",
        answered.status,
        String::from_utf8_lossy(&answered.body)
    );
    let invalid = answered
        .json()
        .get("InvalidLabels")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        invalid.is_empty(),
        "case {case:?}: LabelParameterVersion({label:?} -> {version}) must attach the label, got \
         invalid labels {invalid:?}"
    );
}

/// What Parameter Store itself resolves `selector` to for this row's parameter: the version
/// number and the value it holds. The source of truth every assertion below is grounded in,
/// so nothing here can pass against a parameter whose label never moved.
async fn resolved_at_the_source(
    router: &MultiServiceRouter,
    case: &str,
    row: &Row,
    selector: &str,
) -> (i64, String) {
    let answered = ssm(
        router,
        "GetParameter",
        &json!({ "Name": format!("{}:{selector}", row.parameter_name) }),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: GetParameter({:?}:{selector:?}) must succeed, got {} / {}",
        row.parameter_name,
        answered.status,
        String::from_utf8_lossy(&answered.body)
    );
    let parameter = answered.json();
    let parameter = parameter
        .get("Parameter")
        .cloned()
        .unwrap_or(Value::Null);
    let version = parameter.get("Version").and_then(Value::as_i64);
    let value = parameter
        .get("Value")
        .and_then(Value::as_str)
        .map(str::to_string);
    match (version, value) {
        (Some(version), Some(value)) => (version, value),
        _ => panic!(
            "case {case:?}: GetParameter({:?}:{selector:?}) answered no version and value: {}",
            row.parameter_name,
            String::from_utf8_lossy(&answered.body)
        ),
    }
}

/// `GetConfiguration` of the deployed configuration, optionally carrying the version the
/// client says it already holds (`ClientConfigurationVersion`, bound to the
/// `client_configuration_version` query parameter).
async fn get_configuration(
    router: &MultiServiceRouter,
    application: &str,
    environment: &str,
    profile: &str,
    client_version: Option<&str>,
) -> Answer {
    let held = client_version
        .map(|version| format!("&client_configuration_version={version}"))
        .unwrap_or_default();
    send(
        router,
        "GET",
        &format!(
            "/applications/{application}/environments/{environment}/configurations/{profile}\
             ?client_id=test-client{held}"
        ),
        JSON_CONTENT_TYPE,
        Vec::new(),
        &[],
    )
    .await
}

/// Open one configuration session over the triple through the data plane, answering its
/// initial token.
async fn start_session(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    environment: &str,
    profile: &str,
) -> String {
    let started = json_call(
        router,
        "POST",
        "/configurationsessions",
        &json!({
            "ApplicationIdentifier": application,
            "EnvironmentIdentifier": environment,
            "ConfigurationProfileIdentifier": profile,
        }),
    )
    .await;
    assert_eq!(
        started.status,
        201,
        "case {case:?}: StartConfigurationSession must answer 201, got {} / {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    started
        .string("InitialConfigurationToken")
        .unwrap_or_else(|| panic!("case {case:?}: StartConfigurationSession answered no token"))
}

/// One poll of a session, answering what it served and the token that replaces the one used.
async fn poll(router: &MultiServiceRouter, case: &str, when: &str, token: &str) -> (Vec<u8>, String) {
    let polled = send(
        router,
        "GET",
        &format!("/configuration?configuration_token={token}"),
        JSON_CONTENT_TYPE,
        Vec::new(),
        &[],
    )
    .await;
    assert_eq!(
        polled.status,
        200,
        "case {case:?}: {when}: GetLatestConfiguration must answer 200, got {} / {}",
        polled.status,
        String::from_utf8_lossy(&polled.body)
    );
    let next = polled
        .header("Next-Poll-Configuration-Token")
        .unwrap_or_else(|| {
            panic!("case {case:?}: {when}: GetLatestConfiguration answered no successor token")
        });
    (polled.body.to_vec(), next)
}

/// RULE (above), at both readers of a deployed configuration: the content served for a
/// parameter-backed profile is the content the version the deployed selector resolves to NOW
/// holds, the version reported is that version's own number, and "the client already has the
/// latest version" is decided against it — so a label moved to another version of the
/// parameter is delivered, while a selector naming a version number keeps the deployment
/// pinned to it.
#[tokio::test]
async fn a_deployed_parameter_selector_is_resolved_at_every_read() {
    let router = router_with_parameter_store();
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let first_version = put_parameter(&router, case, row, row.first, false).await;
        let selector = match row.selector {
            Selector::Version => first_version.to_string(),
            Selector::Label(label) => {
                label_version(&router, case, row, label, first_version).await;
                label.to_string()
            }
        };

        let application =
            create_application(&router, &format!("parameter-selector-app-{index}")).await;
        let environment = create_environment(&router, &application, "production").await;
        let strategy =
            instant_deployment_strategy(&router, &format!("instant-parameter-{index}")).await;
        let location_uri = format!("ssm-parameter://{}", row.parameter_name);
        let profile = create_profile_from(
            &router,
            &application,
            case,
            &json!({
                "Name": format!("parameter-selector-profile-{index}"),
                "LocationUri": location_uri,
                "RetrievalRoleArn": RETRIEVAL_ROLE,
                "Type": "AWS.Freeform",
            }),
        )
        .await
        .string("Id")
        .unwrap_or_else(|| panic!("case {case:?}: the profile answered no Id"));

        let started = json_call(
            &router,
            "POST",
            &format!("/applications/{application}/environments/{environment}/deployments"),
            &json!({
                "DeploymentStrategyId": strategy,
                "ConfigurationProfileId": profile,
                "ConfigurationVersion": selector,
            }),
        )
        .await;
        assert_eq!(
            started.status,
            201,
            "case {case:?}: StartDeployment({selector:?}) must be accepted, got {} / {}",
            started.status,
            String::from_utf8_lossy(&started.body)
        );
        let settled = deployment_in_state(
            &router,
            case,
            &application,
            &environment,
            1,
            TERMINAL_DEPLOYMENT_STATES,
        )
        .await;
        assert_eq!(
            settled["State"],
            json!("COMPLETE"),
            "case {case:?}: the deployment must complete, got {settled}"
        );
        assert_eq!(
            settled["ConfigurationVersion"],
            json!(selector.as_str()),
            "case {case:?}: the deployment must record the selector it was started with, got \
             {settled}"
        );

        // Before anything moves: both readers serve version 1's value and report version 1's
        // own number, whichever spelling the deployment named it by.
        let read = get_configuration(&router, &application, &environment, &profile, None).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetConfiguration must answer 200, got {} / {}",
            read.status,
            String::from_utf8_lossy(&read.body)
        );
        assert_eq!(
            String::from_utf8_lossy(&read.body),
            row.first,
            "case {case:?}: expected the deployed version's value {:?}, got {:?}",
            row.first,
            String::from_utf8_lossy(&read.body)
        );
        assert_eq!(
            read.header("Configuration-Version").as_deref(),
            Some(first_version.to_string().as_str()),
            "case {case:?}: expected the parameter version that answered reported back \
             ({first_version}), got {:?}",
            read.header("Configuration-Version")
        );
        assert_eq!(
            read.header("Content-Type").as_deref(),
            Some(TEXT_CONTENT_TYPE),
            "case {case:?}: expected a parameter's own media type {TEXT_CONTENT_TYPE:?}, got {:?}",
            read.header("Content-Type")
        );
        let held = get_configuration(
            &router,
            &application,
            &environment,
            &profile,
            Some(&first_version.to_string()),
        )
        .await;
        assert!(
            held.body.is_empty(),
            "case {case:?}: a client holding version {first_version} must be served no content, \
             got {:?}",
            String::from_utf8_lossy(&held.body)
        );

        let token = start_session(&router, case, &application, &environment, &profile).await;
        let (served, token) = poll(&router, case, "the first poll", &token).await;
        assert_eq!(
            String::from_utf8_lossy(&served),
            row.first,
            "case {case:?}: the first poll must serve the deployed value {:?}, got {:?}",
            row.first,
            String::from_utf8_lossy(&served)
        );

        // A second version at the source, and for a label row the label moved onto it: what
        // the deployed selector resolves to is read afresh, so Parameter Store's own answer
        // decides what every reader must serve from here on.
        let second_version = put_parameter(&router, case, row, row.second, true).await;
        assert_ne!(
            second_version, first_version,
            "case {case:?}: the second write must mint a version of its own, got \
             {second_version}"
        );
        if let Selector::Label(label) = row.selector {
            label_version(&router, case, row, label, second_version).await;
        }
        let (resolved_version, resolved_value) =
            resolved_at_the_source(&router, case, row, &selector).await;
        let (expected_version, expected_value) = match row.selector {
            Selector::Version => (first_version, row.first),
            Selector::Label(_) => (second_version, row.second),
        };
        assert_eq!(
            (resolved_version, resolved_value.as_str()),
            (expected_version, expected_value),
            "case {case:?}: Parameter Store must resolve {selector:?} to version \
             {expected_version} holding {expected_value:?}, got version {resolved_version} \
             holding {resolved_value:?}"
        );

        let read = get_configuration(&router, &application, &environment, &profile, None).await;
        assert_eq!(
            String::from_utf8_lossy(&read.body),
            expected_value,
            "case {case:?}: GetConfiguration must serve what {selector:?} resolves to now \
             ({expected_value:?}), got {:?}",
            String::from_utf8_lossy(&read.body)
        );
        assert_eq!(
            read.header("Configuration-Version").as_deref(),
            Some(expected_version.to_string().as_str()),
            "case {case:?}: expected version {expected_version} reported back, got {:?}",
            read.header("Configuration-Version")
        );
        // A client echoing the version it was served earlier: it is told it already has the
        // configuration only while that version is still the one in force.
        let echoed = get_configuration(
            &router,
            &application,
            &environment,
            &profile,
            Some(&first_version.to_string()),
        )
        .await;
        let expected_echo = if expected_version == first_version {
            String::new()
        } else {
            expected_value.to_string()
        };
        assert_eq!(
            String::from_utf8_lossy(&echoed.body),
            expected_echo,
            "case {case:?}: a client holding version {first_version} must be served \
             {expected_echo:?}, got {:?}",
            String::from_utf8_lossy(&echoed.body)
        );
        let echoed = get_configuration(
            &router,
            &application,
            &environment,
            &profile,
            Some(&expected_version.to_string()),
        )
        .await;
        assert!(
            echoed.body.is_empty(),
            "case {case:?}: a client holding version {expected_version} must be served no \
             content, got {:?}",
            String::from_utf8_lossy(&echoed.body)
        );

        // The session that was already polling: its next poll carries the content only when
        // the version in force is no longer the one it was last served.
        let (served, token) = poll(&router, case, "the poll after the source changed", &token).await;
        let expected_poll = if expected_version == first_version {
            String::new()
        } else {
            expected_value.to_string()
        };
        assert_eq!(
            String::from_utf8_lossy(&served),
            expected_poll,
            "case {case:?}: the poll after the source changed must serve {expected_poll:?}, got \
             {:?}",
            String::from_utf8_lossy(&served)
        );

        // A session started after the change is served the configuration in force, whatever
        // any earlier session was served.
        let fresh = start_session(&router, case, &application, &environment, &profile).await;
        let (served, _) = poll(&router, case, "a fresh session's first poll", &fresh).await;
        assert_eq!(
            String::from_utf8_lossy(&served),
            expected_value,
            "case {case:?}: a fresh session must be served {expected_value:?}, got {:?}",
            String::from_utf8_lossy(&served)
        );

        // A label moved BACK to the first version puts that version's value in service again,
        // at both readers: the selector resolves afresh in either direction.
        if let Selector::Label(label) = row.selector {
            label_version(&router, case, row, label, first_version).await;
            let read = get_configuration(&router, &application, &environment, &profile, None).await;
            assert_eq!(
                String::from_utf8_lossy(&read.body),
                row.first,
                "case {case:?}: a label moved back must serve {:?} again, got {:?}",
                row.first,
                String::from_utf8_lossy(&read.body)
            );
            assert_eq!(
                read.header("Configuration-Version").as_deref(),
                Some(first_version.to_string().as_str()),
                "case {case:?}: a label moved back must report version {first_version}, got {:?}",
                read.header("Configuration-Version")
            );
            let (served, _) = poll(&router, case, "the poll after the label moved back", &token)
                .await;
            assert_eq!(
                String::from_utf8_lossy(&served),
                row.first,
                "case {case:?}: the poll after the label moved back must serve {:?}, got {:?}",
                row.first,
                String::from_utf8_lossy(&served)
            );
        }
    }
}
