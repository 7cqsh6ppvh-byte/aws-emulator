// SPDX-License-Identifier: CC0-1.0

//! What a CREATE of a test states, and what the created test reports back: `CreateTest` ->
//! `GetTest` / `GetTestTemplate`.
//!
//! Two rules, both read off the configured TEMPLATE:
//!
//! * A create states the test's WHOLE configuration, so a parameter the template declares
//!   required is missing whether the request leaves the key out of its `parameters` map,
//!   states the empty map, or states no map at all — each is refused `ValidationException`
//!   (HTTP 400) naming that parameter, and nothing is stored. A template that declares no
//!   required parameter is served a create that states no map. (An UPDATE is a patch of a
//!   configuration that already exists, which is why an absent map there keeps the stored
//!   one — see `test_parameter_contract`.)
//! * The fault actions a test runs are the actions of the template it was created from, so a
//!   created test reports exactly the `actions` list that template's own read declares, and
//!   `GetTest` answers the same.
//!
//! The suites are TABLES: the rows differ along which template is configured (so along which
//! parameter schema the create is held to) and along the FORM the missing configuration takes
//! (an omitted key, an empty map, no map at all), not along one recorded request.

use serde_json::{json, Value};

use crate::test_configuration::{
    assert_refusal, create_policy, create_service_in, create_test, emulator, get_test, list_tests,
    published_templates, template_arn, test_of, AZ_RECOVERY_TEMPLATE,
    DEPENDENCY_VALIDATION_TEMPLATE, MULTI_REGION_ISOLATION_TEMPLATE,
    MULTI_REGION_RECOVERY_TEMPLATE, REGION,
};
use crate::test_parameter_contract::get_test_template;

/// A second Region, so a service created with both satisfies the Multi-Region templates'
/// precondition and the rows differ only along what the create states.
const SECOND_REGION: &str = "us-west-2";

/// A service every template can be configured on: a multi-AZ RTO in force and resources in
/// two Regions, so no row below is refused for a reason other than its configuration.
async fn service_ready_for_every_template(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let policy_arn = create_policy(
        router,
        case,
        &format!("{name}Policy"),
        &json!({"multiAz": {"rtoInMinutes": 15}}),
    )
    .await;
    create_service_in(
        router,
        case,
        name,
        Some(&policy_arn),
        &[REGION, SECOND_REGION],
    )
    .await
}

/// One row of the completeness table: the template configured, the `parameters` member the
/// create states (`None` for a request that states none at all), and the sentence the create
/// is refused with, or `None` for a create the service serves.
struct CompletenessRow {
    case: &'static str,
    template: &'static str,
    parameters: Option<Value>,
    refusal: Option<&'static str>,
}

/// The completeness table.
///
/// SOURCE of which parameter each template requires: the schema the template itself reports
/// through `GetTestTemplate`, read back in [`every_declared_required_parameter_is_demanded`]
/// rather than asserted from memory here — `region` is the dependency-validation template's
/// one required parameter, and the other three templates declare none.
fn completeness_rows() -> Vec<CompletenessRow> {
    vec![
        CompletenessRow {
            case: "no parameters member at all, for a template that requires one",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            parameters: None,
            refusal: Some("The 'region' parameter is required."),
        },
        CompletenessRow {
            case: "the empty map, for a template that requires a parameter",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            parameters: Some(json!({})),
            refusal: Some("The 'region' parameter is required."),
        },
        CompletenessRow {
            case: "a map carrying only an optional integer parameter",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            parameters: Some(json!({"duration": ["15"]})),
            refusal: Some("The 'region' parameter is required."),
        },
        CompletenessRow {
            case: "a map carrying only an optional list parameter",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            parameters: Some(json!({"dependencies": ["payments", "catalog"]})),
            refusal: Some("The 'region' parameter is required."),
        },
        CompletenessRow {
            case: "the required parameter supplied beside the optional ones",
            template: DEPENDENCY_VALIDATION_TEMPLATE,
            parameters: Some(json!({"region": [REGION], "duration": ["15"]})),
            refusal: None,
        },
        CompletenessRow {
            case: "no parameters member at all, for a template that requires none",
            template: AZ_RECOVERY_TEMPLATE,
            parameters: None,
            refusal: None,
        },
        CompletenessRow {
            case: "the empty map, for a template that requires none",
            template: MULTI_REGION_ISOLATION_TEMPLATE,
            parameters: Some(json!({})),
            refusal: None,
        },
        CompletenessRow {
            case: "a map carrying one optional parameter, for a template that requires none",
            template: MULTI_REGION_RECOVERY_TEMPLATE,
            parameters: Some(json!({"duration": ["20"]})),
            refusal: None,
        },
    ]
}

/// RULE: a create states the whole configuration of the test, so a parameter the configured
/// template declares required is missing from a map that leaves the key out, from the empty
/// map and from a request that states no map at all alike — each refused `ValidationException`
/// naming that parameter, with nothing stored — while a template that declares no required
/// parameter is served a create that states no map.
#[tokio::test]
async fn a_create_states_the_whole_configuration_of_the_test() {
    let router = emulator();

    for (index, row) in completeness_rows().into_iter().enumerate() {
        let case = row.case;
        let arn = template_arn(&router, row.template).await;
        // One service per row: the one-test-per-template rule is another suite's subject, so
        // no row can be refused for a test an earlier row left behind.
        let service_arn =
            service_ready_for_every_template(&router, case, &format!("Completeness{index}")).await;

        let mut body = json!({"serviceArn": service_arn, "testTemplateArn": arn});
        if let Some(parameters) = row.parameters.as_ref() {
            body["parameters"] = parameters.clone();
        }
        let (status, answered) = create_test(&router, body).await;

        match row.refusal {
            Some(message) => {
                assert_refusal(case, status, &answered, 400, "ValidationException", message);
                assert!(
                    list_tests(&router, case, &service_arn).await.is_empty(),
                    "case {case:?}: a refused create must store nothing, got {:?}",
                    list_tests(&router, case, &service_arn).await
                );
            }
            None => {
                let created = test_of(case, status, &answered);
                let test_id = created["testId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no testId in {created:?}"));
                let (status, read) = get_test(&router, &service_arn, test_id).await;
                let read_back = test_of(case, status, &read);
                assert_eq!(
                    read_back, created,
                    "case {case:?}: GetTest answered a different test from the create"
                );
                assert_eq!(
                    list_tests(&router, case, &service_arn).await.len(),
                    1,
                    "case {case:?}: the served create must leave exactly one test on the service"
                );
            }
        }
    }
}

/// RULE: a template's declared required parameters are exactly the ones a create is held to —
/// read off the template itself, so the demand cannot drift from the published schema.
#[tokio::test]
async fn every_declared_required_parameter_is_demanded() {
    let router = emulator();

    for (index, (name, arn)) in published_templates(&router).await.into_iter().enumerate() {
        let case = format!("the {name} template");
        let (status, body) = get_test_template(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body:?}"
        );
        let declared = body["testTemplate"]["parameters"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let required: Vec<String> = declared
            .iter()
            .filter(|parameter| parameter["required"].as_bool() == Some(true))
            .map(|parameter| {
                parameter["name"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: no name in {parameter:?}"))
                    .to_string()
            })
            .collect();

        let service_arn =
            service_ready_for_every_template(&router, &case, &format!("Demanded{index}")).await;
        // The create that states NO parameters at all: served when the template requires
        // nothing, refused naming the first required parameter when it requires any.
        let (status, answered) = create_test(
            &router,
            json!({"serviceArn": service_arn, "testTemplateArn": arn}),
        )
        .await;
        match required.first() {
            None => {
                test_of(&case, status, &answered);
            }
            Some(first) => {
                assert_refusal(
                    &case,
                    status,
                    &answered,
                    400,
                    "ValidationException",
                    &format!("The '{first}' parameter is required."),
                );
            }
        }

        // The same create with every required parameter supplied is served — on a service of
        // its own, so "each service has one test per template" cannot answer it instead.
        let supplied_on =
            service_ready_for_every_template(&router, &case, &format!("Supplied{index}")).await;
        let mut parameters = json!({});
        for parameter in &required {
            parameters[parameter] = json!([REGION]);
        }
        let (status, answered) = create_test(
            &router,
            json!({
                "serviceArn": supplied_on,
                "testTemplateArn": arn,
                "parameters": parameters,
            }),
        )
        .await;
        let created = test_of(&case, status, &answered);
        for parameter in &required {
            assert_eq!(
                created["parameters"][parameter],
                json!([REGION]),
                "case {case:?}: expected the supplied value for {parameter:?}, got {:?}",
                created["parameters"]
            );
        }
    }
}

/// RULE: the fault actions a test runs are the actions of the template it was created from,
/// so a created test reports the template's own `actions` list — each entry carrying the
/// `@required` `actionId` and `resourceType` — and `GetTest` answers the same list.
#[tokio::test]
async fn a_test_reports_the_fault_actions_of_its_template() {
    let router = emulator();
    let service_arn = service_ready_for_every_template(&router, "fault actions", "ActionService")
        .await;

    for (name, arn) in published_templates(&router).await {
        let case = format!("the {name} template");
        let (status, body) = get_test_template(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} {body:?}"
        );
        let declared = body["testTemplate"]["actions"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a template publishes the fault actions it runs, got {:?}",
                    body["testTemplate"]
                )
            })
            .clone();
        assert!(
            !declared.is_empty(),
            "case {case:?}: a template runs at least one fault action, got {declared:?}"
        );
        for action in &declared {
            assert!(
                action["actionId"].as_str().is_some_and(|id| !id.is_empty()),
                "case {case:?}: actionId is @required on TestAction, got {action:?}"
            );
            assert!(
                action["resourceType"]
                    .as_str()
                    .is_some_and(|kind| !kind.is_empty()),
                "case {case:?}: resourceType is @required on TestAction, got {action:?}"
            );
        }

        let (status, answered) = create_test(
            &router,
            json!({
                "serviceArn": service_arn,
                "testTemplateArn": arn,
                "parameters": {"region": [REGION]},
            }),
        )
        .await;
        let created = test_of(&case, status, &answered);
        assert_eq!(
            created["actions"],
            Value::Array(declared.clone()),
            "case {case:?}: expected the template's own fault actions {declared:?}, got {:?}",
            created["actions"]
        );

        let test_id = created["testId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no testId in {created:?}"));
        let (status, read) = get_test(&router, &service_arn, test_id).await;
        let read_back = test_of(&case, status, &read);
        assert_eq!(
            read_back["actions"],
            Value::Array(declared),
            "case {case:?}: GetTest reported different fault actions, got {:?}",
            read_back["actions"]
        );
    }

    // The dependency-validation template's published actions, by id: the fault actions AWS
    // reports for that template, in the order it publishes them. SOURCE: the recorded
    // `CreateTest` response for this template.
    let arn = template_arn(&router, DEPENDENCY_VALIDATION_TEMPLATE).await;
    let (status, body) = get_test_template(&router, &arn).await;
    assert_eq!(
        status, 200,
        "reading the dependency-validation template expected HTTP 200, got {status} {body:?}"
    );
    let ids: Vec<&str> = body["testTemplate"]["actions"]
        .as_array()
        .expect("the template publishes its fault actions")
        .iter()
        .map(|action| action["actionId"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        ids,
        vec![
            "aws:ssm:send-command",
            "aws:ecs:task-network-packet-loss",
            "aws:eks:pod-network-packet-loss",
        ],
        "expected the published fault actions of the dependency-validation template, got {ids:?}"
    );
}
