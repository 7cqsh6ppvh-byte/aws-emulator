// SPDX-License-Identifier: CC0-1.0

//! Configuring a `Test` on a service, end to end over HTTP: `CreateTest` -> `GetTest`.
//!
//! The rule under test: a test is created by configuring one of the test templates this
//! service publishes, and what a create has to satisfy is declared by THAT TEMPLATE — the
//! capability it validates decides what it needs of the service. A template that measures
//! recovery within a Region needs the multi-AZ recovery-time objective it measures against
//! to be in force for the service; one that exercises Multi-Region operation needs the
//! service to have resources in more than one Region; one that validates how a service
//! responds to impaired dependencies needs neither, and is served on a service with no
//! resilience policy at all. Each precondition is read against the service's state AS IT
//! STANDS at the moment of the call, so a service that acquires what a template needs is
//! served the very same create that was refused before.
//!
//! What follows from the same reading:
//!
//! * the created `Test` is projected from what was stored — a minted `testId`, the name the
//!   service gives it, the configured template's ARN, the service it belongs to, the
//!   configuration the request supplied, and two run counters that start at zero because
//!   nothing has run it — and `GetTest` answers that same projection, so a create and a read
//!   cannot drift;
//! * "each service has one test per template", so a second create for a template the service
//!   already holds a test for is refused `ConflictException` (HTTP 409) while the same
//!   template on another service, or another template on the same service, is served;
//! * every reference is resolved before anything is stored: a `serviceArn` naming no service
//!   and a `testTemplateArn` naming no published template are refused
//!   `ResourceNotFoundException` (HTTP 404), and a refused create stores nothing — which
//!   `ListTests` is read for after every refusal below.
//!
//! Every suite drives the real wire path (`MultiServiceRouter::dispatch`), so the modelled
//! constraints, the restJson1 (de)serializers and the HTTP status codes are exercised
//! exactly as a client would exercise them.
//!
//! The suites are TABLES: each row is one input of the class the rule covers (which template
//! is configured, which targets the policy states, how many Regions the service has, which
//! optional members the configuration carries), not one recorded request.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::state::{
    MULTI_AZ_RTO_REQUIRED_MESSAGE, MULTI_REGION_RESOURCES_REQUIRED_MESSAGE,
    TEST_FOR_TEMPLATE_EXISTS_MESSAGE, TEST_NOT_FOUND_MESSAGE,
    TEST_TEMPLATE_DOES_NOT_EXIST_MESSAGE,
};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::policy_update_and_deletion::UPDATE_POLICY;

/// The modelled routes this suite drives.
pub const CREATE_POLICY: &str = "/v2/create-policy";
pub const DELETE_POLICY: &str = "/v2/delete-policy";
pub const CREATE_SERVICE: &str = "/v2/create-service";
pub const UPDATE_SERVICE: &str = "/v2/update-service";
pub const CREATE_TEST: &str = "/v2/create-test";
pub const GET_TEST: &str = "/v2/get-test";
pub const LIST_TESTS: &str = "/v2/list-tests";
pub const LIST_TEST_TEMPLATES: &str = "/v2/list-test-templates";

/// The Region the requests of this suite are signed for, and the one its ARNs are minted
/// in.
pub const REGION: &str = "us-east-1";

/// The catalog resource ids of the templates these suites configure, each named by the
/// capability it validates.
///
/// SOURCE: the catalog `ListTestTemplates` publishes, read back through that operation in
/// [`published_templates`] — so every row below configures a template the service really
/// offers, addressed by the id its ARN carries.
pub const AZ_RECOVERY_TEMPLATE: &str = "aws-az-recovery:rtaz001";
/// See [`AZ_RECOVERY_TEMPLATE`].
pub const DEPENDENCY_VALIDATION_TEMPLATE: &str = "aws-dependency-validation:rtdep001";
/// See [`AZ_RECOVERY_TEMPLATE`].
pub const MULTI_REGION_ISOLATION_TEMPLATE: &str = "aws-multi-region-isolation:rtmr001";
/// See [`AZ_RECOVERY_TEMPLATE`].
pub const MULTI_REGION_RECOVERY_TEMPLATE: &str = "aws-multi-region-recovery:rtmr002";

/// A SigV4 `Authorization` header whose credential scope names this service's signing name
/// (`resiliencehub`) and the Region ARNs are minted in. Signature verification is off for
/// these tests, so the value only has to parse.
pub const SIGNED: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTONLY00000000/20260101/us-east-1/resiliencehub/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// A `serviceArn` of the modelled form (`Arn`: a 12-digit account segment) that names no
/// stored service.
pub const UNSTORED_SERVICE_ARN: &str =
    "arn:aws:resiliencehub:us-east-1:123456789012:service/00000000-0000-4000-8000-000000000000";

/// A `testTemplateArn` of the modelled form (`ServiceOwnedArn`, whose account segment may be
/// `aws`) that names no template this service publishes.
pub const UNPUBLISHED_TEMPLATE_ARN: &str =
    "arn:aws:resiliencehub:us-east-1:aws:test-template/aws-not-published:rt000";

/// An emulator holding only this service, over one shared engine.
pub fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

pub async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("a JSON body serializes"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", SIGNED)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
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

/// The modelled error code of a refusal, from the restJson1 `__type` discriminator.
pub fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// Assert that `body` is the refusal `code` with exactly `message`, at HTTP `status`.
pub fn assert_refusal(case: &str, status: u16, body: &Value, expected: u16, code: &str, message: &str) {
    assert_eq!(
        status, expected,
        "case {case:?}: expected HTTP {expected}, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        code,
        "case {case:?}: expected a {code}, got {body:?}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some(message),
        "case {case:?}: unexpected refusal wording {:?}",
        body["message"]
    );
}

/// Create the policy `targets` describes under `name` and answer its minted ARN.
pub async fn create_policy(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    targets: &Value,
) -> String {
    let mut body = json!({"name": name});
    for (member, value) in targets.as_object().expect("the targets are an object") {
        body[member] = value.clone();
    }
    let (status, answered) = call(router, "POST", CREATE_POLICY, Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the policy expected HTTP 200, got {status} {answered:?}"
    );
    answered["policy"]["policyArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no policy.policyArn in {answered:?}"))
        .to_string()
}

/// Create a service named `name` in `regions`, optionally attaching `policy_arn`, and answer
/// its ARN.
pub async fn create_service_in(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    policy_arn: Option<&str>,
    regions: &[&str],
) -> String {
    let mut body = json!({
        "name": name,
        "regions": regions,
        "permissionModel": {"invokerRoleName": "ResilienceHubRole"},
    });
    if let Some(policy_arn) = policy_arn {
        body["policyArn"] = json!(policy_arn);
    }
    let (status, answered) = call(router, "POST", CREATE_SERVICE, Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the service expected HTTP 200, got {status} {answered:?}"
    );
    answered["service"]["serviceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no service.serviceArn in {answered:?}"))
        .to_string()
}

/// A single-Region service, which is what most rows need.
pub async fn create_service(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    policy_arn: Option<&str>,
) -> String {
    create_service_in(router, case, name, policy_arn, &[REGION]).await
}

pub async fn create_test(router: &MultiServiceRouter, body: Value) -> (u16, Value) {
    call(router, "POST", CREATE_TEST, Some(body)).await
}

pub async fn get_test(
    router: &MultiServiceRouter,
    service_arn: &str,
    test_id: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("{GET_TEST}?serviceArn={service_arn}&testId={test_id}"),
        None,
    )
    .await
}

/// The `tests` array `ListTests` reports for `service_arn`.
pub async fn list_tests(router: &MultiServiceRouter, case: &str, service_arn: &str) -> Vec<Value> {
    let (status, body) = call(
        router,
        "GET",
        &format!("{LIST_TESTS}?serviceArn={service_arn}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: listing the tests expected HTTP 200, got {status} {body:?}"
    );
    body["tests"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the @required tests member is absent from {body:?}"))
        .clone()
}

/// The templates this service publishes, as `(name, arn)` pairs, read through
/// `ListTestTemplates` rather than written out here — so every row below configures a
/// template the service really offers.
pub async fn published_templates(router: &MultiServiceRouter) -> Vec<(String, String)> {
    let (status, body) = call(router, "GET", LIST_TEST_TEMPLATES, None).await;
    assert_eq!(
        status, 200,
        "listing the test templates expected HTTP 200, got {status} {body:?}"
    );
    let listed = body["testTemplates"]
        .as_array()
        .unwrap_or_else(|| panic!("the @required testTemplates member is absent from {body:?}"))
        .clone();
    assert!(
        listed.len() >= 2,
        "the catalog needs at least two templates to test one-test-per-template, got {listed:?}"
    );
    listed
        .iter()
        .map(|entry| {
            (
                entry["name"]
                    .as_str()
                    .unwrap_or_else(|| panic!("no name in {entry:?}"))
                    .to_string(),
                entry["testTemplateArn"]
                    .as_str()
                    .unwrap_or_else(|| panic!("no testTemplateArn in {entry:?}"))
                    .to_string(),
            )
        })
        .collect()
}

/// The published ARN of the template whose catalog id is `resource_id`, read out of
/// `ListTestTemplates` so the ARN is the one the service itself publishes.
pub async fn template_arn(router: &MultiServiceRouter, resource_id: &str) -> String {
    let suffix = format!("test-template/{resource_id}");
    published_templates(router)
        .await
        .into_iter()
        .map(|(_, arn)| arn)
        .find(|arn| arn.ends_with(&suffix))
        .unwrap_or_else(|| panic!("the catalog publishes no template {resource_id:?}"))
}

/// The `test` member of a successful create or read.
pub fn test_of(case: &str, status: u16, body: &Value) -> Value {
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} {body:?}"
    );
    let test = &body["test"];
    assert!(
        test.is_object(),
        "case {case:?}: the @required test member is absent from {body:?}"
    );
    test.clone()
}

/// One row of the precondition table: which template is configured, on what kind of service,
/// and whether the create is served or refused with which sentence.
struct PreconditionRow {
    case: &'static str,
    /// The catalog id of the template the row configures.
    template: &'static str,
    /// The policy to create and attach, or `None` for a service with no policy at all.
    targets: Option<Value>,
    /// Whether the policy is DELETED after the service was created, leaving the service's
    /// `policyArn` pointing at no stored policy.
    then_deleted: bool,
    /// The Regions the service's resources are configured in.
    regions: &'static [&'static str],
    /// The parameter map the create carries, if any.
    parameters: Option<Value>,
    /// The refusal sentence, or `None` for a row the service serves.
    refusal: Option<&'static str>,
}

/// The precondition table: rows differ along which template is configured (so along which
/// precondition applies, including none at all), along which of a policy's target blocks are
/// stated and whether the policy still exists, and along how many Regions the service's
/// resources are configured in.
///
/// SOURCE of the target member names and their bounds:
/// `smithy_query(query="shape", shape="MultiAzTargets,MultiRegionTargets")` — `rtoInMinutes`
/// and `rpoInMinutes` are integers with `range min 0`, so `0` is the modelled minimum of an
/// RTO.
fn precondition_rows() -> Vec<PreconditionRow> {
    vec![
        PreconditionRow {
            case: "dependency validation on a service with no policy at all",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            targets: None,
            then_deleted: false,
            regions: &[REGION],
            parameters: Some(json!({"region": [REGION]})),
            refusal: None,
        },
        PreconditionRow {
            case: "dependency validation on a service whose policy states only an SLO",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            targets: Some(json!({"availabilitySlo": {"target": 99.99}})),
            then_deleted: false,
            regions: &[REGION],
            parameters: Some(json!({"region": [REGION]})),
            refusal: None,
        },
        PreconditionRow {
            case: "AZ recovery on a service with no policy at all",
            template: AZ_RECOVERY_TEMPLATE,
            targets: None,
            then_deleted: false,
            regions: &[REGION],
            parameters: None,
            refusal: Some(MULTI_AZ_RTO_REQUIRED_MESSAGE),
        },
        PreconditionRow {
            case: "AZ recovery on a policy that states no targets",
            template: AZ_RECOVERY_TEMPLATE,
            targets: Some(json!({})),
            then_deleted: false,
            regions: &[REGION],
            parameters: None,
            refusal: Some(MULTI_AZ_RTO_REQUIRED_MESSAGE),
        },
        PreconditionRow {
            case: "AZ recovery on a policy whose multi-AZ block states only an RPO",
            template: AZ_RECOVERY_TEMPLATE,
            targets: Some(json!({"multiAz": {"rpoInMinutes": 5}})),
            then_deleted: false,
            regions: &[REGION],
            parameters: None,
            refusal: Some(MULTI_AZ_RTO_REQUIRED_MESSAGE),
        },
        PreconditionRow {
            case: "AZ recovery on a policy that states a multi-Region RTO but no multi-AZ one",
            template: AZ_RECOVERY_TEMPLATE,
            targets: Some(json!({"multiRegion": {"rtoInMinutes": 60}})),
            then_deleted: false,
            regions: &[REGION],
            parameters: None,
            refusal: Some(MULTI_AZ_RTO_REQUIRED_MESSAGE),
        },
        PreconditionRow {
            case: "AZ recovery on a multi-AZ RTO at the member's modelled minimum",
            template: AZ_RECOVERY_TEMPLATE,
            targets: Some(json!({"multiAz": {"rtoInMinutes": 0}})),
            then_deleted: false,
            regions: &[REGION],
            parameters: None,
            refusal: None,
        },
        PreconditionRow {
            case: "AZ recovery on a multi-AZ RTO beside an RPO, with parameter values",
            template: AZ_RECOVERY_TEMPLATE,
            targets: Some(json!({"multiAz": {"rtoInMinutes": 15, "rpoInMinutes": 5}})),
            then_deleted: false,
            regions: &[REGION],
            parameters: Some(json!({"region": [REGION], "duration": ["20"]})),
            refusal: None,
        },
        PreconditionRow {
            case: "AZ recovery on a policy with a multi-AZ RTO that was then deleted",
            template: AZ_RECOVERY_TEMPLATE,
            targets: Some(json!({"multiAz": {"rtoInMinutes": 45}})),
            then_deleted: true,
            regions: &[REGION],
            parameters: None,
            refusal: Some(MULTI_AZ_RTO_REQUIRED_MESSAGE),
        },
        PreconditionRow {
            case: "Multi-Region isolation on a single-Region service with a multi-AZ RTO",
            template: MULTI_REGION_ISOLATION_TEMPLATE,
            targets: Some(json!({"multiAz": {"rtoInMinutes": 15}})),
            then_deleted: false,
            regions: &[REGION],
            parameters: None,
            refusal: Some(MULTI_REGION_RESOURCES_REQUIRED_MESSAGE),
        },
        PreconditionRow {
            case: "Multi-Region isolation on a two-Region service with no policy",
            template: MULTI_REGION_ISOLATION_TEMPLATE,
            targets: None,
            then_deleted: false,
            regions: &[REGION, "us-west-2"],
            parameters: None,
            refusal: None,
        },
        PreconditionRow {
            case: "Multi-Region recovery on a single-Region service",
            template: MULTI_REGION_RECOVERY_TEMPLATE,
            targets: None,
            then_deleted: false,
            regions: &[REGION],
            parameters: None,
            refusal: Some(MULTI_REGION_RESOURCES_REQUIRED_MESSAGE),
        },
        PreconditionRow {
            case: "Multi-Region recovery on a three-Region service",
            template: MULTI_REGION_RECOVERY_TEMPLATE,
            targets: None,
            then_deleted: false,
            regions: &[REGION, "eu-west-1", "ap-south-1"],
            parameters: Some(json!({"region": [REGION]})),
            refusal: None,
        },
    ]
}

/// RULE: what a create has to satisfy is what the configured TEMPLATE declares — the
/// recovery-time objective it measures against, or the Regions it needs resources in, or
/// nothing at all — and a refused create stores nothing.
#[tokio::test]
async fn each_template_requires_only_what_its_capability_needs() {
    let router = emulator();

    for (index, row) in precondition_rows().into_iter().enumerate() {
        let case = row.case;
        let arn = template_arn(&router, row.template).await;
        let policy_arn = match row.targets.as_ref() {
            Some(targets) => {
                Some(create_policy(&router, case, &format!("Policy-{index}"), targets).await)
            }
            None => None,
        };
        let service_arn = create_service_in(
            &router,
            case,
            &format!("Service-{index}"),
            policy_arn.as_deref(),
            row.regions,
        )
        .await;
        if row.then_deleted {
            let policy = policy_arn.as_deref().expect("the row states a policy");
            let (status, body) = call(
                &router,
                "POST",
                DELETE_POLICY,
                Some(json!({"policyArn": policy})),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: deleting the policy expected HTTP 200, got {status} {body:?}"
            );
        }

        let mut body = json!({"serviceArn": service_arn, "testTemplateArn": arn});
        if let Some(parameters) = row.parameters.as_ref() {
            body["parameters"] = parameters.clone();
        }
        let (status, answered) = create_test(&router, body).await;

        match row.refusal {
            None => {
                let test = test_of(case, status, &answered);
                assert_eq!(
                    test["serviceArn"].as_str(),
                    Some(service_arn.as_str()),
                    "case {case:?}: expected the test to belong to {service_arn}, got {test:?}"
                );
                assert_eq!(
                    list_tests(&router, case, &service_arn).await.len(),
                    1,
                    "case {case:?}: the served create must leave exactly one test on the service"
                );
            }
            Some(message) => {
                assert_refusal(case, status, &answered, 400, "ValidationException", message);
                assert!(
                    list_tests(&router, case, &service_arn).await.is_empty(),
                    "case {case:?}: a refused create must store nothing"
                );
            }
        }
    }
}

/// RULE: a template's precondition is read against the service's state AS IT STANDS, so a
/// service that acquires what the template needs is served the very same create it was
/// refused before — whether the objective arrives by attaching a policy or by editing the
/// one already attached.
#[tokio::test]
async fn the_precondition_is_read_against_the_services_current_state() {
    let router = emulator();
    let arn = template_arn(&router, AZ_RECOVERY_TEMPLATE).await;

    // (case, how the service comes to satisfy the precondition)
    for (index, case) in ["a policy attached later", "the attached policy edited"]
        .into_iter()
        .enumerate()
    {
        let unready = if index == 0 {
            None
        } else {
            Some(
                create_policy(
                    &router,
                    case,
                    "EditedPolicy",
                    &json!({"availabilitySlo": {"target": 99.99}}),
                )
                .await,
            )
        };
        let service_arn = create_service(
            &router,
            case,
            &format!("CurrentStateService-{index}"),
            unready.as_deref(),
        )
        .await;
        let request = json!({"serviceArn": service_arn, "testTemplateArn": arn});

        let (status, body) = create_test(&router, request.clone()).await;
        assert_refusal(
            case,
            status,
            &body,
            400,
            "ValidationException",
            MULTI_AZ_RTO_REQUIRED_MESSAGE,
        );

        match unready {
            None => {
                let ready = create_policy(
                    &router,
                    case,
                    "AttachedPolicy",
                    &json!({"multiAz": {"rtoInMinutes": 40}}),
                )
                .await;
                let (status, body) = call(
                    &router,
                    "POST",
                    UPDATE_SERVICE,
                    Some(json!({"serviceArn": service_arn, "policyArn": ready})),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: attaching the policy expected HTTP 200, got {status} {body:?}"
                );
            }
            Some(policy_arn) => {
                let (status, body) = call(
                    &router,
                    "POST",
                    UPDATE_POLICY,
                    Some(json!({
                        "policyArn": policy_arn,
                        "multiAz": {"rtoInMinutes": 15, "rpoInMinutes": 5},
                    })),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: editing the policy expected HTTP 200, got {status} {body:?}"
                );
            }
        }

        let (status, answered) = create_test(&router, request).await;
        let created = test_of(case, status, &answered);
        let test_id = created["testId"].as_str().expect("a minted testId");
        let (status, read) = get_test(&router, &service_arn, test_id).await;
        assert_eq!(
            test_of(case, status, &read),
            created,
            "case {case:?}: the create that was refused before must now read back"
        );
    }
}

/// One row of the configuration table: the optional members a `CreateTest` request carries
/// beside the two references, for the template the row names.
struct ConfigurationRow {
    case: &'static str,
    template: &'static str,
    configuration: Value,
}

/// The configuration table: rows differ along which optional members the request states —
/// none at all, each logging destination, the stop-condition sources the model publishes,
/// an execution role in both forms its pattern admits, and parameter values.
///
/// SOURCE of the member names and the values they admit:
/// `smithy_query(query="closure", operation="CreateTest")` — `StopConditionSource` is an enum
/// of exactly `aws:cloudwatch:alarm` and `none`, `IamRoleName` matches
/// `^([A-Za-z0-9_+=,.@\-]+/)*[A-Za-z0-9_+=,.@\-]+$` (so a path-prefixed name is admitted),
/// and `TestParameters` is a map of `len ..20` whose values are lists of `len ..10`. Which
/// parameter names a row may state is the configured template's own schema, read through
/// `GetTestTemplate`.
fn configuration_rows() -> Vec<ConfigurationRow> {
    vec![
        ConfigurationRow {
            case: "no optional member at all",
            template: AZ_RECOVERY_TEMPLATE,
            configuration: json!({}),
        },
        ConfigurationRow {
            case: "an S3 logging destination and a plain role name",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            configuration: json!({
                "loggingConfiguration": {"s3BucketName": "resilience-test-logs"},
                "roleName": "ResilienceHubTestRole",
                "parameters": {"region": ["us-east-1"]},
            }),
        },
        ConfigurationRow {
            case: "a CloudWatch logging destination, a path-prefixed role and stop conditions",
            template: MULTI_REGION_ISOLATION_TEMPLATE,
            configuration: json!({
                "loggingConfiguration": {
                    "cloudWatchLogGroupArn":
                        "arn:aws:logs:us-east-1:123456789012:log-group/resilience-tests",
                    "logSchemaVersion": "1",
                },
                "roleName": "service-role/ResilienceHubTestRole",
                "stopConditions": [
                    {
                        "source": "aws:cloudwatch:alarm",
                        "value": "arn:aws:cloudwatch:us-east-1:123456789012:alarm:checkout-5xx",
                    },
                    {"source": "none", "value": ""},
                ],
            }),
        },
        ConfigurationRow {
            case: "parameter values beside every other member",
            template: MULTI_REGION_RECOVERY_TEMPLATE,
            configuration: json!({
                "loggingConfiguration": {
                    "s3BucketName": "resilience-test-logs",
                    "logSchemaVersion": "2",
                },
                "roleName": "ResilienceHubTestRole",
                "stopConditions": [{"source": "none", "value": ""}],
                "parameters": {"region": ["us-east-1"], "duration": ["10"]},
            }),
        },
    ]
}

/// RULE: the created `Test` is projected from what was stored — the service's own name for
/// it, the configured template's ARN, the service it belongs to, the configuration as
/// supplied, and run counters that start at zero — and `GetTest` answers that same
/// projection.
#[tokio::test]
async fn a_configured_test_reads_back_through_get_test() {
    let router = emulator();
    let policy_arn = create_policy(
        &router,
        "round trip",
        "RoundTripPolicy",
        &json!({"multiAz": {"rtoInMinutes": 20}}),
    )
    .await;
    // Resources in two Regions, so every template's precondition is satisfied and the rows
    // differ only along the configuration they carry.
    let service_arn = create_service_in(
        &router,
        "round trip",
        "RoundTripService",
        Some(&policy_arn),
        &[REGION, "us-west-2"],
    )
    .await;

    // One service holding one test per template, so the reads below also prove the records
    // stay apart: a test is addressed by its own id within its service.
    //
    // The published name of each template, so a row that states no `roleName` can be held to
    // the default execution role that template's name resolves to.
    let template_names: std::collections::HashMap<String, String> = published_templates(&router)
        .await
        .into_iter()
        .map(|(name, arn)| (arn, name))
        .collect();
    for row in configuration_rows() {
        let case = row.case;
        let arn = template_arn(&router, row.template).await;
        let mut body = json!({"serviceArn": service_arn, "testTemplateArn": arn});
        for (member, value) in row
            .configuration
            .as_object()
            .expect("the configuration is an object")
        {
            body[member] = value.clone();
        }

        let (status, answered) = create_test(&router, body.clone()).await;
        let created = test_of(case, status, &answered);

        let test_id = created["testId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no testId in {created:?}"));
        assert!(
            !test_id.is_empty(),
            "case {case:?}: testId is modelled len 1.., got {test_id:?}"
        );
        assert_eq!(
            created["testTemplateArn"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: expected the configured template {arn}, got {created:?}"
        );
        assert_eq!(
            created["serviceArn"].as_str(),
            Some(service_arn.as_str()),
            "case {case:?}: expected the test to belong to {service_arn}, got {created:?}"
        );
        assert_eq!(
            created["name"].as_str(),
            Some(format!("Test-{test_id}").as_str()),
            "case {case:?}: expected the test to be named after its id, got {:?}",
            created["name"]
        );
        assert_eq!(
            created["totalTestRuns"].as_i64(),
            Some(0),
            "case {case:?}: nothing has run the test, got {created:?}"
        );
        assert_eq!(
            created["successfulTestRuns"].as_i64(),
            Some(0),
            "case {case:?}: nothing has run the test, got {created:?}"
        );
        assert!(
            created["creationTime"].is_number(),
            "case {case:?}: the @required creationTime is absent from {created:?}"
        );
        // Every member the request configured comes back exactly as it was supplied, and a
        // member it did not configure is not reported at all.
        for member in ["loggingConfiguration", "stopConditions", "parameters"] {
            assert_eq!(
                created[member], body[member],
                "case {case:?}: expected {member} to read back as configured, got {:?}",
                created[member]
            );
        }
        // The execution role is the exception: a test always runs under one, so a create that
        // states no `roleName` takes the configured template's default rather than reporting
        // nothing (see `test_execution_role`).
        let expected_role = match body["roleName"].as_str() {
            Some(stated) => stated.to_string(),
            None => crate::test_execution_role::default_role_name(
                template_names
                    .get(&arn)
                    .unwrap_or_else(|| panic!("case {case:?}: {arn} is not published")),
            ),
        };
        assert_eq!(
            created["roleName"].as_str(),
            Some(expected_role.as_str()),
            "case {case:?}: expected the execution role {expected_role:?}, got {:?}",
            created["roleName"]
        );

        let (status, read) = get_test(&router, &service_arn, test_id).await;
        let read_back = test_of(case, status, &read);
        assert_eq!(
            read_back, created,
            "case {case:?}: GetTest answered a different test from the create"
        );
    }
}

/// RULE: "each service has one test per template" — a second create for a template the
/// service already holds a test for is a conflict, while another template on the same
/// service, and the same template on another service, are served.
#[tokio::test]
async fn a_service_holds_one_test_per_template() {
    let router = emulator();
    let arn = template_arn(&router, AZ_RECOVERY_TEMPLATE).await;
    let other_arn = template_arn(&router, DEPENDENCY_VALIDATION_TEMPLATE).await;
    let policy_arn = create_policy(
        &router,
        "one per template",
        "OnePerTemplatePolicy",
        &json!({"multiAz": {"rtoInMinutes": 25}}),
    )
    .await;
    let first_service =
        create_service(&router, "one per template", "FirstService", Some(&policy_arn)).await;
    let second_service =
        create_service(&router, "one per template", "SecondService", Some(&policy_arn)).await;

    let (status, answered) = create_test(
        &router,
        json!({"serviceArn": first_service, "testTemplateArn": arn}),
    )
    .await;
    let created = test_of("the first test", status, &answered);
    let test_id = created["testId"].as_str().expect("a minted testId").to_string();

    // The same template again, configured differently: still the same one test per
    // template, so it is a conflict rather than a second test.
    let (status, body) = create_test(
        &router,
        json!({
            "serviceArn": first_service,
            "testTemplateArn": arn,
            "roleName": "AnotherRole",
        }),
    )
    .await;
    assert_refusal(
        "a repeat for the same template",
        status,
        &body,
        409,
        "ConflictException",
        TEST_FOR_TEMPLATE_EXISTS_MESSAGE,
    );

    // The refused repeat changed nothing: the stored test still reads back as it was
    // created, carrying no `roleName`.
    let (status, read) = get_test(&router, &first_service, &test_id).await;
    let read_back = test_of("after the conflict", status, &read);
    assert_eq!(
        read_back, created,
        "the refused repeat must leave the stored test alone, got {read_back:?}"
    );

    // Another template on the SAME service is a different test.
    let (status, answered) = create_test(
        &router,
        json!({
            "serviceArn": first_service,
            "testTemplateArn": other_arn,
            "parameters": {"region": [REGION]},
        }),
    )
    .await;
    let other = test_of("another template", status, &answered);
    assert_eq!(
        other["testTemplateArn"].as_str(),
        Some(other_arn.as_str()),
        "expected the other template {other_arn}, got {other:?}"
    );
    assert_ne!(
        other["testId"], created["testId"],
        "two tests of one service carry different ids, got {other:?}"
    );

    // The SAME template on another service is a different test too: the one-per-template
    // rule is per service.
    let (status, answered) = create_test(
        &router,
        json!({"serviceArn": second_service, "testTemplateArn": arn}),
    )
    .await;
    let elsewhere = test_of("the same template on another service", status, &answered);
    assert_eq!(
        elsewhere["testTemplateArn"].as_str(),
        Some(arn.as_str()),
        "expected the configured template {arn}, got {elsewhere:?}"
    );
    assert_eq!(
        elsewhere["serviceArn"].as_str(),
        Some(second_service.as_str()),
        "expected the test to belong to {second_service}, got {elsewhere:?}"
    );
}

/// RULE: every reference is resolved against the store before anything is written, and a
/// value of the modelled form that names nothing stored is refused
/// `ResourceNotFoundException`, in the wording that error class carries.
#[tokio::test]
async fn references_that_name_nothing_are_refused() {
    let router = emulator();
    let arn = template_arn(&router, AZ_RECOVERY_TEMPLATE).await;
    let policy_arn = create_policy(
        &router,
        "unresolved references",
        "UnresolvedPolicy",
        &json!({"multiAz": {"rtoInMinutes": 35}}),
    )
    .await;
    let service_arn = create_service(
        &router,
        "unresolved references",
        "UnresolvedService",
        Some(&policy_arn),
    )
    .await;
    let (status, answered) = create_test(
        &router,
        json!({"serviceArn": service_arn, "testTemplateArn": arn}),
    )
    .await;
    let created = test_of("the stored test", status, &answered);
    let test_id = created["testId"].as_str().expect("a minted testId").to_string();

    // (case, the call, the resourceType the refusal reports, the sentence it carries)
    let rows: Vec<(&str, (u16, Value), &str, String)> = vec![
        (
            "a create whose serviceArn names no service",
            create_test(
                &router,
                json!({
                    "serviceArn": UNSTORED_SERVICE_ARN,
                    "testTemplateArn": arn,
                }),
            )
            .await,
            "Service",
            "Service not found: service/00000000-0000-4000-8000-000000000000".to_string(),
        ),
        (
            "a create whose testTemplateArn names no published template",
            create_test(
                &router,
                json!({
                    "serviceArn": service_arn,
                    "testTemplateArn": UNPUBLISHED_TEMPLATE_ARN,
                }),
            )
            .await,
            "TestTemplate",
            TEST_TEMPLATE_DOES_NOT_EXIST_MESSAGE.to_string(),
        ),
        (
            "a read whose serviceArn names no service",
            get_test(&router, UNSTORED_SERVICE_ARN, &test_id).await,
            "Service",
            "Service not found: service/00000000-0000-4000-8000-000000000000".to_string(),
        ),
        (
            "a read whose testId names no test of the service",
            get_test(&router, &service_arn, "not-a-stored-test").await,
            "Test",
            TEST_NOT_FOUND_MESSAGE.to_string(),
        ),
    ];

    for (case, (status, body), resource_type, message) in rows {
        assert_refusal(
            case,
            status,
            &body,
            404,
            "ResourceNotFoundException",
            &message,
        );
        assert_eq!(
            body["resourceType"].as_str(),
            Some(resource_type),
            "case {case:?}: expected resourceType {resource_type:?}, got {body:?}"
        );
    }

    // None of the refusals touched the stored test, and none of them stored one.
    let (status, read) = get_test(&router, &service_arn, &test_id).await;
    let read_back = test_of("after the refusals", status, &read);
    assert_eq!(
        read_back, created,
        "a refused call must leave the store alone, got {read_back:?}"
    );
    assert_eq!(
        list_tests(&router, "after the refusals", &service_arn)
            .await
            .len(),
        1,
        "a refused create must store nothing"
    );
}
