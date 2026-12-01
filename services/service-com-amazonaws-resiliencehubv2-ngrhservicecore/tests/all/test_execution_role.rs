// SPDX-License-Identifier: CC0-1.0

//! The execution role a created test runs with, and the published descriptions of the fault
//! actions it runs: `CreateTest` -> `GetTest` / `GetTestTemplate`.
//!
//! Two rules, both read off the configured TEMPLATE:
//!
//! * `CreateTest`'s own `roleName` is OPTIONAL while a test always runs under an IAM
//!   execution role ("the name of the IAM execution role used to run the test", snapshotted
//!   onto every run of it), so a created test reports an execution role whichever way the
//!   request was written: the role the request named when it named one, and the configured
//!   template's own default — `TestRole` followed by the capability the template validates,
//!   as the template's published `name` spells it — when it named none. `GetTest` reports the
//!   same role, because the role is resolved where the test is written.
//! * A `TestAction` carries "a description of the fault action", and the actions a test runs
//!   are its template's, so each action a test and its template report carries the
//!   description the service publishes for that action.
//!
//! The suites are TABLES: the rows differ along which template is configured (so along which
//! default role applies) and along the FORM the stated role takes (a bare name, a
//! path-qualified one, one spelling every character class `IamRoleName` admits, one at the
//! modelled length ceiling), not along one recorded request.

use serde_json::{json, Value};

use crate::test_configuration::{
    create_policy, create_service_in, create_test, emulator, get_test, template_arn, test_of,
    published_templates, DEPENDENCY_VALIDATION_TEMPLATE, REGION,
};
use crate::test_parameter_contract::get_test_template;

/// A second Region, so a service created with both satisfies the Multi-Region templates'
/// precondition and the rows differ only along what the create states.
const SECOND_REGION: &str = "us-west-2";

/// The modelled ceiling on `IamRoleName`: `@length 1..576`. SOURCE: `smithy_query(query =
/// "shape", shape = "Test")`, member `roleName`.
const MAX_ROLE_NAME_LENGTH: usize = 576;

/// A service every template can be configured on: a multi-AZ RTO in force and resources in
/// two Regions, so no row below is refused for a reason other than what it states.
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
    create_service_in(router, case, name, Some(&policy_arn), &[REGION, SECOND_REGION]).await
}

/// The default execution role of the template published under `name`: `TestRole` followed by
/// the template's name read as the words it is written in, each capitalised — the rule the
/// service names a template's default execution role by, computed here from the name the
/// catalog publishes rather than from one recorded value.
pub fn default_role_name(name: &str) -> String {
    let mut role_name = String::from("TestRole");
    for word in name
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let mut characters = word.chars();
        if let Some(first) = characters.next() {
            role_name.push(first.to_ascii_uppercase());
            role_name.push_str(characters.as_str());
        }
    }
    role_name
}

/// Create a test of `template_arn` on a service of its own and answer `(serviceArn, test)`.
///
/// One service per row: "each service has one test per template", so a row cannot be refused
/// for a test another row left behind.
async fn created_test(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
    template_arn: &str,
    role_name: Option<&str>,
) -> (String, Value) {
    let service_arn = service_ready_for_every_template(router, case, name).await;
    let mut body = json!({
        "serviceArn": service_arn,
        "testTemplateArn": template_arn,
        "parameters": {"region": [REGION]},
    });
    if let Some(role_name) = role_name {
        body["roleName"] = json!(role_name);
    }
    let (status, answered) = create_test(router, body).await;
    (service_arn, test_of(case, status, &answered))
}

/// RULE: a create that states no `roleName` reports the configured template's own default
/// execution role, and a later read of that test reports the same role — for every template
/// the catalog publishes.
#[tokio::test]
async fn a_test_created_without_a_role_runs_with_its_template_default() {
    let router = emulator();

    for (index, (name, arn)) in published_templates(&router).await.into_iter().enumerate() {
        let case = format!("the {name} template, no roleName stated");
        let expected = default_role_name(&name);
        let (service_arn, created) = created_test(
            &router,
            &case,
            &format!("DefaultRole{index}"),
            &arn,
            None,
        )
        .await;

        assert_eq!(
            created["roleName"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the template's default execution role {expected:?}, got {:?}",
            created["roleName"]
        );
        assert!(
            expected.len() <= MAX_ROLE_NAME_LENGTH,
            "case {case:?}: a resolved role has to satisfy IamRoleName's ceiling of \
             {MAX_ROLE_NAME_LENGTH}, got {} characters",
            expected.len()
        );

        let test_id = created["testId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no testId in {created:?}"));
        let (status, read) = get_test(&router, &service_arn, test_id).await;
        let read_back = test_of(&case, status, &read);
        assert_eq!(
            read_back["roleName"], created["roleName"],
            "case {case:?}: GetTest reported a different execution role, got {:?}",
            read_back["roleName"]
        );
    }
}

/// The dependency-validation template's published default execution role.
///
/// SOURCE: the execution role AWS reports on a test created from that template with no
/// `roleName` of its own — which is what pins the naming rule
/// [`default_role_name`] states to the catalog's published template names.
const DEPENDENCY_VALIDATION_DEFAULT_ROLE: &str = "TestRoleDependencyValidation";

/// RULE: the default execution role of a template is named for the capability that template
/// validates — spelled out here for one published template, which the general rule above
/// derives for every row of the catalog.
#[tokio::test]
async fn a_template_default_role_is_named_for_the_template() {
    let router = emulator();
    let case = "the dependency-validation template's default execution role";
    let arn = template_arn(&router, DEPENDENCY_VALIDATION_TEMPLATE).await;
    let (_, created) = created_test(&router, case, "PublishedDefaultRole", &arn, None).await;

    assert_eq!(
        created["roleName"].as_str(),
        Some(DEPENDENCY_VALIDATION_DEFAULT_ROLE),
        "case {case:?}: expected {DEPENDENCY_VALIDATION_DEFAULT_ROLE:?}, got {:?}",
        created["roleName"]
    );
}

/// RULE: a create that STATES an execution role configures the test with exactly that role,
/// whatever form `IamRoleName` admits it in, and the read answers the same.
#[tokio::test]
async fn a_stated_execution_role_is_the_test_s_role() {
    let router = emulator();
    let arn = template_arn(&router, DEPENDENCY_VALIDATION_TEMPLATE).await;

    // The forms `IamRoleName`'s pattern admits — SOURCE: `Test$roleName`
    // (`^([A-Za-z0-9_+=,.@\-]+/)*[A-Za-z0-9_+=,.@\-]+$`, `@length 1..576`): a bare name, a
    // path-qualified one, one spelling every admitted punctuation character, the shortest
    // name the length bound allows and the longest.
    let longest = "R".repeat(MAX_ROLE_NAME_LENGTH);
    let rows: Vec<(&str, String)> = vec![
        ("a bare role name", "ServiceTestRunner".to_string()),
        (
            "a path-qualified role name",
            "resilience/testing/TestRunner".to_string(),
        ),
        (
            "every punctuation character the pattern admits",
            "test_runner+role=one,two.three@example-corp".to_string(),
        ),
        ("the shortest name the length bound allows", "r".to_string()),
        ("the longest name the length bound allows", longest),
    ];

    for (index, (case, role_name)) in rows.into_iter().enumerate() {
        let (service_arn, created) = created_test(
            &router,
            case,
            &format!("StatedRole{index}"),
            &arn,
            Some(&role_name),
        )
        .await;
        assert_eq!(
            created["roleName"].as_str(),
            Some(role_name.as_str()),
            "case {case:?}: expected the stated execution role, got {:?}",
            created["roleName"]
        );

        let test_id = created["testId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no testId in {created:?}"));
        let (status, read) = get_test(&router, &service_arn, test_id).await;
        let read_back = test_of(case, status, &read);
        assert_eq!(
            read_back["roleName"].as_str(),
            Some(role_name.as_str()),
            "case {case:?}: GetTest reported a different execution role, got {:?}",
            read_back["roleName"]
        );
    }
}

/// RULE: every fault action a template publishes carries the description of what that action
/// does, and a test created from the template reports those descriptions unchanged.
#[tokio::test]
async fn every_published_fault_action_describes_itself() {
    let router = emulator();

    for (index, (name, arn)) in published_templates(&router).await.into_iter().enumerate() {
        let case = format!("the {name} template's fault actions");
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
        for action in &declared {
            assert!(
                action["description"]
                    .as_str()
                    .is_some_and(|text| !text.is_empty()),
                "case {case:?}: every published action describes itself, got {action:?}"
            );
        }

        let (_, created) = created_test(
            &router,
            &case,
            &format!("ActionDescription{index}"),
            &arn,
            None,
        )
        .await;
        assert_eq!(
            created["actions"],
            Value::Array(declared.clone()),
            "case {case:?}: expected the template's own actions {declared:?}, got {:?}",
            created["actions"]
        );
    }
}

/// RULE: the published description of a fault action is the service's own wording for what
/// that action does — spelled out for the actions of one published template, in the order the
/// template publishes them.
///
/// SOURCE: the `actions` list AWS reports for the dependency-validation template.
#[tokio::test]
async fn the_dependency_validation_actions_carry_their_published_descriptions() {
    let router = emulator();
    let case = "the dependency-validation template's published actions";
    let arn = template_arn(&router, DEPENDENCY_VALIDATION_TEMPLATE).await;
    let (_, created) = created_test(&router, case, "PublishedActions", &arn, None).await;

    let published = json!([
        {
            "actionId": "aws:ssm:send-command",
            "description": "Drops traffic from EC2 instances to the selected dependencies.",
            "resourceType": "AWS::EC2::Instance",
        },
        {
            "actionId": "aws:ecs:task-network-packet-loss",
            "description": "Drops traffic from ECS tasks to the selected dependencies.",
            "resourceType": "AWS::ECS::Task",
        },
        {
            "actionId": "aws:eks:pod-network-packet-loss",
            "description": "Drops traffic from EKS pods to the selected dependencies.",
            "resourceType": "AWS::EKS::Pod",
        },
    ]);
    assert_eq!(
        created["actions"], published,
        "case {case:?}: expected the published fault actions {published:?}, got {:?}",
        created["actions"]
    );

    let (status, body) = get_test_template(&router, &arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading the template expected HTTP 200, got {status} {body:?}"
    );
    assert_eq!(
        body["testTemplate"]["actions"], published,
        "case {case:?}: the template reported different actions from the test it configures, \
         got {:?}",
        body["testTemplate"]["actions"]
    );
}
