// SPDX-License-Identifier: CC0-1.0

//! The service-linked roles a client establishes before it drives Amazon CloudWatch
//! Observability Admin, and the onboarding flow that rests on them — IAM and Observability
//! Admin on ONE emulator.
//!
//! RULE: IAM mints a service-linked role for every Amazon Web Services service principal
//! that has registered one with it — under the name that service publishes, filed under the
//! path IAM reserves for such roles — so a client's onboarding bootstrap is SERVED for each
//! of a service's principals whatever label count or ASCII case it spells them in, and a
//! REPEAT of that bootstrap is refused through this operation's own modelled
//! `InvalidInputException` (HTTP 400, awsQuery code `InvalidInput`, the code a bootstrap
//! reads as "the role is already there") with the established role left exactly as it was.
//! `AWSServiceName` is "the service principal for the Amazon Web Services service to which
//! this role is attached … To find the exact service principal for your service-linked role,
//! see Amazon Web Services services that work with IAM … Look for the services that have Yes
//! in the Service-Linked Role column"
//! (`smithy_query(query="doc", shape="CreateServiceLinkedRoleRequest",
//! member="AWSServiceName")`), so every service in that column is a principal the create
//! serves; a principal IAM refuses is a service whose whole onboarding is unreachable.
//!
//! This suite lives beside the router because that consequence spans two services: the roles
//! are IAM's and the onboarding is Observability Admin's, and both are served by the SAME
//! engine the production router mounts them on. So the second test drives the sequence a
//! client actually performs — establish the roles the service's onboarding needs, start
//! telemetry evaluation, then author, read and delete a telemetry rule and audit the
//! account's resources — and every step past the bootstrap is reached only because the
//! bootstrap was served.
//!
//! The IAM suites in `services/service-com-amazonaws-iam-awsidentitymanagementv20100508`
//! assert the published-name rule over the whole catalog and which values are refused as
//! naming no service; this suite is the one that pins the ROLES ONE EMULATED SERVICE'S
//! ONBOARDING RESTS ON together with the onboarding itself.
//!
//! The rows differ along what the rule generalises over: the number of labels a principal
//! carries, whether its published name is the service's own or one suffixed with the feature
//! the principal names, the ASCII case the request spells it in, whether a `CustomSuffix`
//! comes with it, and which service of the CloudWatch observability family it belongs to.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode, opt_element};

/// The Region every IAM request below is signed for: IAM is global and its requests are
/// served in the partition's own Region.
const IAM_REGION: &str = "us-east-1";

/// The Region the Observability Admin requests below are signed for, which is the home
/// Region of the onboarding they record.
const HOME_REGION: &str = "us-west-2";

/// The account id every emulated ARN carries (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// The path IAM reserves for service-linked roles, which is what tells every operation a
/// role is service-linked.
const SERVICE_LINKED_ROLE_PATH: &str = "/aws-service-role/";

/// The IAM API version an awsQuery client sends in the form body.
const IAM_API_VERSION: &str = "2010-05-08";

/// How long a poll waits for the onboarding transition the clock owes. Generous by design:
/// it is a deadline, not a measurement, and nothing below asserts how long the transition
/// took.
const ONBOARDING_BUDGET: Duration = Duration::from_secs(60);

/// How long a poll waits between two status reads.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One onboarding row: a service principal a CloudWatch observability service establishes a
/// role for, the role name AWS publishes for it, and the optional `CustomSuffix` the create
/// supplies.
struct Onboarding {
    case: &'static str,
    service_principal: &'static str,
    published_role_name: &'static str,
    custom_suffix: Option<&'static str>,
}

/// The principals the CloudWatch observability family's onboarding establishes roles for,
/// each with the name its own "Using service-linked roles for <service>" page publishes —
/// the documentation `src/state.rs`'s `PUBLISHED_SERVICE_LINKED_ROLE_NAMES` cites, reached
/// from AWS's "Amazon Web Services services that work with IAM" table. Written out here by
/// hand so this suite pins what the catalog must carry rather than reading the answer out of
/// the table under test, and including a service of the family no report named
/// (Application Signals), so the rule is asserted past the principals any one report cited.
const ONBOARDING: &[Onboarding] = &[
    Onboarding {
        case: "a service's own principal, one label ahead of amazonaws.com",
        service_principal: "observabilityadmin.amazonaws.com",
        published_role_name: "AWSServiceRoleForObservabilityAdmin",
        custom_suffix: None,
    },
    Onboarding {
        case: "a feature principal whose published name is suffixed with that feature",
        service_principal: "telemetry-enablement.observabilityadmin.amazonaws.com",
        published_role_name: "AWSServiceRoleForObservabilityAdmin_TelemetryEnablement",
        custom_suffix: None,
    },
    Onboarding {
        case: "an upper-cased spelling of that feature principal",
        service_principal: "TELEMETRY-ENABLEMENT.OBSERVABILITYADMIN.AMAZONAWS.COM",
        published_role_name: "AWSServiceRoleForObservabilityAdmin_TelemetryEnablement",
        custom_suffix: None,
    },
    Onboarding {
        case: "a sibling observability service, whose published name is its console name",
        service_principal: "application-signals.amazonaws.com",
        published_role_name: "AWSServiceRoleForCloudWatchApplicationSignals",
        custom_suffix: None,
    },
    Onboarding {
        case: "a custom suffix joined to a published name",
        service_principal: "observabilityadmin.amazonaws.com",
        published_role_name: "AWSServiceRoleForObservabilityAdmin",
        custom_suffix: Some("audit"),
    },
];

/// The two principals Observability Admin's own onboarding establishes roles for: the
/// service's own and the one that backs its telemetry-enablement feature.
const ONBOARDING_PRINCIPALS: &[&str] = &[
    "observabilityadmin.amazonaws.com",
    "telemetry-enablement.observabilityadmin.amazonaws.com",
];

/// IAM and Observability Admin over ONE shared engine, as `router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_observabilityadmin_observabilityadmin::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request and which Region it is served in; the signature is never checked.
fn authorization(region: &str, signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One awsQuery call to IAM, as its HTTP status and XML body.
async fn iam(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={IAM_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(IAM_REGION, "iam"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// The awsQuery error code (`<Code>`) a refused IAM call reported.
fn iam_error_code(body: &str) -> String {
    opt_element(body, "Code").unwrap_or_else(|| "<no Code>".to_string())
}

/// One restJson1 call to Observability Admin, as its status and parsed body.
async fn admin(router: &MultiServiceRouter, uri: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(uri)
        .header(
            "host",
            format!("observabilityadmin.{HOME_REGION}.amazonaws.com"),
        )
        .header("content-type", "application/json")
        .header(
            "authorization",
            authorization(HOME_REGION, "observabilityadmin"),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// One string member of a response document.
fn member(body: &Value, name: &str) -> Option<String> {
    body.get(name).and_then(Value::as_str).map(str::to_string)
}

/// The modelled error shape a refused Observability Admin call reported.
fn admin_error_code(body: &Value) -> String {
    member(body, "__type")
        .unwrap_or_else(|| "<no __type>".to_string())
        .rsplit('#')
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The form parameters one row's create is driven with.
fn create_params<'row>(
    service_principal: &'row str,
    custom_suffix: Option<&'row str>,
) -> Vec<(&'row str, &'row str)> {
    let mut params = vec![("AWSServiceName", service_principal)];
    if let Some(suffix) = custom_suffix {
        params.push(("CustomSuffix", suffix));
    }
    params
}

/// The complete role name a row expects: the published name, with the `CustomSuffix` joined
/// to it by the separator `AWSServiceRoleForElasticBeanstalk_debug` carries, since a suffix
/// "is combined with the service-provided prefix to form the complete role name"
/// (`CreateServiceLinkedRoleRequest$CustomSuffix`).
fn expected_role_name(row: &Onboarding) -> String {
    match row.custom_suffix {
        Some(suffix) => format!("{}_{suffix}", row.published_role_name),
        None => row.published_role_name.to_string(),
    }
}

/// Establish one service-linked role through IAM, answered with the `RoleId` IAM minted.
async fn establish(router: &MultiServiceRouter, case: &str, service_principal: &str) -> String {
    let (status, created) = iam(
        router,
        "CreateServiceLinkedRole",
        &create_params(service_principal, None),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the bootstrap of {service_principal:?} to be served, \
         got {status}: {created}"
    );
    element(&created, "RoleId")
}

/// RULE (the roles): each of the principals a CloudWatch observability service's onboarding
/// establishes a role for is served — the role is minted under the name AWS publishes, filed
/// under the reserved path of that principal, and read back by that name — and a repeat of
/// the same bootstrap is refused through the operation's modelled `InvalidInput` with the
/// established role untouched.
#[tokio::test]
async fn every_observability_onboarding_principal_is_served_and_reads_back() {
    for row in ONBOARDING {
        // One account per row: the rows are independent bootstraps, and two of them would
        // otherwise ask for the same role name.
        let router = emulator();
        let case = row.case;
        let role_name = expected_role_name(row);

        let (status, created) = iam(
            &router,
            "CreateServiceLinkedRole",
            &create_params(row.service_principal, row.custom_suffix),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create for {:?} to be served, got {status}: {created}",
            row.service_principal
        );
        assert_eq!(
            element(&created, "RoleName"),
            role_name,
            "case {case:?}: expected the published role name {role_name:?}, got {:?}",
            element(&created, "RoleName")
        );
        let expected_path = format!("{SERVICE_LINKED_ROLE_PATH}{}/", row.service_principal);
        assert_eq!(
            element(&created, "Path"),
            expected_path,
            "case {case:?}: expected the reserved path {expected_path:?}, got {:?}",
            element(&created, "Path")
        );
        let expected_arn = format!("arn:aws:iam::{ACCOUNT}:role{expected_path}{role_name}");
        assert_eq!(
            element(&created, "Arn"),
            expected_arn,
            "case {case:?}: expected the ARN {expected_arn:?}, got {:?}",
            element(&created, "Arn")
        );
        let established = element(&created, "RoleId");

        // The round trip: the stored record is what a read of the published name answers
        // with, which is the name every client of that service asks for.
        let (status, fetched) = iam(&router, "GetRole", &[("RoleName", role_name.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetRole on {role_name:?} to be served, \
             got {status}: {fetched}"
        );
        assert_eq!(
            element(&fetched, "RoleId"),
            established,
            "case {case:?}: expected the created role {established:?} to be the one read \
             back, got {:?}",
            element(&fetched, "RoleId")
        );
        assert_eq!(
            element(&fetched, "Path"),
            expected_path,
            "case {case:?}: expected the stored role under {expected_path:?}, got {:?}",
            element(&fetched, "Path")
        );

        // A repeat of the bootstrap: the role a service links is unique in the account, so
        // the second ask is this operation's modelled client refusal — the branch a client
        // reads as "the role is already there" — and not an authorization failure.
        let (status, repeated) = iam(
            &router,
            "CreateServiceLinkedRole",
            &create_params(row.service_principal, row.custom_suffix),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the repeat to be refused 400, got {status}: {repeated}"
        );
        assert_eq!(
            iam_error_code(&repeated),
            "InvalidInput",
            "case {case:?}: expected the error code InvalidInput, got {:?}",
            iam_error_code(&repeated)
        );

        // And the refused repeat left the established role exactly as it was.
        let (status, fetched) = iam(&router, "GetRole", &[("RoleName", role_name.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the established role to still be served, \
             got {status}: {fetched}"
        );
        assert_eq!(
            element(&fetched, "RoleId"),
            established,
            "case {case:?}: expected the established role {established:?} unchanged, got {:?}",
            element(&fetched, "RoleId")
        );
    }
}

/// RULE (the consequence): with the roles its onboarding needs established, Observability
/// Admin's own flow runs end to end on the same emulator — telemetry evaluation reaches the
/// terminal `RUNNING` of the `Status` enum, a telemetry rule authored against it reads back
/// by name and by ARN, a deleted rule is reported absent through the modelled
/// `ResourceNotFoundException`, and the resource audit reports only what an owning service
/// actually holds.
#[tokio::test]
async fn observability_admin_onboarding_runs_once_its_service_linked_roles_exist() {
    let router = emulator();

    // The bootstrap a client performs first: one service-linked role per principal the
    // service's onboarding needs, each read back under the name AWS publishes for it.
    for service_principal in ONBOARDING_PRINCIPALS {
        let established = establish(&router, service_principal, service_principal).await;
        assert!(
            !established.is_empty(),
            "case {service_principal:?}: expected IAM to mint a role id for the bootstrap"
        );
    }

    // Onboarding the account to the telemetry-config feature.
    let (status, started) = admin(&router, "/StartTelemetryEvaluation", &json!({})).await;
    assert_eq!(
        status, 200,
        "expected StartTelemetryEvaluation to be served, got {status}: {started:?}"
    );

    // The onboarding transition the clock owes: poll for the CONDITION — the terminal
    // `RUNNING` — rather than for a span, and fail the deadline quoting the last answer.
    let deadline = Instant::now() + ONBOARDING_BUDGET;
    let mut seen = Vec::new();
    loop {
        let (status, reported) = admin(&router, "/GetTelemetryEvaluationStatus", &json!({})).await;
        assert_eq!(
            status, 200,
            "expected GetTelemetryEvaluationStatus to be served, got {status}: {reported:?}"
        );
        let reported_status = member(&reported, "Status").unwrap_or_default();
        assert!(
            reported_status == "STARTING" || reported_status == "RUNNING",
            "expected the onboarding to be STARTING or RUNNING, got {reported_status:?} \
             with {reported:?} (statuses so far: {seen:?})"
        );
        if seen.last().map(String::as_str) != Some(reported_status.as_str()) {
            seen.push(reported_status.clone());
        }
        if reported_status == "RUNNING" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the onboarding never reached RUNNING; statuses seen: {seen:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // With the feature running, the telemetry-rule surface the onboarding gates: author a
    // rule, read it back by name and by the ARN the create reported, then delete it.
    let rule = json!({
        "ResourceType": "AWS::EC2::VPC",
        "TelemetryType": "Logs",
        "TelemetrySourceTypes": ["VPC_FLOW_LOGS"],
        "DestinationConfiguration": {
            "DestinationType": "cloud-watch-logs",
            "RetentionInDays": 7
        }
    });
    let rule_name = "vpc-flow-logs";
    let (status, authored) = admin(
        &router,
        "/CreateTelemetryRule",
        &json!({ "RuleName": rule_name, "Rule": rule }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected CreateTelemetryRule to be served, got {status}: {authored:?}"
    );
    let expected_arn =
        format!("arn:aws:observabilityadmin:{HOME_REGION}:{ACCOUNT}:telemetry-rule/{rule_name}");
    assert_eq!(
        member(&authored, "RuleArn").as_deref(),
        Some(expected_arn.as_str()),
        "expected the rule ARN {expected_arn:?}, got {authored:?}"
    );

    for identifier in [rule_name, expected_arn.as_str()] {
        let (status, read_back) = admin(
            &router,
            "/GetTelemetryRule",
            &json!({ "RuleIdentifier": identifier }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {identifier:?}: expected GetTelemetryRule to be served, \
             got {status}: {read_back:?}"
        );
        assert_eq!(
            member(&read_back, "RuleName").as_deref(),
            Some(rule_name),
            "case {identifier:?}: expected the authored rule name, got {read_back:?}"
        );
        assert_eq!(
            read_back.get("TelemetryRule"),
            Some(&rule),
            "case {identifier:?}: expected the stored rule to be the authored one, \
             got {read_back:?}"
        );
    }

    // The audit of the account's resources reports what the owning services hold: this
    // emulator carries no Amazon EC2, so the account holds no VPC and the audit reports no
    // configuration for that type rather than inventing one.
    let (status, audited) = admin(
        &router,
        "/ListResourceTelemetry",
        &json!({ "ResourceTypes": ["AWS::EC2::VPC"] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected ListResourceTelemetry to be served, got {status}: {audited:?}"
    );
    assert_eq!(
        audited
            .get("TelemetryConfigurations")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(0),
        "expected the audit of an account holding no VPC to report no configuration, \
         got {audited:?}"
    );

    let (status, deleted) = admin(
        &router,
        "/DeleteTelemetryRule",
        &json!({ "RuleIdentifier": rule_name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected DeleteTelemetryRule to be served, got {status}: {deleted:?}"
    );

    // A rule the account no longer holds is reported absent through the modelled error, the
    // answer a client that reads a deleted rule branches on.
    let (status, absent) = admin(
        &router,
        "/GetTelemetryRule",
        &json!({ "RuleIdentifier": rule_name }),
    )
    .await;
    assert_eq!(
        status, 404,
        "expected a deleted rule to answer 404, got {status}: {absent:?}"
    );
    assert_eq!(
        admin_error_code(&absent),
        "ResourceNotFoundException",
        "expected ResourceNotFoundException, got {:?}",
        admin_error_code(&absent)
    );

    // The roles the whole flow rested on are still the account's, read back by the names AWS
    // publishes for them: nothing the onboarding did removed or replaced them.
    for row in ONBOARDING.iter().filter(|row| {
        row.custom_suffix.is_none() && ONBOARDING_PRINCIPALS.contains(&row.service_principal)
    }) {
        let (status, fetched) = iam(
            &router,
            "GetRole",
            &[("RoleName", row.published_role_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected {:?} to still be served, got {status}: {fetched}",
            row.case, row.published_role_name
        );
        let expected_path = format!("{SERVICE_LINKED_ROLE_PATH}{}/", row.service_principal);
        assert_eq!(
            element(&fetched, "Path"),
            expected_path,
            "case {:?}: expected the role under {expected_path:?}, got {:?}",
            row.case,
            element(&fetched, "Path")
        );
    }
}
