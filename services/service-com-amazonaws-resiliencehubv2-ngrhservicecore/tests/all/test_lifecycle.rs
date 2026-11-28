// SPDX-License-Identifier: CC0-1.0

//! The life of a test on a service: `CreateTest` -> `ListTests` -> `DeleteTest` ->
//! `CreateTest` again.
//!
//! The rule under test: a test is a record of its service, addressed by the `testId` it was
//! minted with, and every operation over it reads that one record — so a listing reports
//! exactly the tests the service holds, in the order they were created; a delete removes one
//! and frees the service's one test for that template, so the template can be configured
//! again and the new test carries an id of its own; and after the delete the pair that
//! addressed the removed test names nothing, which is the same refusal a pair that never
//! named a test gets.
//!
//! The suites are TABLES over how many tests a service holds and over which of them is
//! removed, not one recorded request.

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::state::TEST_NOT_FOUND_MESSAGE;

use crate::test_configuration::{
    assert_refusal, call, create_policy, create_service_in, create_test, emulator, get_test,
    list_tests, template_arn, test_of, AZ_RECOVERY_TEMPLATE, DEPENDENCY_VALIDATION_TEMPLATE,
    MULTI_REGION_ISOLATION_TEMPLATE, MULTI_REGION_RECOVERY_TEMPLATE, REGION,
    UNSTORED_SERVICE_ARN,
};

/// The modelled route this suite drives beside the ones `test_configuration` names.
pub const DELETE_TEST: &str = "/v2/delete-test";

pub async fn delete_test(
    router: &smithy_server_runtime::MultiServiceRouter,
    service_arn: &str,
    test_id: &str,
) -> (u16, Value) {
    call(
        router,
        "POST",
        DELETE_TEST,
        Some(json!({"serviceArn": service_arn, "testId": test_id})),
    )
    .await
}

/// A service in two Regions with a multi-AZ RTO in force, so every template in the catalog
/// can be configured on it.
async fn ready_service(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let policy_arn = create_policy(
        router,
        case,
        &format!("{name}Policy"),
        &json!({"multiAz": {"rtoInMinutes": 30}}),
    )
    .await;
    create_service_in(
        router,
        case,
        name,
        Some(&policy_arn),
        &[REGION, "us-west-2"],
    )
    .await
}

/// Configure `template` on `service_arn` and answer the minted `testId`.
async fn configure(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    service_arn: &str,
    template: &str,
) -> String {
    let arn = template_arn(router, template).await;
    let mut body = json!({"serviceArn": service_arn, "testTemplateArn": arn});
    if template == DEPENDENCY_VALIDATION_TEMPLATE {
        // The template declares `region` as a required parameter, so a create for it states
        // one; the other templates in the catalog require none.
        body["parameters"] = json!({"region": [REGION]});
    }
    let (status, answered) = create_test(router, body).await;
    test_of(case, status, &answered)["testId"]
        .as_str()
        .expect("a minted testId")
        .to_string()
}

/// RULE: a listing reports exactly the tests the service holds, in creation order, and a
/// `serviceArn` naming no service is refused rather than answered with an empty page.
#[tokio::test]
async fn a_listing_reports_exactly_the_tests_the_service_holds() {
    let router = emulator();
    let service_arn = ready_service(&router, "the listing", "ListingService").await;
    let elsewhere = ready_service(&router, "the listing", "OtherListingService").await;

    assert!(
        list_tests(&router, "a service holding no test", &service_arn)
            .await
            .is_empty(),
        "a service that holds no test lists none"
    );

    // Rows differ along HOW MANY tests the service holds: each create adds exactly one, and
    // the listing is read after every one of them.
    let templates = [
        AZ_RECOVERY_TEMPLATE,
        DEPENDENCY_VALIDATION_TEMPLATE,
        MULTI_REGION_ISOLATION_TEMPLATE,
        MULTI_REGION_RECOVERY_TEMPLATE,
    ];
    let mut created: Vec<String> = Vec::new();
    for template in templates {
        let case = template;
        created.push(configure(&router, case, &service_arn, template).await);
        let listed = list_tests(&router, case, &service_arn).await;
        let ids: Vec<&str> = listed
            .iter()
            .map(|test| test["testId"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(
            ids, created,
            "case {case:?}: expected the tests in creation order, got {listed:?}"
        );
        for test in &listed {
            assert_eq!(
                test["serviceArn"].as_str(),
                Some(service_arn.as_str()),
                "case {case:?}: a summary names the service the test belongs to, got {test:?}"
            );
            assert_eq!(
                test["totalTestRuns"].as_i64(),
                Some(0),
                "case {case:?}: nothing has run these tests, got {test:?}"
            );
            assert!(
                test["creationTime"].is_number(),
                "case {case:?}: the @required creationTime is absent from {test:?}"
            );
        }
    }

    // Another service's tests are not this one's: the listing is per service.
    assert!(
        list_tests(&router, "another service", &elsewhere)
            .await
            .is_empty(),
        "a service holds only the tests created on it"
    );

    let (status, body) = call(
        &router,
        "GET",
        &format!("/v2/list-tests?serviceArn={UNSTORED_SERVICE_ARN}"),
        None,
    )
    .await;
    assert_eq!(
        status, 404,
        "a listing for a service that does not exist is refused, got {status} {body:?}"
    );
}

/// RULE: a delete removes exactly the test the pair addresses, frees the service's one test
/// for that template, and leaves every other test where it was; the removed id then names
/// nothing, which is the refusal a pair that never named a test gets.
#[tokio::test]
async fn a_deleted_test_is_gone_and_its_template_free_again() {
    let router = emulator();
    let service_arn = ready_service(&router, "the delete", "DeletingService").await;

    let first = configure(&router, "the delete", &service_arn, AZ_RECOVERY_TEMPLATE).await;
    let second = configure(
        &router,
        "the delete",
        &service_arn,
        DEPENDENCY_VALIDATION_TEMPLATE,
    )
    .await;

    let (status, body) = delete_test(&router, &service_arn, &first).await;
    assert_eq!(
        status, 200,
        "deleting a stored test expected HTTP 200, got {status} {body:?}"
    );
    assert_eq!(
        body["testId"].as_str(),
        Some(first.as_str()),
        "the delete reports the id of the test it removed, got {body:?}"
    );

    // The removed test is gone, in the wording that error class carries, while the other one
    // is untouched.
    let (status, read) = get_test(&router, &service_arn, &first).await;
    assert_refusal(
        "a read of the deleted test",
        status,
        &read,
        404,
        "ResourceNotFoundException",
        TEST_NOT_FOUND_MESSAGE,
    );
    let (status, read) = get_test(&router, &service_arn, &second).await;
    let survivor = test_of("the surviving test", status, &read);
    assert_eq!(
        survivor["testId"].as_str(),
        Some(second.as_str()),
        "the delete removed only the test it addressed, got {survivor:?}"
    );
    let listed = list_tests(&router, "after the delete", &service_arn).await;
    assert_eq!(
        listed
            .iter()
            .map(|test| test["testId"].as_str().unwrap_or_default())
            .collect::<Vec<&str>>(),
        vec![second.as_str()],
        "after the delete the listing shows only the surviving test, got {listed:?}"
    );

    // A second delete of the same test is the same refusal: the first one removed it.
    let (status, body) = delete_test(&router, &service_arn, &first).await;
    assert_refusal(
        "a second delete of the same test",
        status,
        &body,
        404,
        "ResourceNotFoundException",
        TEST_NOT_FOUND_MESSAGE,
    );

    // The template is free again, so the same create is served and the new test carries a
    // NEW id — which is what tells it from the one that was deleted.
    let recreated = configure(&router, "the re-create", &service_arn, AZ_RECOVERY_TEMPLATE).await;
    assert_ne!(
        recreated, first,
        "a re-created test carries an id of its own, got {recreated}"
    );
    let listed = list_tests(&router, "after the re-create", &service_arn).await;
    let ids: Vec<&str> = listed
        .iter()
        .map(|test| test["testId"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        ids,
        vec![second.as_str(), recreated.as_str()],
        "the listing shows the surviving test and the re-created one, got {listed:?}"
    );
}

/// RULE: a delete addressed to a pair that names no stored test removes nothing and is
/// refused `ResourceNotFoundException` naming what was not found.
#[tokio::test]
async fn a_delete_of_nothing_removes_nothing() {
    let router = emulator();
    let service_arn = ready_service(&router, "the refused delete", "RefusedDeleteService").await;
    let elsewhere = ready_service(&router, "the refused delete", "ElsewhereService").await;
    let test_id = configure(
        &router,
        "the refused delete",
        &service_arn,
        AZ_RECOVERY_TEMPLATE,
    )
    .await;

    // (case, the pair the delete addresses, the resourceType the refusal reports)
    let rows: Vec<(&str, &str, &str, &str)> = vec![
        (
            "a testId that names no test of the service",
            service_arn.as_str(),
            "not-a-stored-test",
            "Test",
        ),
        (
            "a test of another service",
            elsewhere.as_str(),
            test_id.as_str(),
            "Test",
        ),
        (
            "a serviceArn that names no service",
            UNSTORED_SERVICE_ARN,
            test_id.as_str(),
            "Service",
        ),
    ];

    for (case, service, test, resource_type) in rows {
        let (status, body) = delete_test(&router, service, test).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} {body:?}"
        );
        assert_eq!(
            body["resourceType"].as_str(),
            Some(resource_type),
            "case {case:?}: expected resourceType {resource_type:?}, got {body:?}"
        );
    }

    // The stored test is still there: no refused delete removed anything.
    let listed = list_tests(&router, "after the refused deletes", &service_arn).await;
    assert_eq!(
        listed.len(),
        1,
        "a refused delete must remove nothing, got {listed:?}"
    );
}
