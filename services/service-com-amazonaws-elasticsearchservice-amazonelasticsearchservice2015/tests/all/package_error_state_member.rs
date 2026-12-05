// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for ONE rule of this API's package answers, driven as real
//! restJson1 requests through the router.
//!
//! RULE: a response member whose own documentation defines its unset state as a NULL is
//! written on every answer — as its value where the record holds one, and as an explicit
//! null where it holds none — so a client can test the member on the response instead of
//! having to tell an absent member from a null one. On this surface that member is
//! `ErrorDetails`, "Additional information if the package is in an error state. Null
//! otherwise", which both package records declare:
//!
//! ```text
//! smithy_query(query="shape",shape="PackageDetails,DomainPackageDetails",model_path="services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json")
//! ```
//!
//! The rows differ along what the rule generalises over: which record is answered
//! (`PackageDetails`, `DomainPackageDetails`), which operation answers it (the create,
//! the update, the listing, the associate and both association reads), whether the
//! package is one the SERVICE publishes or one the account created, how many revisions
//! it has, and which state it is in while it is read (still copying, or available) —
//! the member is a null in every one of them, because nothing on this surface puts a
//! package or an association into an error state.
//!
//! Each row also asserts the record's WHOLE member set against the model's, so the
//! member this rule adds cannot arrive at the cost of one the model already declares.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call_in, router, Answer};

/// The Region every call below is signed for.
const REGION: &str = "us-west-2";

/// How often a resource is looked at again while the clock still owes it a transition,
/// and how long that looking goes on. The spans belong to the service, so nothing here
/// sleeps on their behalf: the wait is on the CONDITION, and the deadline is a ceiling
/// on the wait and nothing else — generous, so a loaded host cannot decide any outcome,
/// and no assertion is about how long anything took.
const LOOK: Duration = Duration::from_millis(20);
/// See [`LOOK`].
const SETTLES_BY: Duration = Duration::from_secs(120);

/// The member `PackageStatus` carries once the package's content is in place.
const AVAILABLE: &str = "AVAILABLE";

/// The member every `PackageDetails` of a package in no error state carries, in the
/// order this suite compares them in (sorted). From the model's own member list for the
/// shape — see this module's `smithy_query` line.
const PACKAGE_DETAILS_MEMBERS: [&str; 9] = [
    "AvailablePackageVersion",
    "CreatedAt",
    "ErrorDetails",
    "LastUpdatedAt",
    "PackageDescription",
    "PackageID",
    "PackageName",
    "PackageStatus",
    "PackageType",
];

/// The same for `DomainPackageDetails`.
const DOMAIN_PACKAGE_DETAILS_MEMBERS: [&str; 9] = [
    "DomainName",
    "DomainPackageStatus",
    "ErrorDetails",
    "LastUpdated",
    "PackageID",
    "PackageName",
    "PackageType",
    "PackageVersion",
    "ReferencePath",
];

/// The description a created package carries, so the row proves the member is reported
/// rather than merely absent from both sides.
const DESCRIPTION: &str = "an analyzer dictionary for this suite";

async fn create_package(router: &MultiServiceRouter, name: &str) -> Answer {
    call_in(
        router,
        REGION,
        "POST",
        "/2015-01-01/packages",
        Some(&json!({
            "PackageName": name,
            "PackageType": "TXT-DICTIONARY",
            "PackageDescription": DESCRIPTION,
            "PackageSource": {"S3BucketName": "pkg-bucket", "S3Key": format!("{name}/v1.txt")}
        })),
    )
    .await
}

async fn update_package(router: &MultiServiceRouter, package_id: &str) -> Answer {
    call_in(
        router,
        REGION,
        "POST",
        "/2015-01-01/packages/update",
        Some(&json!({
            "PackageID": package_id,
            "PackageSource": {"S3BucketName": "pkg-bucket", "S3Key": format!("{package_id}/v2.txt")},
            "CommitMessage": "the second revision"
        })),
    )
    .await
}

async fn describe_packages(router: &MultiServiceRouter, body: &Value) -> Answer {
    call_in(
        router,
        REGION,
        "POST",
        "/2015-01-01/packages/describe",
        Some(body),
    )
    .await
}

/// The `PackageDetails` entries a describe reported.
fn entries(answer: &Answer, case: &str, member: &str) -> Vec<Value> {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the read must answer 200, got {} {}",
        answer.status, answer.body
    );
    answer
        .at(case, &format!("/{member}"))
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {member} is not a list, got {body}",
                body = answer.body
            )
        })
        .clone()
}

/// Every page of the unfiltered describe, so a catalog larger than one page is read
/// whole.
async fn whole_listing(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let mut reported: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let body = match &token {
            Some(token) => json!({"NextToken": token}),
            None => json!({}),
        };
        let answer = describe_packages(router, &body).await;
        reported.extend(entries(&answer, case, "PackageDetailsList"));
        token = answer
            .body
            .pointer("/NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            return reported;
        }
    }
}

/// The one entry `package_id` is reported under, looked for again until its content is
/// in place or [`SETTLES_BY`] passes.
async fn available_entry(router: &MultiServiceRouter, case: &str, package_id: &str) -> Value {
    let deadline = Instant::now() + SETTLES_BY;
    loop {
        let answer = describe_packages(
            router,
            &json!({"Filters": [{"Name": "PackageID", "Value": [package_id]}]}),
        )
        .await;
        let reported = entries(&answer, case, "PackageDetailsList");
        assert_eq!(
            reported.len(),
            1,
            "case {case:?}: {package_id} must be reported exactly once, got {reported:?}"
        );
        let entry = reported[0].clone();
        if entry.pointer("/PackageStatus") == Some(&json!(AVAILABLE)) {
            return entry;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {package_id} never became available, last reported {entry}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The member names `record` carries, sorted, so a row compares the whole member set.
fn member_names(record: &Value, case: &str) -> Vec<String> {
    let mut names: Vec<String> = record
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: the record is not an object, got {record}"))
        .keys()
        .cloned()
        .collect();
    names.sort();
    names
}

/// Assert ONE row of the rule: the record carries exactly `expected` members, and its
/// `ErrorDetails` is present and null rather than absent.
fn assert_error_state_is_a_null(case: &str, record: &Value, expected: &[&str]) {
    assert_eq!(
        member_names(record, case),
        expected,
        "case {case:?}: unexpected member set, got {record}"
    );
    let object = record
        .as_object()
        .unwrap_or_else(|| panic!("case {case:?}: the record is not an object, got {record}"));
    let held = object.get("ErrorDetails").unwrap_or_else(|| {
        panic!("case {case:?}: ErrorDetails must be written, got {record}")
    });
    assert!(
        held.is_null(),
        "case {case:?}: expected ErrorDetails present and null, got {held}"
    );
}

/// RULE over every answer that carries a `PackageDetails`: the create's, the update's,
/// and the listing's — for a package the account created and for every package the
/// service publishes.
#[tokio::test]
async fn every_package_details_answer_writes_the_error_state_as_a_null() {
    let router = router();
    let name = "dict-error-state";

    // Row: the create's own answer, while the content is still being copied — the one
    // state in which the record reports no available version.
    let created = create_package(&router, name).await;
    assert_eq!(
        created.status, 200,
        "the create must answer 200, got {} {}",
        created.status, created.body
    );
    let record = created.at("the create", "/PackageDetails").clone();
    let copying: Vec<&str> = PACKAGE_DETAILS_MEMBERS
        .iter()
        .copied()
        .filter(|member| *member != "AvailablePackageVersion")
        .collect();
    assert_error_state_is_a_null("the create", &record, &copying);
    let package_id = created.text("the create", "/PackageDetails/PackageID");

    // Row: the same package in the listing while it is still copying, and again once
    // its content is in place — a read reports the member in either state.
    let filtered = describe_packages(
        &router,
        &json!({"Filters": [{"Name": "PackageID", "Value": [package_id.clone()]}]}),
    )
    .await;
    let listed = entries(&filtered, "the listing while copying", "PackageDetailsList");
    assert_eq!(
        listed.len(),
        1,
        "the listing must report the created package once, got {listed:?}"
    );
    let expected: Vec<&str> = match listed[0].pointer("/PackageStatus") {
        Some(status) if status == &json!(AVAILABLE) => PACKAGE_DETAILS_MEMBERS.to_vec(),
        _ => copying.clone(),
    };
    assert_error_state_is_a_null("the listing while copying", &listed[0], &expected);

    let available = available_entry(&router, "the listing once available", &package_id).await;
    assert_error_state_is_a_null(
        "the listing once available",
        &available,
        &PACKAGE_DETAILS_MEMBERS,
    );
    // The record the rule is asserted on is the package's own: the description the
    // create supplied and the version its content is of.
    for (member, value) in [
        ("PackageID", json!(package_id.clone())),
        ("PackageName", json!(name)),
        ("PackageType", json!("TXT-DICTIONARY")),
        ("PackageDescription", json!(DESCRIPTION)),
        ("PackageStatus", json!(AVAILABLE)),
        ("AvailablePackageVersion", json!("v1")),
    ] {
        assert_eq!(
            available.pointer(&format!("/{member}")),
            Some(&value),
            "case {member:?}: expected {value}, got {:?}",
            available.pointer(&format!("/{member}"))
        );
    }

    // Row: the update's answer, for a package that now has two revisions.
    let updated = update_package(&router, &package_id).await;
    assert_eq!(
        updated.status, 200,
        "the update must answer 200, got {} {}",
        updated.status, updated.body
    );
    let revised = updated.at("the update", "/PackageDetails").clone();
    assert_error_state_is_a_null("the update", &revised, &copying);
    let revised = available_entry(&router, "the second revision", &package_id).await;
    assert_error_state_is_a_null(
        "the second revision",
        &revised,
        &PACKAGE_DETAILS_MEMBERS,
    );
    assert_eq!(
        revised.pointer("/AvailablePackageVersion"),
        Some(&json!("v2")),
        "the revised package must report its newest version, got {revised}"
    );

    // Rows: every package the SERVICE publishes, which the listing reports beside the
    // account's own — read from the service rather than restated here.
    let reported = whole_listing(&router, "the whole listing").await;
    let published: Vec<Value> = reported
        .into_iter()
        .filter(|entry| entry.pointer("/PackageID") != Some(&json!(package_id.clone())))
        .collect();
    assert!(
        !published.is_empty(),
        "the listing must report the published catalog beside the account's own package"
    );
    for entry in &published {
        let case = format!(
            "the published package {}",
            entry
                .pointer("/PackageID")
                .and_then(Value::as_str)
                .unwrap_or_default()
        );
        assert_error_state_is_a_null(&case, entry, &PACKAGE_DETAILS_MEMBERS);
    }
}

async fn create_domain(router: &MultiServiceRouter, name: &str) -> Answer {
    call_in(
        router,
        REGION,
        "POST",
        "/2015-01-01/es/domain",
        Some(&json!({
            "DomainName": name,
            "ElasticsearchVersion": "7.10",
            "ElasticsearchClusterConfig": {
                "InstanceType": "t2.small.elasticsearch",
                "InstanceCount": 1
            },
            "EBSOptions": {"EBSEnabled": true, "VolumeType": "gp2", "VolumeSize": 10}
        })),
    )
    .await
}

/// Associate `package_id` with `domain_name`, looking again until the domain is on the
/// latest service software — which a domain still provisioning its create is not — or
/// [`SETTLES_BY`] passes.
async fn associate(router: &MultiServiceRouter, package_id: &str, domain_name: &str) -> Answer {
    let deadline = Instant::now() + SETTLES_BY;
    loop {
        let answer = call_in(
            router,
            REGION,
            "POST",
            &format!("/2015-01-01/packages/associate/{package_id}/{domain_name}"),
            None,
        )
        .await;
        if answer.status == 200 {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "the associate never succeeded, last answer {} {}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// RULE over every answer that carries a `DomainPackageDetails`: the associate's and
/// both reads of the association.
#[tokio::test]
async fn every_domain_package_details_answer_writes_the_error_state_as_a_null() {
    let router = router();
    let name = "dict-assoc-error-state";
    let domain_name = "assoc-error-state";

    let created = create_package(&router, name).await;
    assert_eq!(
        created.status, 200,
        "the create must answer 200, got {} {}",
        created.status, created.body
    );
    let package_id = created.text("the create", "/PackageDetails/PackageID");
    let domain = create_domain(&router, domain_name).await;
    assert_eq!(
        domain.status, 200,
        "the domain create must answer 200, got {} {}",
        domain.status, domain.body
    );
    // The package can be installed only once its content is in place.
    available_entry(&router, "before the associate", &package_id).await;

    let associated = associate(&router, &package_id, domain_name).await;
    let record = associated
        .at("the associate", "/DomainPackageDetails")
        .clone();
    assert_error_state_is_a_null("the associate", &record, &DOMAIN_PACKAGE_DETAILS_MEMBERS);
    for (member, value) in [
        ("PackageID", json!(package_id.clone())),
        ("PackageName", json!(name)),
        ("DomainName", json!(domain_name)),
        ("PackageVersion", json!("v1")),
    ] {
        assert_eq!(
            record.pointer(&format!("/{member}")),
            Some(&value),
            "case {member:?}: expected {value}, got {:?}",
            record.pointer(&format!("/{member}"))
        );
    }

    // Rows: both reads of the same association, each answering from the stored record.
    for (case, path) in [
        (
            "the domain's packages",
            format!("/2015-01-01/domain/{domain_name}/packages"),
        ),
        (
            "the package's domains",
            format!("/2015-01-01/packages/{package_id}/domains"),
        ),
    ] {
        let answer = call_in(&router, REGION, "GET", &path, None).await;
        let listed = entries(&answer, case, "DomainPackageDetailsList");
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: the read must report the one association, got {listed:?}"
        );
        assert_error_state_is_a_null(case, &listed[0], &DOMAIN_PACKAGE_DETAILS_MEMBERS);
    }
}
