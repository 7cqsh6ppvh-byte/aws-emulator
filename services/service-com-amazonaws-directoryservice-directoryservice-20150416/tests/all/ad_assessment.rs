// SPDX-License-Identifier: CC0-1.0

//! Directory assessments, driven end to end over HTTP: `StartADAssessment`,
//! `DescribeADAssessment`, `ListADAssessments` and `DeleteADAssessment`.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: DirectoryService_20150416.<Operation>` and an `awsJson1_1` body,
//! through [`crate::harness`] — so nothing here can pass on a response that was not
//! computed from persisted state.
//!
//! The cases assert RULES over sets of inputs rather than one recorded call: the
//! assessment record over a table of start requests that differ in input form
//! (`AssessmentConfiguration` vs `DirectoryId`), in DNS-IP/instance-id pairing order,
//! in managed-node id form (`i-` vs `mi-`), in resource-id width (8 vs 17 hex digits)
//! and in whether a security group was given; the exactly-one-input rule over every
//! combination of the two mutually exclusive members; the clock-owed status transition
//! over both input forms; pagination over a table of page sizes spanning 1, several,
//! exactly the record count and past it; the delete over an in-flight and a settled
//! record; and the account quota at its published bound and one past it.
//!
//! The suite closes on the operation an assessment EXISTS for: `CreateHybridAD`, which
//! "creates a hybrid directory that connects your self-managed Active Directory (AD)
//! infrastructure and Amazon Web Services" from one. Its rules are the assessment's own —
//! the id has to name a stored assessment, which has to have SUCCEEDED, and the directory
//! the create persists is read OFF that record — so they belong beside the operations that
//! make and report it. The one rule those rows do not cover is the create's SECRET, which is
//! Secrets Manager's resource: with no owner of secrets mounted beside this service the hop
//! establishes nothing and so refuses nothing (the shape every cross-service hop of this
//! crate takes when it cannot be made), and that rule is driven end to end with that owner
//! mounted in `core/router/tests/all/ds_create_hybrid_ad_from_its_assessment_and_secret.rs`.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_directoryservice_directoryservice_20150416::state;
use service_com_amazonaws_directoryservice_directoryservice_20150416::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::directory_lifecycle::PAST_ONE_SPAN;
use crate::harness::{
    call, delete_directory_and_wait, ok, poll_until_in_service, refused, service, string,
};

/// A password satisfying the modelled `Password` pattern, so the `CreateDirectory`
/// calls a `DirectoryId`-form assessment needs are well formed. Never asserted on.
const PASSWORD: &str = "Passw0rd!2345";

/// The status an assessment carries while the run it started is still owed by the
/// clock: an `Assessment$Status` value ("Valid values include SUCCESS, FAILED, PENDING,
/// and IN_PROGRESS").
const STATUS_IN_PROGRESS: &str = "IN_PROGRESS";

/// The terminal status an assessment reaches here, from the same value list: this
/// emulator reaches no self-managed AD environment, so the run it starts cannot be
/// performed and ends in the modelled failure status with a reason that says so.
const STATUS_FAILED: &str = "FAILED";

/// The `ReportType` of a caller-started assessment, from `Assessment$ReportType`'s
/// documentation: "Valid values are CUSTOMER and SYSTEM."
const REPORT_TYPE_CUSTOMER: &str = "CUSTOMER";

/// The account quota `StartADAssessment`'s documentation states: "Your Amazon Web
/// Services account has a limit of 100 CUSTOMER directory assessments."
const ASSESSMENT_QUOTA: usize = 100;

/// The modelled `AssessmentId` pattern, `^da-[0-9a-f]{18}$`, as an assertion.
fn assert_assessment_id(id: &str, case: &str) {
    let suffix = id.strip_prefix("da-").unwrap_or_default();
    assert!(
        suffix.len() == 18
            && suffix
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "case {case:?}: expected an AssessmentId matching ^da-[0-9a-f]{{18}}$, got {id:?}"
    );
}

/// `StartADAssessment` with `body`, asserting it was accepted and returning the id.
async fn start(router: &MultiServiceRouter, body: Value, case: &str) -> String {
    let answer = ok(router, "StartADAssessment", body, case).await;
    let id = string(&answer, "AssessmentId", case);
    assert_assessment_id(&id, case);
    id
}

/// The `Assessment` `DescribeADAssessment` reports for `assessment_id`, with the
/// `AssessmentReports` list checked to be present and empty: no validation ran, so
/// there are no per-domain-controller outcomes to report.
async fn describe(router: &MultiServiceRouter, assessment_id: &str, case: &str) -> Value {
    let answer = ok(
        router,
        "DescribeADAssessment",
        json!({ "AssessmentId": assessment_id }),
        case,
    )
    .await;
    let reports = answer["AssessmentReports"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected AssessmentReports, got {answer}"));
    assert!(
        reports.is_empty(),
        "case {case:?}: expected no validation reports for a run nothing performed, got {reports:?}"
    );
    answer["Assessment"].clone()
}

/// The `Assessments` summaries of a `ListADAssessments` answer.
fn summaries(body: &Value, case: &str) -> Vec<Value> {
    body["Assessments"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected Assessments, got {body}"))
        .clone()
}

/// Every stored assessment, unfiltered and unpaginated.
async fn list_all(router: &MultiServiceRouter, case: &str) -> Vec<Value> {
    let answer = ok(router, "ListADAssessments", json!({}), case).await;
    summaries(&answer, case)
}

/// A well-formed `AssessmentConfiguration`, as the `DnsName`/`CustomerDnsIps`/
/// `InstanceIds` trio the model requires.
fn configuration(dns_name: &str, dns_ips: [&str; 2], instance_ids: [&str; 2]) -> Value {
    json!({
        "DnsName": dns_name,
        "CustomerDnsIps": [dns_ips[0], dns_ips[1]],
        "InstanceIds": [instance_ids[0], instance_ids[1]],
        "VpcSettings": {
            "VpcId": "vpc-0a1b2c3d",
            "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"]
        }
    })
}

/// One row of the start table: a request and what the stored assessment must report.
struct StartCase {
    name: &'static str,
    body: Value,
    expect: Vec<(&'static str, Value)>,
}

/// Create a directory with VPC settings, returning its id — the subject of a
/// `DirectoryId`-form assessment.
async fn directory_with_vpc_settings(
    router: &MultiServiceRouter,
    name: &str,
    case: &str,
) -> String {
    let answer = ok(
        router,
        "CreateDirectory",
        json!({
            "Name": name,
            "Password": PASSWORD,
            "Size": "Small",
            "VpcSettings": {
                "VpcId": "vpc-09f8e7d6c5b4a3210",
                "SubnetIds": ["subnet-09f8e7d6c5b4a3210", "subnet-01234567890abcdef"]
            }
        }),
        case,
    )
    .await;
    string(&answer, "DirectoryId", case)
}

#[tokio::test]
async fn a_started_assessment_is_reported_from_persisted_state() {
    let router = service();
    let directory_id = directory_with_vpc_settings(&router, "corp.example.com", "directory subject").await;

    // The rows differ along everything `StartADAssessment` persists: which of the two
    // mutually exclusive input forms was used, the pairing order of the DNS IPs and the
    // managed node ids, the managed node id form (`i-` and `mi-`), the resource id
    // width (8 and 17 hex digits) and whether a security group was given.
    let cases = vec![
        StartCase {
            name: "configuration, ips and instances in matching order",
            body: json!({
                "AssessmentConfiguration": configuration(
                    "selfmanaged.example.com",
                    ["10.24.34.100", "10.24.34.200"],
                    ["i-10243410", "i-10243420"],
                )
            }),
            expect: vec![
                ("DnsName", json!("selfmanaged.example.com")),
                ("CustomerDnsIps", json!(["10.24.34.100", "10.24.34.200"])),
                ("SelfManagedInstanceIds", json!(["i-10243410", "i-10243420"])),
                ("VpcId", json!("vpc-0a1b2c3d")),
                ("SubnetIds", json!(["subnet-0a1b2c3d", "subnet-1a2b3c4d"])),
            ],
        },
        StartCase {
            name: "configuration, both lists in the reversed pairing",
            body: json!({
                "AssessmentConfiguration": configuration(
                    "reversed.example.org",
                    ["10.24.34.200", "10.24.34.100"],
                    ["i-10243420", "i-10243410"],
                )
            }),
            expect: vec![
                // The one-to-one positional correspondence the operation's
                // documentation requires is preserved exactly as sent, not sorted.
                ("CustomerDnsIps", json!(["10.24.34.200", "10.24.34.100"])),
                ("SelfManagedInstanceIds", json!(["i-10243420", "i-10243410"])),
            ],
        },
        StartCase {
            name: "configuration with mi- nodes, 17-hex ids and a security group",
            body: json!({
                "AssessmentConfiguration": {
                    "DnsName": "hybrid-ad.example.net",
                    "CustomerDnsIps": ["192.168.0.2", "192.168.1.2"],
                    "InstanceIds": ["mi-0a1b2c3d4e5f67890", "mi-00112233445566778"],
                    "VpcSettings": {
                        "VpcId": "vpc-0a1b2c3d4e5f67890",
                        "SubnetIds": ["subnet-0a1b2c3d4e5f67890"]
                    },
                    "SecurityGroupIds": ["sg-0a1b2c3d4e5f67890"]
                }
            }),
            expect: vec![
                ("DnsName", json!("hybrid-ad.example.net")),
                (
                    "SelfManagedInstanceIds",
                    json!(["mi-0a1b2c3d4e5f67890", "mi-00112233445566778"]),
                ),
                ("VpcId", json!("vpc-0a1b2c3d4e5f67890")),
                ("SubnetIds", json!(["subnet-0a1b2c3d4e5f67890"])),
                ("SecurityGroupIds", json!(["sg-0a1b2c3d4e5f67890"])),
            ],
        },
        StartCase {
            name: "existing directory",
            body: json!({ "DirectoryId": directory_id.clone() }),
            expect: vec![
                ("DirectoryId", json!(directory_id.clone())),
                // The directory's own fully qualified name and VPC settings are what
                // the assessment of an existing directory is run against.
                ("DnsName", json!("corp.example.com")),
                ("VpcId", json!("vpc-09f8e7d6c5b4a3210")),
                (
                    "SubnetIds",
                    json!(["subnet-09f8e7d6c5b4a3210", "subnet-01234567890abcdef"]),
                ),
            ],
        },
    ];

    let mut minted: BTreeSet<String> = BTreeSet::new();
    for case in &cases {
        let assessment_id = start(&router, case.body.clone(), case.name).await;
        assert!(
            minted.insert(assessment_id.clone()),
            "case {:?}: expected a fresh AssessmentId, got the already-minted {assessment_id}",
            case.name
        );

        let described = describe(&router, &assessment_id, case.name).await;
        assert_eq!(
            described["AssessmentId"],
            json!(assessment_id),
            "case {:?}: expected the assessment to report its own id, got {described}",
            case.name
        );
        for (member, expected) in &case.expect {
            assert_eq!(
                described[member], *expected,
                "case {:?}: expected {member} to be {expected}, got {described}",
                case.name
            );
        }
        assert_eq!(
            described["ReportType"],
            json!(REPORT_TYPE_CUSTOMER),
            "case {:?}: expected a caller-started assessment to be the CUSTOMER kind, got {described}",
            case.name
        );
        // The run is asynchronous, so the call answers with it still in flight.
        assert_eq!(
            described["Status"],
            json!(STATUS_IN_PROGRESS),
            "case {:?}: expected the transient status, got {described}",
            case.name
        );
        assert!(
            described["StartTime"].is_number(),
            "case {:?}: expected a StartTime timestamp, got {described}",
            case.name
        );
        // Members this emulator holds no record behind are absent, never invented.
        for absent in ["StatusReason", "StatusCode", "Version"] {
            assert!(
                described[absent].is_null(),
                "case {:?}: expected no {absent} while the run is in flight, got {described}",
                case.name
            );
        }
        if case.body["DirectoryId"].is_null() {
            assert!(
                described["DirectoryId"].is_null(),
                "case {:?}: expected no DirectoryId for a configuration-form assessment, got {described}",
                case.name
            );
        }
    }

    // Every assessment started above is in the inventory the listing reports, in
    // creation order, and each summary agrees with the detailed record.
    let listed = list_all(&router, "inventory").await;
    let listed_ids: Vec<String> = listed
        .iter()
        .map(|summary| string(summary, "AssessmentId", "inventory"))
        .collect();
    assert_eq!(
        listed_ids.len(),
        cases.len(),
        "case {:?}: expected every started assessment listed, got {listed:?}",
        "inventory"
    );
    assert_eq!(
        listed_ids.iter().cloned().collect::<BTreeSet<String>>(),
        minted,
        "case {:?}: expected the listing to report exactly the minted ids, got {listed_ids:?}",
        "inventory"
    );
    for summary in &listed {
        let assessment_id = string(summary, "AssessmentId", "inventory");
        let described = describe(&router, &assessment_id, "inventory").await;
        // `AssessmentSummary` is the same record "without detailed validation results",
        // so every member the two shapes share reports the same value.
        for member in [
            "AssessmentId",
            "DirectoryId",
            "DnsName",
            "StartTime",
            "LastUpdateDateTime",
            "Status",
            "CustomerDnsIps",
            "ReportType",
        ] {
            assert_eq!(
                summary[member], described[member],
                "case {:?}: expected the summary's {member} to match the described record, \
                 got {summary} and {described}",
                assessment_id
            );
        }
    }
}

#[tokio::test]
async fn the_status_transition_the_start_owes_falls_due_on_the_clock() {
    let router = service();
    let directory_id = directory_with_vpc_settings(&router, "clock.example.com", "clock subject").await;

    // Both input forms owe the same transition, so both rows are checked.
    let cases = [
        (
            "configuration",
            json!({
                "AssessmentConfiguration": configuration(
                    "clock.example.net",
                    ["10.0.0.10", "10.0.1.10"],
                    ["i-0a1b2c3d", "i-1a2b3c4d"],
                )
            }),
        ),
        (
            "existing directory",
            json!({ "DirectoryId": directory_id.clone() }),
        ),
    ];

    for (case, body) in &cases {
        let assessment_id = start(&router, body.clone(), case).await;
        let fresh = describe(&router, &assessment_id, case).await;
        assert_eq!(
            fresh["Status"],
            json!(STATUS_IN_PROGRESS),
            "case {case:?}: expected the transient status immediately after the start, got {fresh}"
        );

        tokio::time::sleep(PAST_ONE_SPAN).await;

        let settled = describe(&router, &assessment_id, case).await;
        assert_eq!(
            settled["Status"],
            json!(STATUS_FAILED),
            "case {case:?}: expected the terminal status the clock owed, got {settled}"
        );
        let reason = settled["StatusReason"].as_str().unwrap_or_default();
        assert!(
            !reason.is_empty(),
            "case {case:?}: expected a StatusReason explaining the failure, got {settled}"
        );
        let started = fresh["StartTime"].as_f64().unwrap_or_default();
        let updated = settled["LastUpdateDateTime"].as_f64().unwrap_or_default();
        assert!(
            updated >= started,
            "case {case:?}: expected LastUpdateDateTime ({updated}) at or after StartTime ({started})"
        );
        // Reading twice does not move the status on again, and the configuration the
        // start persisted is unchanged by the transition.
        let again = describe(&router, &assessment_id, case).await;
        assert_eq!(
            again, settled,
            "case {case:?}: expected a second read to report the same record, got {again}"
        );
    }
}

#[tokio::test]
async fn a_start_names_exactly_one_subject() {
    let router = service();
    let directory_id = directory_with_vpc_settings(&router, "exactly.example.com", "one subject").await;
    let config = configuration(
        "exactly.example.net",
        ["10.1.0.10", "10.1.1.10"],
        ["i-0a1b2c3d", "i-1a2b3c4d"],
    );

    // "You must provide exactly one DirectoryId or AssessmentConfiguration": the whole
    // combination table of the two mutually exclusive members.
    let cases = [
        ("neither member", json!({}), "InvalidParameterException"),
        (
            "both members",
            json!({ "DirectoryId": directory_id.clone(), "AssessmentConfiguration": config.clone() }),
            "InvalidParameterException",
        ),
        (
            // Pattern-valid, so the boundary validator passes it, but it names no
            // stored directory.
            "a directory that does not exist",
            json!({ "DirectoryId": "d-0123456789" }),
            "DirectoryDoesNotExistException",
        ),
    ];
    for (case, body, expected) in &cases {
        refused(&router, "StartADAssessment", body.clone(), expected, case).await;
    }

    // Neither refusal persisted anything: only the one accepted start is stored.
    let accepted = start(
        &router,
        json!({ "AssessmentConfiguration": config }),
        "the accepted start",
    )
    .await;
    let listed = list_all(&router, "after the refusals").await;
    let ids: Vec<String> = listed
        .iter()
        .map(|summary| string(summary, "AssessmentId", "after the refusals"))
        .collect();
    assert_eq!(
        ids,
        vec![accepted],
        "case {:?}: expected only the accepted start to be stored, got {listed:?}",
        "after the refusals"
    );
}

#[tokio::test]
async fn describing_an_unknown_assessment_is_refused() {
    let router = service();
    // Pattern-valid `AssessmentId`s (`^da-[0-9a-f]{18}$`) that name no stored
    // assessment: the lowest and the highest the pattern admits, and one in between.
    let cases = [
        "da-000000000000000000",
        "da-0123456789abcdef01",
        "da-ffffffffffffffffff",
    ];
    for case in &cases {
        refused(
            &router,
            "DescribeADAssessment",
            json!({ "AssessmentId": case }),
            "EntityDoesNotExistException",
            case,
        )
        .await;
    }
}

#[tokio::test]
async fn the_listing_pages_over_every_assessment_in_creation_order() {
    let router = service();

    // Four assessments, so a page size of 1, 2, 4 (exactly the record count) and 5
    // (past it) all have something to say.
    let mut expected_order: Vec<String> = Vec::new();
    for index in 0..4u8 {
        let case = format!("assessment {index}");
        let id = start(
            &router,
            json!({
                "AssessmentConfiguration": configuration(
                    &format!("page{index}.example.com"),
                    ["10.2.0.10", "10.2.1.10"],
                    ["i-0a1b2c3d", "i-1a2b3c4d"],
                )
            }),
            &case,
        )
        .await;
        expected_order.push(id);
    }

    for limit in [1usize, 2, 4, 5] {
        let case = format!("Limit {limit}");
        let mut walked: Vec<String> = Vec::new();
        let mut next_token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut body = json!({ "Limit": limit });
            if let Some(token) = next_token.as_deref() {
                body["NextToken"] = json!(token);
            }
            let answer = ok(&router, "ListADAssessments", body, &case).await;
            let page = summaries(&answer, &case);
            assert!(
                page.len() <= limit,
                "case {case:?}: expected at most {limit} summaries per page, got {page:?}"
            );
            walked.extend(
                page.iter()
                    .map(|summary| string(summary, "AssessmentId", &case)),
            );
            pages += 1;
            assert!(
                pages <= expected_order.len() + 1,
                "case {case:?}: expected pagination to terminate, walked {walked:?}"
            );
            match answer["NextToken"].as_str() {
                Some(token) => next_token = Some(token.to_string()),
                None => break,
            }
        }
        assert_eq!(
            walked, expected_order,
            "case {case:?}: expected every assessment once, in creation order"
        );
    }

    // A token this listing did not issue is refused rather than served as a page of
    // it — including one minted by the other paginated listing of this service.
    let foreign = ok(
        &router,
        "DescribeDirectories",
        json!({ "Limit": 1 }),
        "a foreign token",
    )
    .await;
    let mut bad_tokens = vec!["not-a-token".to_string(), "6e6f70".to_string()];
    if let Some(token) = foreign["NextToken"].as_str() {
        bad_tokens.push(token.to_string());
    }
    for token in &bad_tokens {
        refused(
            &router,
            "ListADAssessments",
            json!({ "NextToken": token }),
            "InvalidParameterException",
            token,
        )
        .await;
    }
}

#[tokio::test]
async fn the_listing_narrows_to_one_directory() {
    let router = service();
    let first = directory_with_vpc_settings(&router, "first.example.com", "filter subjects").await;
    let second = directory_with_vpc_settings(&router, "second.example.com", "filter subjects").await;

    let for_first = start(
        &router,
        json!({ "DirectoryId": first.clone() }),
        "first directory",
    )
    .await;
    let for_second = start(
        &router,
        json!({ "DirectoryId": second.clone() }),
        "second directory",
    )
    .await;
    let unattached = start(
        &router,
        json!({
            "AssessmentConfiguration": configuration(
                "unattached.example.com",
                ["10.3.0.10", "10.3.1.10"],
                ["i-0a1b2c3d", "i-1a2b3c4d"],
            )
        }),
        "no directory",
    )
    .await;

    // Each filter reports exactly the assessments of that directory; an unfiltered
    // listing reports all three, including the one attached to no directory.
    let cases = [
        (first.clone(), vec![for_first.clone()]),
        (second.clone(), vec![for_second.clone()]),
    ];
    for (directory_id, expected) in &cases {
        let answer = ok(
            &router,
            "ListADAssessments",
            json!({ "DirectoryId": directory_id }),
            directory_id,
        )
        .await;
        let ids: Vec<String> = summaries(&answer, directory_id)
            .iter()
            .map(|summary| string(summary, "AssessmentId", directory_id))
            .collect();
        assert_eq!(
            &ids, expected,
            "case {directory_id:?}: expected only that directory's assessments, got {answer}"
        );
    }

    let all: Vec<String> = list_all(&router, "unfiltered")
        .await
        .iter()
        .map(|summary| string(summary, "AssessmentId", "unfiltered"))
        .collect();
    assert_eq!(
        all,
        vec![for_first, for_second, unattached],
        "case {:?}: expected every assessment, in creation order",
        "unfiltered"
    );

    // A filter naming no stored directory is reported, not served as an empty page.
    refused(
        &router,
        "ListADAssessments",
        json!({ "DirectoryId": "d-0123456789" }),
        "DirectoryDoesNotExistException",
        "a directory that does not exist",
    )
    .await;
}

#[tokio::test]
async fn deleting_an_assessment_removes_it_from_the_inventory() {
    let router = service();
    let directory_id = directory_with_vpc_settings(&router, "deletes.example.com", "delete subjects").await;

    // Three assessments spanning both input forms, so the one deleted is removed from
    // the middle of the listing rather than from an end.
    let first = start(
        &router,
        json!({
            "AssessmentConfiguration": configuration(
                "delete-first.example.com",
                ["10.6.0.10", "10.6.1.10"],
                ["i-0a1b2c3d", "i-1a2b3c4d"],
            )
        }),
        "first",
    )
    .await;
    let middle = start(
        &router,
        json!({ "DirectoryId": directory_id.clone() }),
        "middle",
    )
    .await;
    let last = start(
        &router,
        json!({
            "AssessmentConfiguration": configuration(
                "delete-last.example.com",
                ["10.6.2.10", "10.6.3.10"],
                ["mi-0a1b2c3d", "mi-1a2b3c4d"],
            )
        }),
        "last",
    )
    .await;

    // "You can delete customer-created assessments even if they are in progress": this
    // one is deleted while its clock-owed transition is still pending.
    let answer = ok(
        &router,
        "DeleteADAssessment",
        json!({ "AssessmentId": middle }),
        "an in-progress assessment",
    )
    .await;
    assert_eq!(
        answer["AssessmentId"],
        json!(middle),
        "case {:?}: expected the deleted id reported back, got {answer}",
        "an in-progress assessment"
    );

    // Gone from both readers, and the rest of the inventory is untouched.
    refused(
        &router,
        "DescribeADAssessment",
        json!({ "AssessmentId": middle }),
        "EntityDoesNotExistException",
        "the deleted assessment",
    )
    .await;
    let remaining: Vec<String> = list_all(&router, "after the delete")
        .await
        .iter()
        .map(|summary| string(summary, "AssessmentId", "after the delete"))
        .collect();
    assert_eq!(
        remaining,
        vec![first.clone(), last.clone()],
        "case {:?}: expected the surviving assessments, in creation order",
        "after the delete"
    );

    // A second delete of the same id, and a delete of an id that never existed, are
    // both reported rather than silently accepted.
    for case in [middle.as_str(), "da-abcdefabcdefabcdef"] {
        refused(
            &router,
            "DeleteADAssessment",
            json!({ "AssessmentId": case }),
            "EntityDoesNotExistException",
            case,
        )
        .await;
    }

    // A settled assessment deletes the same way an in-flight one does.
    tokio::time::sleep(PAST_ONE_SPAN).await;
    let settled = describe(&router, &last, "a settled assessment").await;
    assert_eq!(
        settled["Status"],
        json!(STATUS_FAILED),
        "case {:?}: expected the terminal status before the delete, got {settled}",
        "a settled assessment"
    );
    ok(
        &router,
        "DeleteADAssessment",
        json!({ "AssessmentId": last }),
        "a settled assessment",
    )
    .await;
    let left: Vec<String> = list_all(&router, "after both deletes")
        .await
        .iter()
        .map(|summary| string(summary, "AssessmentId", "after both deletes"))
        .collect();
    assert_eq!(
        left,
        vec![first],
        "case {:?}: expected only the undeleted assessment, got {left:?}",
        "after both deletes"
    );
}

#[tokio::test]
async fn the_account_quota_bounds_the_assessments_that_can_be_started() {
    let router = service();

    // Up to the published bound every start is accepted...
    for index in 0..ASSESSMENT_QUOTA {
        let case = format!("assessment {index} of {ASSESSMENT_QUOTA}");
        start(
            &router,
            json!({
                "AssessmentConfiguration": configuration(
                    &format!("quota{index}.example.com"),
                    ["10.4.0.10", "10.4.1.10"],
                    ["i-0a1b2c3d", "i-1a2b3c4d"],
                )
            }),
            &case,
        )
        .await;
    }

    // ... and the one past it is refused.
    let past_the_bound = format!("assessment {} of {ASSESSMENT_QUOTA}", ASSESSMENT_QUOTA + 1);
    refused(
        &router,
        "StartADAssessment",
        json!({
            "AssessmentConfiguration": configuration(
                "past-the-bound.example.com",
                ["10.4.0.10", "10.4.1.10"],
                ["i-0a1b2c3d", "i-1a2b3c4d"],
            )
        }),
        "ADAssessmentLimitExceededException",
        &past_the_bound,
    )
    .await;

    // The refusal persisted nothing: the inventory still holds exactly the bound.
    let answer = ok(
        &router,
        "ListADAssessments",
        json!({ "Limit": ASSESSMENT_QUOTA }),
        "at the bound",
    )
    .await;
    assert_eq!(
        summaries(&answer, "at the bound").len(),
        ASSESSMENT_QUOTA,
        "case {:?}: expected exactly the bound stored, got {answer}",
        "at the bound"
    );

    // "Delete assessments to free up capacity before trying again": one delete makes
    // room for exactly one more start.
    let freed = string(
        &summaries(&answer, "at the bound")[0],
        "AssessmentId",
        "freeing capacity",
    );
    ok(
        &router,
        "DeleteADAssessment",
        json!({ "AssessmentId": freed }),
        "freeing capacity",
    )
    .await;
    start(
        &router,
        json!({
            "AssessmentConfiguration": configuration(
                "after-the-delete.example.com",
                ["10.4.0.10", "10.4.1.10"],
                ["i-0a1b2c3d", "i-1a2b3c4d"],
            )
        }),
        "freeing capacity",
    )
    .await;
    refused(
        &router,
        "StartADAssessment",
        json!({
            "AssessmentConfiguration": configuration(
                "past-the-bound-again.example.com",
                ["10.4.0.10", "10.4.1.10"],
                ["i-0a1b2c3d", "i-1a2b3c4d"],
            )
        }),
        "ADAssessmentLimitExceededException",
        "back at the bound",
    )
    .await;
}

#[tokio::test]
async fn a_malformed_start_is_refused_by_the_boundary() {
    let router = service();

    // The modelled constraints of `AssessmentConfiguration`: `CustomerDnsIps` and
    // `InstanceIds` are lists of exactly 2, `SecurityGroupIds` of exactly 1, and each
    // member has its own pattern. A request breaking one is refused BEFORE the handler
    // runs, so nothing is persisted.
    let cases = [
        (
            "one DNS IP",
            json!({
                "AssessmentConfiguration": {
                    "DnsName": "short.example.com",
                    "CustomerDnsIps": ["10.5.0.10"],
                    "InstanceIds": ["i-0a1b2c3d", "i-1a2b3c4d"],
                    "VpcSettings": { "VpcId": "vpc-0a1b2c3d", "SubnetIds": ["subnet-0a1b2c3d"] }
                }
            }),
        ),
        (
            "three managed nodes",
            json!({
                "AssessmentConfiguration": {
                    "DnsName": "long.example.com",
                    "CustomerDnsIps": ["10.5.0.10", "10.5.1.10"],
                    "InstanceIds": ["i-0a1b2c3d", "i-1a2b3c4d", "i-2a3b4c5d"],
                    "VpcSettings": { "VpcId": "vpc-0a1b2c3d", "SubnetIds": ["subnet-0a1b2c3d"] }
                }
            }),
        ),
        (
            "a DNS IP that is not an address",
            json!({
                "AssessmentConfiguration": {
                    "DnsName": "bad-ip.example.com",
                    "CustomerDnsIps": ["10.5.0.10", "999.1.1.1"],
                    "InstanceIds": ["i-0a1b2c3d", "i-1a2b3c4d"],
                    "VpcSettings": { "VpcId": "vpc-0a1b2c3d", "SubnetIds": ["subnet-0a1b2c3d"] }
                }
            }),
        ),
        (
            "a VPC id of the wrong width",
            json!({
                "AssessmentConfiguration": {
                    "DnsName": "bad-vpc.example.com",
                    "CustomerDnsIps": ["10.5.0.10", "10.5.1.10"],
                    "InstanceIds": ["i-0a1b2c3d", "i-1a2b3c4d"],
                    "VpcSettings": { "VpcId": "vpc-0a1b2c", "SubnetIds": ["subnet-0a1b2c3d"] }
                }
            }),
        ),
    ];
    for (case, body) in &cases {
        let (status, parsed) = call(&router, "StartADAssessment", body.clone()).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected a malformed configuration to be refused, got {status} with {parsed}"
        );
    }

    let listed = list_all(&router, "after the malformed starts").await;
    assert!(
        listed.is_empty(),
        "case {:?}: expected a refused start to persist nothing, got {listed:?}",
        "after the malformed starts"
    );
}

/// A well-formed `AssessmentId` the store holds no assessment for: the form the modelled
/// `^da-[0-9a-f]{18}$` pattern admits, so what refuses a row naming it is the lookup and
/// never the pattern.
const ABSENT_ASSESSMENT_IDS: [&str; 3] = [
    "da-0123456789abcdef01",
    "da-ffffffffffffffffff",
    "da-000000000000000000",
];

/// A `SecretArn` of the form the modelled pattern admits. Nothing asserted below rests on
/// it: no owner of secrets is mounted beside this service here, so the hop that resolves it
/// establishes nothing and refuses nothing (see this suite's header).
const SECRET_ARN: &str =
    "arn:aws:secretsmanager:us-east-1:000000000000:secret:hybrid-ad-service-account-AbCdEf";

/// This service and the engine it holds its records in, which is [`service`] plus a handle on
/// that engine.
///
/// Needed for the rows below that create a hybrid directory: `CreateHybridAD` requires an
/// assessment in the `SUCCESS` status, and NO operation of this service produces one — an
/// assessment "checks compatibility and connectivity of the self-managed AD environment", a
/// run this emulator cannot perform, so every assessment it starts settles `FAILED` (the
/// transition rows above pin that). So the record is seeded through the service's own store
/// and its own id minting, and every assertion about the create is then read back over the
/// wire.
fn service_with_its_store() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These rows exercise handler behaviour, not request signing.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// Seed a SUCCESSFUL assessment of one self-managed environment and answer its id.
///
/// `dns_name` is the domain the assessment validated — `None` for a record that validated
/// none, which is the row that pins what a create does with it.
fn successful_assessment(
    engine: &engine::InMemoryEngine,
    dns_name: Option<&str>,
    dns_ips: &[&str],
    instance_ids: &[&str],
    vpc_id: &str,
    subnet_ids: &[&str],
) -> String {
    let store = state::service_state(engine).expect("this service's store");
    let mut store = store.lock();
    let assessment_id = store.mint_assessment_id();
    let seq = store.next_seq();
    let now = SystemTime::now();
    store.assessments.insert(
        assessment_id.clone(),
        state::AssessmentRecord {
            assessment_id: assessment_id.clone(),
            directory_id: None,
            dns_name: dns_name.map(str::to_string),
            customer_dns_ips: dns_ips.iter().map(|ip| (*ip).to_string()).collect(),
            vpc_id: Some(vpc_id.to_string()),
            subnet_ids: subnet_ids
                .iter()
                .map(|subnet| (*subnet).to_string())
                .collect(),
            security_group_ids: Vec::new(),
            self_managed_instance_ids: instance_ids
                .iter()
                .map(|instance| (*instance).to_string())
                .collect(),
            report_type: REPORT_TYPE_CUSTOMER.to_string(),
            status: STATUS_SUCCESS.to_string(),
            status_reason: None,
            start_time: now,
            last_update: now,
            status_due_at: None,
            seq,
        },
    );
    assessment_id
}

/// The status an assessment that validated the environment carries, from the same
/// `Assessment$Status` value list the two statuses above come from — the one
/// `CreateHybridAD` requires of the assessment it names.
const STATUS_SUCCESS: &str = "SUCCESS";

/// The `ReportType` of the assessment Directory Service starts itself, from
/// `Assessment$ReportType`'s documentation: "Valid values are CUSTOMER and SYSTEM."
const REPORT_TYPE_SYSTEM: &str = "SYSTEM";

/// `CreateHybridAD`, answering the status, the wire error code (empty for a served call) and
/// the `Message` with the request-id suffix every refusal of this service carries stripped
/// off, so a row asserts on the sentence rather than on a per-call id.
async fn create_hybrid_ad(
    router: &MultiServiceRouter,
    assessment_id: &str,
    tags: Option<Value>,
) -> (u16, String, String, Value) {
    let mut body = json!({ "SecretArn": SECRET_ARN, "AssessmentId": assessment_id });
    if let Some(tags) = tags {
        body["Tags"] = tags;
    }
    let (status, parsed) = call(router, "CreateHybridAD", body).await;
    let code = parsed["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let message = parsed["Message"]
        .as_str()
        .unwrap_or_default()
        .split(" : RequestId: ")
        .next()
        .unwrap_or_default()
        .to_string();
    (status, code, message, parsed)
}

/// How many directories the store holds, read back through the reporting operation.
async fn held_directories(router: &MultiServiceRouter, case: &str) -> usize {
    let described = ok(router, "DescribeDirectories", json!({}), case).await;
    described["DirectoryDescriptions"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

/// RULE: a hybrid directory is created from a SUCCESSFUL assessment the store holds — an
/// `AssessmentId` naming no stored assessment is the modelled `EntityDoesNotExistException`
/// in this service's own absent-assessment sentence, and one naming a record that has not
/// succeeded is refused with the modelled `ClientException` naming the status that record is
/// actually in. Neither leaves a directory behind.
#[tokio::test]
async fn a_hybrid_create_resolves_the_assessment_it_names() {
    let router = service();

    // Three ids of the modelled form the store holds nothing for, so what refuses them is
    // the lookup rather than the pattern.
    for assessment_id in ABSENT_ASSESSMENT_IDS {
        let (status, code, message, parsed) = create_hybrid_ad(&router, assessment_id, None).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "EntityDoesNotExistException"),
            "case {assessment_id:?}: expected the absent-assessment class, got {status} {code} \
             with {parsed}"
        );
        assert_eq!(
            message,
            format!("Assessment Id {assessment_id} does not exist."),
            "case {assessment_id:?}: expected the absent-assessment sentence, got {message:?}"
        );
    }

    // An assessment this service really started: `IN_PROGRESS` while the run it owes is in
    // flight, and settled on its terminal status once the clock has run. Neither status is
    // one a hybrid directory can be created from, and the sentence names the status the
    // STORED record carries.
    let assessment_id = start(
        &router,
        json!({
            "AssessmentConfiguration": configuration(
                "hybrid-precondition.example.com",
                ["10.7.0.10", "10.7.1.10"],
                ["i-0a1b2c3d", "i-1a2b3c4d"],
            )
        }),
        "an in-flight assessment",
    )
    .await;
    for case in ["an in-flight assessment", "a settled assessment"] {
        // The settled row waits for the CONDITION the clock owes rather than for a span of
        // time, the way a client polling an assessment does.
        let reported = if case == "a settled assessment" {
            crate::harness::poll_until_reported(
                case,
                "the assessment run to settle",
                crate::harness::POLL_DEADLINE,
                || async {
                    describe(&router, &assessment_id, case).await["Status"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                },
                |status: &String| status != STATUS_IN_PROGRESS,
            )
            .await
        } else {
            describe(&router, &assessment_id, case).await["Status"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        let (status, code, message, parsed) =
            create_hybrid_ad(&router, &assessment_id, None).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "ClientException"),
            "case {case:?}: expected the unsuccessful-assessment class, got {status} {code} \
             with {parsed}"
        );
        assert_eq!(
            message,
            format!(
                "Directory assessment {assessment_id} is in status {reported}. You must have a \
                 successful directory assessment before you create a hybrid directory."
            ),
            "case {case:?}: expected the unsuccessful-assessment sentence, got {message:?}"
        );
    }

    assert_eq!(
        held_directories(&router, "after the refusals").await,
        0,
        "case {:?}: expected a refused create to leave no directory",
        "after the refusals"
    );
}

/// One row of the served-create table: the environment the assessment validated, and the
/// tags the create is called with.
struct HybridCase {
    case: &'static str,
    dns_name: &'static str,
    dns_ips: [&'static str; 2],
    instance_ids: [&'static str; 2],
    vpc_id: &'static str,
    subnet_ids: [&'static str; 2],
    tags: Option<Value>,
}

/// RULE: a served create reports the environment its assessment validated — the domain
/// becomes the directory's `Name` (and its first label the NetBIOS `ShortName`), the
/// assessment's VPC settings its placement and its self-managed DNS servers and managed
/// nodes its `HybridSettings`; the directory is a Managed Microsoft AD one of the `Hybrid`
/// edition, carries the tags the create was called with, and brings a SYSTEM assessment of
/// its own into being ("a directory assessment is automatically created when you create a
/// hybrid directory").
#[tokio::test]
async fn a_hybrid_create_reports_the_environment_its_assessment_validated() {
    // Two environments differing in domain, in the blocks their DNS servers sit in, in
    // managed-node id form and width, in placement and in whether tags were given.
    let rows = [
        HybridCase {
            case: "a two-node environment with tags",
            dns_name: "corp.example.com",
            dns_ips: ["10.24.34.100", "10.24.34.200"],
            instance_ids: ["i-10243410", "i-10243420"],
            vpc_id: "vpc-0a1b2c3d",
            subnet_ids: ["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
            tags: Some(json!([
                { "Key": "env", "Value": "prod" },
                { "Key": "team", "Value": "identity" }
            ])),
        },
        HybridCase {
            case: "another environment, no tags, seventeen-digit node ids",
            dns_name: "hybrid.directory.example.org",
            dns_ips: ["192.168.10.5", "192.168.11.5"],
            instance_ids: ["mi-0123456789abcdef0", "i-0f1e2d3c4b5a69788"],
            vpc_id: "vpc-00000000000000001",
            subnet_ids: ["subnet-00000000000000001", "subnet-00000000000000002"],
            tags: None,
        },
    ];
    for row in rows {
        let HybridCase {
            case,
            dns_name,
            dns_ips,
            instance_ids,
            vpc_id,
            subnet_ids,
            tags,
        } = row;
        let (router, engine) = service_with_its_store();
        let assessment_id = successful_assessment(
            &engine,
            Some(dns_name),
            &dns_ips,
            &instance_ids,
            vpc_id,
            &subnet_ids,
        );

        let (status, code, message, answer) =
            create_hybrid_ad(&router, &assessment_id, tags.clone()).await;
        assert_eq!(
            (status, code.as_str(), message.as_str()),
            (200, "", ""),
            "case {case:?}: expected the create to be served, got {answer}"
        );
        let directory_id = string(&answer, "DirectoryId", case);
        let suffix = directory_id.strip_prefix("d-").unwrap_or_default();
        assert!(
            suffix.len() == 10
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "case {case:?}: expected a DirectoryId matching ^d-[0-9a-f]{{10}}$, got \
             {directory_id:?}"
        );

        // READ BACK through the reporting operation: the record the create persisted.
        let described = ok(
            &router,
            "DescribeDirectories",
            json!({ "DirectoryIds": [directory_id] }),
            case,
        )
        .await;
        let directory = described["DirectoryDescriptions"][0].clone();
        let expected = [
            ("Name", json!(dns_name)),
            (
                "ShortName",
                json!(dns_name
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .to_uppercase()),
            ),
            ("Type", json!("MicrosoftAD")),
            ("Edition", json!("Hybrid")),
        ];
        for (member, value) in expected {
            assert_eq!(
                directory[member], value,
                "case {case:?}: expected {member} {value}, got {directory}"
            );
        }
        assert_eq!(
            directory["HybridSettings"]["SelfManagedDnsIpAddrs"],
            json!(dns_ips),
            "case {case:?}: expected the assessed self-managed DNS servers, got {directory}"
        );
        assert_eq!(
            directory["HybridSettings"]["SelfManagedInstanceIds"],
            json!(instance_ids),
            "case {case:?}: expected the assessed managed nodes, got {directory}"
        );
        assert_eq!(
            directory["VpcSettings"]["VpcId"],
            json!(vpc_id),
            "case {case:?}: expected the assessed VPC, got {directory}"
        );
        assert_eq!(
            directory["VpcSettings"]["SubnetIds"],
            json!(subnet_ids),
            "case {case:?}: expected the assessed subnets, got {directory}"
        );

        // The tags the create was called with, read back through the tag listing.
        let listed = ok(
            &router,
            "ListTagsForResource",
            json!({ "ResourceId": directory_id }),
            case,
        )
        .await;
        let mut reported: Vec<(String, String)> = listed["Tags"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .map(|tag| {
                (
                    tag["Key"].as_str().unwrap_or_default().to_string(),
                    tag["Value"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        reported.sort();
        let mut asked: Vec<(String, String)> = tags
            .and_then(|tags| tags.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .map(|tag| {
                (
                    tag["Key"].as_str().unwrap_or_default().to_string(),
                    tag["Value"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        asked.sort();
        assert_eq!(
            reported, asked,
            "case {case:?}: expected the tags the create was called with, got {listed}"
        );

        // The assessment the create makes itself: the SYSTEM one, for this directory.
        let system: Vec<Value> = list_all(&router, case)
            .await
            .into_iter()
            .filter(|summary| summary["ReportType"] == json!(REPORT_TYPE_SYSTEM))
            .collect();
        assert_eq!(
            system.len(),
            1,
            "case {case:?}: expected one system-initiated assessment for the create, got \
             {system:?}"
        );
        assert_eq!(
            system[0]["DirectoryId"],
            json!(directory_id),
            "case {case:?}: expected that assessment to name the created directory, got \
             {system:?}"
        );

        // The build the create started brings the directory into service on the clock, the
        // condition a client's waiter polls for.
        poll_until_in_service(&router, &directory_id, case).await;

        // The SYSTEM assessment is the DIRECTORY's own record, so the directory's teardown
        // takes it with it: nothing else can remove it (`DeleteADAssessment` serves only
        // the CUSTOMER ones), and a store a create/delete cycle could grow without end is
        // not one this service keeps.
        delete_directory_and_wait(&router, &directory_id, case).await;
        let left = list_all(&router, case)
            .await
            .into_iter()
            .filter(|summary| summary["ReportType"] == json!(REPORT_TYPE_SYSTEM))
            .count();
        assert_eq!(
            left, 0,
            "case {case:?}: expected the directory's teardown to take its system-initiated \
             assessment with it, got {left} left"
        );
    }
}

/// RULE: a create whose assessment validated no domain name has no domain for the directory
/// to join, and a tag list past the allowance is refused for that list — both with a
/// modelled refusal that leaves no directory behind.
#[tokio::test]
async fn a_hybrid_create_refuses_what_it_cannot_build_a_directory_from() {
    let case = "an assessment that validated no domain";
    let (router, engine) = service_with_its_store();
    let nameless = successful_assessment(
        &engine,
        None,
        &["10.8.0.10", "10.8.1.10"],
        &["i-0a1b2c3d", "i-1a2b3c4d"],
        "vpc-0a1b2c3d",
        &["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
    );
    let (status, code, message, parsed) = create_hybrid_ad(&router, &nameless, None).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ClientException"),
        "case {case:?}: expected the resource-semantics class, got {status} {code} with {parsed}"
    );
    assert_eq!(
        message,
        format!(
            "Directory assessment {nameless} validated no self-managed AD domain name, so no \
             hybrid directory can be created from it."
        ),
        "case {case:?}: expected the no-domain sentence, got {message:?}"
    );

    // This service's tagging allowance is `state::MAX_TAGS` tags per resource; it models no
    // `TagLimitExceededException` on this operation, so one tag past it is refused as the
    // invalid parameter it is.
    let case = "one tag past the allowance";
    let assessed = successful_assessment(
        &engine,
        Some("tagged.example.com"),
        &["10.9.0.10", "10.9.1.10"],
        &["i-0a1b2c3d", "i-1a2b3c4d"],
        "vpc-0a1b2c3d",
        &["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
    );
    let too_many: Vec<Value> = (0..=state::MAX_TAGS)
        .map(|index| json!({ "Key": format!("key-{index}"), "Value": "v" }))
        .collect();
    let (status, code, _message, parsed) =
        create_hybrid_ad(&router, &assessed, Some(json!(too_many))).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "InvalidParameterException"),
        "case {case:?}: expected the invalid-parameter class, got {status} {code} with {parsed}"
    );

    assert_eq!(
        held_directories(&router, "after both refusals").await,
        0,
        "case {:?}: expected a refused create to leave no directory",
        "after both refusals"
    );

    // The same assessment with a tag list the allowance admits is served, so what refused
    // the row above was the list and nothing else.
    let (status, _code, _message, answer) = create_hybrid_ad(
        &router,
        &assessed,
        Some(json!([{ "Key": "key-0", "Value": "v" }])),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the create to be served, got {answer}",
        "a tag list the allowance admits"
    );
}
