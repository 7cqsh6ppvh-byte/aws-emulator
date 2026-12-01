// SPDX-License-Identifier: CC0-1.0

//! What a test template DECLARES, and what that declaration refuses: `GetTestTemplate` ->
//! `CreateTest` / `UpdateTest`.
//!
//! The rule under test: the parameter values a test may be configured with are declared by
//! the test template it was created from — each parameter's name, its `ParameterType`,
//! whether it is required and how many values it accepts — so a `parameters` map that breaks
//! that declaration is refused `ValidationException` (HTTP 400), with the class of the break
//! named, and nothing of the stored test is changed by the refusal. The same declaration is
//! what `GetTestTemplate` reports, so a client can read the contract it will be held to.
//!
//! The other contract a test's configuration has to satisfy is internal to a stop condition:
//! a `StopCondition` is "a CloudWatch alarm that automatically stops a test run if it
//! breaches its threshold" with both members `@required`, so a condition whose `source` is
//! `none` names no alarm and must carry no value, while one whose source IS an alarm
//! round-trips the alarm it names.
//!
//! The suites are TABLES over the classes of break the declaration defines, driven on both
//! operations that accept a `parameters` map, and over the template schema every row is
//! validated against — read back through `GetTestTemplate` rather than written out here.

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::state::{
    PARAMETER_TYPE_INTEGER, PARAMETER_TYPE_STRING,
};

use crate::test_configuration::{
    assert_refusal, call, create_policy, create_service, create_test, emulator, get_test,
    list_tests, template_arn, test_of, AZ_RECOVERY_TEMPLATE, DEPENDENCY_VALIDATION_TEMPLATE,
    REGION, UNPUBLISHED_TEMPLATE_ARN,
};

/// The modelled routes this suite drives beside the ones `test_configuration` names.
pub const GET_TEST_TEMPLATE: &str = "/v2/get-test-template";
pub const UPDATE_TEST: &str = "/v2/update-test";

/// Read the template `resource_id` through `GetTestTemplate`.
pub async fn get_test_template(
    router: &smithy_server_runtime::MultiServiceRouter,
    arn: &str,
) -> (u16, Value) {
    call(
        router,
        "GET",
        &format!("{GET_TEST_TEMPLATE}?testTemplateArn={arn}"),
        None,
    )
    .await
}

pub async fn update_test(
    router: &smithy_server_runtime::MultiServiceRouter,
    body: Value,
) -> (u16, Value) {
    call(router, "POST", UPDATE_TEST, Some(body)).await
}

/// A service whose state satisfies every template precondition, plus a test created on
/// `template` carrying `parameters`.
async fn service_with_test(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
    template: &str,
    configuration: Value,
) -> (String, String) {
    let arn = template_arn(router, template).await;
    let policy_arn = create_policy(
        router,
        case,
        &format!("{name}Policy"),
        &json!({"multiAz": {"rtoInMinutes": 15}}),
    )
    .await;
    let service_arn = create_service(router, case, name, Some(&policy_arn)).await;
    let mut body = json!({"serviceArn": service_arn, "testTemplateArn": arn});
    for (member, value) in configuration
        .as_object()
        .expect("the configuration is an object")
    {
        body[member] = value.clone();
    }
    let (status, answered) = create_test(router, body).await;
    let created = test_of(case, status, &answered);
    let test_id = created["testId"]
        .as_str()
        .expect("a minted testId")
        .to_string();
    (service_arn, test_id)
}

/// One declared parameter as a template reports it: its name, its `ParameterType` and
/// whether it is required.
type DeclaredParameter = (&'static str, &'static str, bool);

/// One row of the schema table: the template, and the parameters it must declare.
type SchemaRow = (&'static str, &'static str, Vec<DeclaredParameter>);

/// RULE: a template reports the parameter schema a test configured from it is held to — a
/// name, a type, a required flag and a value ceiling per parameter — and an ARN naming no
/// published template is refused rather than answered with a template.
#[tokio::test]
async fn a_template_reports_the_parameter_schema_it_enforces() {
    let router = emulator();

    // (case, the template's catalog id, the parameters it must declare as
    // (name, type, required))
    //
    // SOURCE of the dependency-validation row: the schema AWS publishes for that template —
    // `region` is its one required parameter, `duration` an integer and `dependencies` a
    // list.
    let rows: Vec<SchemaRow> = vec![
        (
            "dependency validation",
            DEPENDENCY_VALIDATION_TEMPLATE,
            vec![
                ("dependencies", "STRING_LIST", false),
                ("duration", PARAMETER_TYPE_INTEGER, false),
                ("region", PARAMETER_TYPE_STRING, true),
            ],
        ),
        (
            "Availability Zone recovery",
            AZ_RECOVERY_TEMPLATE,
            vec![
                ("availabilityZone", PARAMETER_TYPE_STRING, false),
                ("duration", PARAMETER_TYPE_INTEGER, false),
                ("region", PARAMETER_TYPE_STRING, false),
            ],
        ),
    ];

    for (case, resource_id, expected) in rows {
        let arn = template_arn(&router, resource_id).await;
        let (status, body) = get_test_template(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body:?}"
        );
        let template = &body["testTemplate"];
        assert_eq!(
            template["testTemplateArn"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: expected the ARN that was read, got {template:?}"
        );
        assert!(
            template["name"].as_str().is_some_and(|name| !name.is_empty()),
            "case {case:?}: name is @required on TestTemplate, got {template:?}"
        );
        let declared = template["parameters"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no parameters in {template:?}"));
        let reported: Vec<(String, String, bool)> = declared
            .iter()
            .map(|parameter| {
                (
                    parameter["name"].as_str().unwrap_or_default().to_string(),
                    parameter["type"].as_str().unwrap_or_default().to_string(),
                    parameter["required"].as_bool().unwrap_or(false),
                )
            })
            .collect();
        let wanted: Vec<(String, String, bool)> = expected
            .iter()
            .map(|(name, kind, required)| (name.to_string(), kind.to_string(), *required))
            .collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the published parameter schema, got {declared:?}"
        );
        assert_eq!(
            declared
                .iter()
                .filter(|parameter| parameter["required"].as_bool() == Some(true))
                .count(),
            expected.iter().filter(|(_, _, required)| *required).count(),
            "case {case:?}: expected exactly the required parameters the schema declares, got \
             {declared:?}"
        );
    }

    let (status, body) = get_test_template(&router, UNPUBLISHED_TEMPLATE_ARN).await;
    assert_refusal(
        "an ARN naming no published template",
        status,
        &body,
        404,
        "ResourceNotFoundException",
        "Test template not found: aws-not-published",
    );
}

/// One row of the parameter table: a map that breaks the declaration, and the sentence the
/// break is refused with.
struct ParameterRow {
    case: &'static str,
    parameters: Value,
    message: &'static str,
}

/// The parameter table: rows differ along the CLASS of break — a value whose type is not the
/// parameter's, a key the template does not declare at all, more values than a parameter
/// accepts, and a required parameter left out — each on the dependency-validation template,
/// whose schema the suite above reads back.
fn parameter_rows() -> Vec<ParameterRow> {
    vec![
        ParameterRow {
            case: "a non-integer value for an integer parameter",
            parameters: json!({"region": [REGION], "duration": ["fifteen"]}),
            message: "Parameter 'duration' must be a valid integer.",
        },
        ParameterRow {
            case: "an integer parameter carrying a decimal",
            parameters: json!({"region": [REGION], "duration": ["15.5"]}),
            message: "Parameter 'duration' must be a valid integer.",
        },
        ParameterRow {
            case: "a parameter the template does not declare",
            parameters: json!({"region": [REGION], "intensity": ["1"]}),
            message: "Unknown parameter provided. Valid parameters for this template: \
                      dependencies, duration, region.",
        },
        ParameterRow {
            case: "only a parameter the template does not declare",
            parameters: json!({"availabilityZone": ["us-east-1a"]}),
            message: "Unknown parameter provided. Valid parameters for this template: \
                      dependencies, duration, region.",
        },
        ParameterRow {
            case: "two values for a single-valued parameter",
            parameters: json!({"region": [REGION, "us-west-2"]}),
            message: "Parameter 'region' exceeds maximum of 1 values.",
        },
        ParameterRow {
            case: "three values for a single-valued parameter",
            parameters: json!({"duration": ["5", "10", "15"]}),
            message: "Parameter 'duration' exceeds maximum of 1 values.",
        },
        ParameterRow {
            case: "the required parameter left out",
            parameters: json!({"duration": ["15"]}),
            message: "The 'region' parameter is required.",
        },
        ParameterRow {
            case: "an empty map, which leaves the required parameter out",
            parameters: json!({}),
            message: "The 'region' parameter is required.",
        },
    ]
}

/// RULE: a `parameters` map that breaks the configured template's declaration is refused
/// `ValidationException` naming the class of the break — on the create as much as on the
/// update — and a refused update leaves the stored parameter map exactly as it was.
#[tokio::test]
async fn a_parameter_map_is_held_to_the_templates_declaration() {
    let router = emulator();
    let arn = template_arn(&router, DEPENDENCY_VALIDATION_TEMPLATE).await;
    let stored = json!({"region": [REGION], "duration": ["15"], "dependencies": ["payments"]});
    let (service_arn, test_id) = service_with_test(
        &router,
        "the parameter contract",
        "ParameterService",
        DEPENDENCY_VALIDATION_TEMPLATE,
        json!({"parameters": stored}),
    )
    .await;
    let unconfigured_service = create_service(
        &router,
        "the parameter contract",
        "UnconfiguredService",
        None,
    )
    .await;

    for row in parameter_rows() {
        let case = row.case;

        // The update path: refused, and the stored map untouched.
        let (status, body) = update_test(
            &router,
            json!({
                "serviceArn": service_arn,
                "testId": test_id,
                "parameters": row.parameters,
            }),
        )
        .await;
        assert_refusal(
            case,
            status,
            &body,
            400,
            "ValidationException",
            row.message,
        );
        let (status, read) = get_test(&router, &service_arn, &test_id).await;
        let read_back = test_of(case, status, &read);
        assert_eq!(
            read_back["parameters"], stored,
            "case {case:?}: a refused update must leave the stored parameters alone, got {:?}",
            read_back["parameters"]
        );

        // The create path: the same declaration, the same refusal, and nothing stored.
        let (status, body) = create_test(
            &router,
            json!({
                "serviceArn": unconfigured_service,
                "testTemplateArn": arn,
                "parameters": row.parameters,
            }),
        )
        .await;
        assert_refusal(
            case,
            status,
            &body,
            400,
            "ValidationException",
            row.message,
        );
        assert!(
            list_tests(&router, case, &unconfigured_service)
                .await
                .is_empty(),
            "case {case:?}: a refused create must store nothing"
        );
    }
}

/// RULE: a present `parameters` map REPLACES the stored one wholesale, while an update that
/// states none leaves it where it is and applies only the members it does state.
#[tokio::test]
async fn an_update_replaces_the_parameter_map_only_when_it_states_one() {
    let router = emulator();
    let (service_arn, test_id) = service_with_test(
        &router,
        "replace or keep",
        "ReplaceService",
        DEPENDENCY_VALIDATION_TEMPLATE,
        json!({
            "roleName": "FirstRole",
            "parameters": {
                "region": [REGION],
                "duration": ["15"],
                "dependencies": ["payments", "catalog"],
            },
        }),
    )
    .await;

    // (case, the update, the parameter map the test must then carry, the role it must carry)
    let rows: Vec<(&str, Value, Value, &str)> = vec![
        (
            "a map that drops a key",
            json!({"parameters": {"region": [REGION], "duration": ["20"]}}),
            json!({"region": [REGION], "duration": ["20"]}),
            "FirstRole",
        ),
        (
            "a map that adds a key back",
            json!({"parameters": {
                "region": [REGION],
                "duration": ["20"],
                "dependencies": ["catalog"],
            }}),
            json!({"region": [REGION], "duration": ["20"], "dependencies": ["catalog"]}),
            "FirstRole",
        ),
        (
            "no parameters at all, only a role",
            json!({"roleName": "SecondRole"}),
            json!({"region": [REGION], "duration": ["20"], "dependencies": ["catalog"]}),
            "SecondRole",
        ),
        (
            "the smallest map the declaration admits",
            json!({"parameters": {"region": [REGION]}}),
            json!({"region": [REGION]}),
            "SecondRole",
        ),
    ];

    for (case, patch, expected_parameters, expected_role) in rows {
        let mut body = json!({"serviceArn": service_arn, "testId": test_id});
        for (member, value) in patch.as_object().expect("the patch is an object") {
            body[member] = value.clone();
        }
        let (status, answered) = update_test(&router, body).await;
        let updated = test_of(case, status, &answered);
        assert_eq!(
            updated["parameters"], expected_parameters,
            "case {case:?}: unexpected parameter map {:?}",
            updated["parameters"]
        );
        assert_eq!(
            updated["roleName"].as_str(),
            Some(expected_role),
            "case {case:?}: unexpected roleName {:?}",
            updated["roleName"]
        );

        // The update is observable through the reader, and nothing else about the test moved.
        let (status, read) = get_test(&router, &service_arn, &test_id).await;
        let read_back = test_of(case, status, &read);
        assert_eq!(
            read_back, updated,
            "case {case:?}: GetTest answered a different test from the update"
        );
        assert_eq!(
            read_back["name"].as_str(),
            Some(format!("Test-{test_id}").as_str()),
            "case {case:?}: an update does not rename the test, got {:?}",
            read_back["name"]
        );
    }
}

/// RULE: a stop condition whose `source` is `none` carries no value; one that names an alarm
/// round-trips the alarm, and a refused update leaves the stored conditions intact.
#[tokio::test]
async fn a_stop_condition_with_no_source_carries_no_value() {
    let router = emulator();
    let alarm = "arn:aws:cloudwatch:us-east-1:123456789012:alarm:checkout-5xx";
    let configured = json!([{"source": "aws:cloudwatch:alarm", "value": alarm}]);
    let (service_arn, test_id) = service_with_test(
        &router,
        "stop conditions",
        "StopConditionService",
        AZ_RECOVERY_TEMPLATE,
        json!({"stopConditions": configured}),
    )
    .await;

    // (case, the stopConditions the update states, the list the test must carry afterwards,
    //  the refusal sentence or None)
    let rows: Vec<(&str, Value, Value, Option<&str>)> = vec![
        (
            "source none carrying a value",
            json!([{"source": "none", "value": "stop"}]),
            configured.clone(),
            Some("Stop condition with source 'none' must not have a value."),
        ),
        (
            "source none carrying a value beside a valid alarm condition",
            json!([
                {"source": "aws:cloudwatch:alarm", "value": alarm},
                {"source": "none", "value": "   "},
            ]),
            configured.clone(),
            Some("Stop condition with source 'none' must not have a value."),
        ),
        (
            "source none with the empty value",
            json!([{"source": "none", "value": ""}]),
            json!([{"source": "none", "value": ""}]),
            None,
        ),
        (
            "an alarm condition, which round-trips the alarm it names",
            json!([{"source": "aws:cloudwatch:alarm", "value": alarm}]),
            json!([{"source": "aws:cloudwatch:alarm", "value": alarm}]),
            None,
        ),
        (
            "the empty list, which clears the conditions",
            json!([]),
            json!([]),
            None,
        ),
    ];

    for (case, stop_conditions, expected, refusal) in rows {
        let (status, body) = update_test(
            &router,
            json!({
                "serviceArn": service_arn,
                "testId": test_id,
                "stopConditions": stop_conditions,
            }),
        )
        .await;
        match refusal {
            Some(message) => {
                assert_refusal(case, status, &body, 400, "ValidationException", message);
            }
            None => {
                let updated = test_of(case, status, &body);
                assert_eq!(
                    updated["stopConditions"], expected,
                    "case {case:?}: unexpected stop conditions {:?}",
                    updated["stopConditions"]
                );
            }
        }
        let (status, read) = get_test(&router, &service_arn, &test_id).await;
        let read_back = test_of(case, status, &read);
        assert_eq!(
            read_back["stopConditions"], expected,
            "case {case:?}: expected the stored stop conditions {expected:?}, got {:?}",
            read_back["stopConditions"]
        );
    }

    // The same contract on the create path: nothing is stored for a configuration a test run
    // could not act on.
    let arn = template_arn(&router, DEPENDENCY_VALIDATION_TEMPLATE).await;
    let (status, body) = create_test(
        &router,
        json!({
            "serviceArn": service_arn,
            "testTemplateArn": arn,
            "parameters": {"region": [REGION]},
            "stopConditions": [{"source": "none", "value": "stop"}],
        }),
    )
    .await;
    assert_refusal(
        "a create whose stop condition contradicts itself",
        status,
        &body,
        400,
        "ValidationException",
        "Stop condition with source 'none' must not have a value.",
    );
    assert_eq!(
        list_tests(&router, "after the refused create", &service_arn)
            .await
            .len(),
        1,
        "the refused create must store nothing"
    );
}

/// RULE: an update is addressed by the (`testId`, `serviceArn`) pair, so a pair naming no
/// stored test is refused `ResourceNotFoundException` and nothing is written.
#[tokio::test]
async fn an_update_of_nothing_is_refused() {
    let router = emulator();
    let (service_arn, test_id) = service_with_test(
        &router,
        "update of nothing",
        "UpdateTargetService",
        AZ_RECOVERY_TEMPLATE,
        json!({}),
    )
    .await;
    let other_service = create_service(&router, "update of nothing", "OtherService", None).await;
    // The test as it stands BEFORE any refused update, so what the read after them answers is
    // compared against everything that was stored rather than against one member's absence.
    let (status, before) = get_test(&router, &service_arn, &test_id).await;
    let before = test_of("before the refused updates", status, &before);

    // (case, the pair the update addresses, the resourceType the refusal reports)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a testId that names no test of the service",
            json!({"serviceArn": service_arn, "testId": "not-a-stored-test"}),
            "Test",
        ),
        (
            "a test of another service",
            json!({"serviceArn": other_service, "testId": test_id}),
            "Test",
        ),
        (
            "a serviceArn that names no service",
            json!({
                "serviceArn": crate::test_configuration::UNSTORED_SERVICE_ARN,
                "testId": test_id,
            }),
            "Service",
        ),
    ];

    for (case, address, resource_type) in rows {
        let mut body = address.clone();
        body["roleName"] = json!("RoleFromARefusedUpdate");
        let (status, answered) = update_test(&router, body).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} {answered:?}"
        );
        assert_eq!(
            answered["resourceType"].as_str(),
            Some(resource_type),
            "case {case:?}: expected resourceType {resource_type:?}, got {answered:?}"
        );
    }

    // None of the refused updates applied its `roleName`.
    let (status, read) = get_test(&router, &service_arn, &test_id).await;
    let read_back = test_of("after the refused updates", status, &read);
    assert_eq!(
        read_back, before,
        "a refused update must change nothing, got {read_back:?}"
    );
}
