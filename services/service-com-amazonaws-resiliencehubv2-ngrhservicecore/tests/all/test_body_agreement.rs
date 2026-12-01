// SPDX-License-Identifier: CC0-1.0

//! The `Test` body a create answers with is the body every later read of that test answers
//! with: `CreateTest` -> `GetTest`, and `UpdateTest` -> `GetTest`.
//!
//! `CreateTest` and `GetTest` both return the `@required` `test` -> `Test`, and a `Test` is a
//! projection of ONE stored test, so neither the members derived from the configured template
//! (`actions` — "the fault actions the test runs", each carrying "a description of the fault
//! action" the service publishes for it) nor the members resolved at the write (`roleName` —
//! "the name of the IAM execution role used to run the test", which `CreateTest`'s own input
//! leaves OPTIONAL) may differ between the create and the read, or between the test and the
//! template it was configured from.
//!
//! The suites are TABLES: the rows differ along which template is configured (so along which
//! action list and which default execution role apply) and along whether the request states
//! an execution role of its own, and — for the update suite — along which members a patch
//! states, not along one recorded request.

use serde_json::{json, Value};

use crate::test_configuration::{
    create_policy, create_service_in, create_test, emulator, get_test, published_templates,
    test_of, REGION,
};
use crate::test_parameter_contract::{get_test_template, update_test};

/// A second Region, so a service created with both satisfies the Multi-Region templates'
/// precondition and a row is never refused for a reason it does not state.
const SECOND_REGION: &str = "us-west-2";

/// A service every published template can be configured on: a multi-AZ RTO in force and
/// resources in two Regions.
async fn service_for_every_template(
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

/// Create a test of `template_arn` on a service of its own, optionally stating `role_name`,
/// and answer `(serviceArn, testId, the created body)`.
///
/// One service per row: "each service has one test per template", so a row cannot be refused
/// for a test another row left behind.
async fn created_test(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
    template_arn: &str,
    role_name: Option<&str>,
) -> (String, String, Value) {
    let service_arn = service_for_every_template(router, case, name).await;
    let mut body = json!({
        "serviceArn": service_arn,
        "testTemplateArn": template_arn,
        "parameters": {"region": [REGION]},
    });
    if let Some(role_name) = role_name {
        body["roleName"] = json!(role_name);
    }
    let (status, answered) = create_test(router, body).await;
    let created = test_of(case, status, &answered);
    let test_id = created["testId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no testId in {created:?}"))
        .to_string();
    (service_arn, test_id, created)
}

/// The `actions` list the template at `arn` publishes, read through `GetTestTemplate`.
async fn published_actions(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    arn: &str,
) -> Value {
    let (status, body) = get_test_template(router, arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: reading the template expected HTTP 200, got {status} {body:?}"
    );
    let actions = body["testTemplate"]["actions"].clone();
    let listed = actions.as_array().unwrap_or_else(|| {
        panic!(
            "case {case:?}: a template publishes the fault actions it runs, got {:?}",
            body["testTemplate"]
        )
    });
    for action in listed {
        assert!(
            action["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "case {case:?}: every published fault action describes itself, got {action:?}"
        );
    }
    actions
}

/// RULE: the whole `Test` body a create answers with is the body the later read answers with
/// — the configured template's published fault actions, descriptions and all, and the
/// execution role the test runs with, whether the request stated one or not.
#[tokio::test]
async fn the_created_test_body_is_the_body_the_read_reports() {
    let router = emulator();

    // The forms of the create this rule spans: one that leaves the OPTIONAL `roleName` out
    // (so the role is resolved for the configured template) and one that states a role of
    // its own.
    let role_forms: [(&str, Option<&str>); 2] = [
        ("no roleName stated", None),
        ("a roleName stated", Some("ServiceTestRunner")),
    ];

    for (index, (name, arn)) in published_templates(&router).await.into_iter().enumerate() {
        for (form_index, (form, role_name)) in role_forms.into_iter().enumerate() {
            let case = format!("the {name} template, {form}");
            let (service_arn, test_id, created) = created_test(
                &router,
                &case,
                &format!("Agreement{index}x{form_index}"),
                &arn,
                role_name,
            )
            .await;

            let declared = published_actions(&router, &case, &arn).await;
            assert_eq!(
                created["actions"], declared,
                "case {case:?}: expected the template's published fault actions {declared:?}, \
                 got {:?}",
                created["actions"]
            );
            assert!(
                created["roleName"]
                    .as_str()
                    .is_some_and(|role| !role.is_empty()),
                "case {case:?}: a created test reports the execution role it runs with, got {:?}",
                created["roleName"]
            );
            if let Some(stated) = role_name {
                assert_eq!(
                    created["roleName"].as_str(),
                    Some(stated),
                    "case {case:?}: expected the stated execution role, got {:?}",
                    created["roleName"]
                );
            }

            let (status, read) = get_test(&router, &service_arn, &test_id).await;
            let read_back = test_of(&case, status, &read);
            assert_eq!(
                read_back, created,
                "case {case:?}: GetTest reported a different test body, got {read_back:?}"
            );
        }
    }
}

/// RULE: an update applies the members it states and moves nothing else, so a test whose
/// execution role was RESOLVED at the create keeps reporting that role — on the update's own
/// answer and on the next read — and keeps reporting its template's published fault actions.
#[tokio::test]
async fn an_update_that_states_no_role_keeps_the_resolved_one() {
    let router = emulator();
    let (name, arn) = published_templates(&router)
        .await
        .into_iter()
        .next()
        .expect("the catalog publishes at least one template");
    let case = format!("updating a test of the {name} template");
    let (service_arn, test_id, created) =
        created_test(&router, &case, "ResolvedRoleUpdate", &arn, None).await;
    let resolved = created["roleName"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no resolved roleName in {created:?}"))
        .to_string();
    let declared = published_actions(&router, &case, &arn).await;

    // The patches this rule spans: each states some member OTHER than `roleName`, so none of
    // them says anything about the execution role.
    let patches: Vec<(&str, Value)> = vec![
        (
            "a patch that states only parameters",
            json!({"parameters": {"region": [REGION]}}),
        ),
        (
            "a patch that states only stop conditions",
            json!({"stopConditions": [{"source": "none", "value": ""}]}),
        ),
        (
            "a patch that states only a logging destination",
            json!({"loggingConfiguration": {"s3BucketName": "resilience-test-logs"}}),
        ),
    ];

    for (patch_case, patch) in patches {
        let mut body = json!({"serviceArn": service_arn, "testId": test_id});
        for (member, value) in patch.as_object().expect("the patch is an object") {
            body[member] = value.clone();
        }
        let (status, answered) = update_test(&router, body).await;
        let updated = test_of(patch_case, status, &answered);
        assert_eq!(
            updated["roleName"].as_str(),
            Some(resolved.as_str()),
            "case {patch_case:?}: expected the resolved execution role {resolved:?}, got {:?}",
            updated["roleName"]
        );
        assert_eq!(
            updated["actions"], declared,
            "case {patch_case:?}: expected the template's published fault actions {declared:?}, \
             got {:?}",
            updated["actions"]
        );

        let (status, read) = get_test(&router, &service_arn, &test_id).await;
        let read_back = test_of(patch_case, status, &read);
        assert_eq!(
            read_back, updated,
            "case {patch_case:?}: GetTest reported a different test body, got {read_back:?}"
        );
    }
}
