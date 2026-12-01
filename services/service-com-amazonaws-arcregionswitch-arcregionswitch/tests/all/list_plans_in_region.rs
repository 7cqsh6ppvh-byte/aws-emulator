// SPDX-License-Identifier: CC0-1.0

//! `ListPlansInRegion` over the wire.
//!
//! The rule under test: the Region-scoped listing reports the `AbbreviatedPlan` projection
//! the account-wide listing reports, narrowed to the stored plans AVAILABLE in the Region
//! the request reached, in ARN order, paged by `maxResults` with a `nextToken` naming the
//! ARN the next page resumes from — and a plan is available in exactly the Regions its own
//! `regions` names (`ListPlansInRegion` is documented to list the plans "available in the
//! current Amazon Web Services Region", and `regions` is the plan's Region pair,
//! `@length(min: 2, max: 2)`). The Region a request reached is the Region of its SigV4
//! credential scope. Because every page comes from the store, a created plan appears, an
//! updated one is reported as it now stands and a deleted one is gone.
//!
//! The request/response helpers are shared with [`crate::plan_lifecycle`]: both suites
//! drive the emulator through the same `MultiServiceRouter::dispatch` the router serves on
//! a socket (`awsJson1_0`, `POST /`, `X-Amz-Target: ArcRegionSwitch.<Operation>`).

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_arcregionswitch_arcregionswitch::state::MAX_PLANS;
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::plan_lifecycle::{
    call, call_in_region, create_plan, default_workflows, router, workflow, ACCOUNT,
};

/// The Regions a case asks the listing from. Each is a value of the model's `Region` shape
/// (pattern `^[a-z]{2}-[a-z-]+-\d+$`, from
/// `smithy_query(query="shape", shape="Region", model_path="services/service-com-amazonaws-arcregionswitch-arcregionswitch/smithy-model/com-amazonaws-arcregionswitch-arcregionswitch.json")`),
/// and the last three are covered by no plan any case stores.
const QUERY_REGIONS: &[&str] = &[
    "us-east-1",
    "us-west-2",
    "eu-west-1",
    "eu-central-1",
    "ap-southeast-2",
    "sa-east-1",
    "me-south-1",
    "ca-central-1",
    "ap-northeast-3",
];

/// The ARNs of some `AbbreviatedPlan` entries, in the order they were reported.
fn arns_in(entries: &[Value]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| entry["arn"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The ARNs one `ListPlansInRegion`/`ListPlans` page carries, in the order it carried them.
fn arns_of(page: &Value) -> Vec<String> {
    arns_in(&page["plans"].as_array().cloned().unwrap_or_default())
}

/// Every plan the Region-scoped listing reports from `region`, paged to exhaustion with
/// `max_results` (absent when `None`), with the pages' entries in the order they arrived.
async fn list_in_region(
    router: &MultiServiceRouter,
    region: &str,
    max_results: Option<usize>,
    case: &str,
) -> Vec<Value> {
    let mut entries: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    // One look per plan the store can hold a page of, plus one for the terminating page.
    for _ in 0..=MAX_PLANS {
        let mut request = json!({});
        if let Some(size) = max_results {
            request["maxResults"] = json!(size);
        }
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let (status, page) = call_in_region(router, region, "ListPlansInRegion", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?} in {region}: ListPlansInRegion expected 200, got {status} with {page}"
        );
        entries.extend(page["plans"].as_array().cloned().unwrap_or_default());
        token = page["nextToken"].as_str().map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert!(
        token.is_none(),
        "case {case:?} in {region}: paging did not terminate, still holding {token:?}"
    );
    entries
}

/// From every Region, the listing carries exactly the plans whose own `regions` names that
/// Region — and each entry is the very projection the account-wide listing reports.
#[tokio::test]
async fn list_plans_in_region_reports_exactly_the_plans_available_in_that_region() {
    let router = router();
    // Rows differ in the Region pair, in its ordering, in its geography and in whether it
    // overlaps another row's.
    let rows: &[(&str, [&str; 2])] = &[
        ("two US Regions", ["us-east-1", "us-west-2"]),
        ("the same Region pair in the other order", ["us-west-2", "us-east-1"]),
        ("two European Regions", ["eu-west-1", "eu-central-1"]),
        ("a pair overlapping another row's", ["us-east-1", "eu-west-1"]),
        ("two Regions in different hemispheres", ["ap-southeast-2", "sa-east-1"]),
    ];

    let mut stored: Vec<(String, [&str; 2])> = Vec::new();
    for (index, (case, regions)) in rows.iter().enumerate() {
        let arn = create_plan(&router, &format!("plan-{index}"), *regions).await;
        assert!(
            !arn.is_empty(),
            "case {case:?}: CreatePlan reported no ARN for a plan covering {regions:?}"
        );
        stored.push((arn, *regions));
    }

    // The reference projection: what the account-wide listing reports for the same records.
    let (status, all) = call(&router, "ListPlans", &json!({})).await;
    assert_eq!(
        status, 200,
        "ListPlans expected 200, got {status} with {all}"
    );
    let account_wide = all["plans"].as_array().cloned().unwrap_or_default();

    for region in QUERY_REGIONS {
        let entries = list_in_region(&router, region, None, "every stored plan").await;
        let listed = arns_in(&entries);
        let mut expected: Vec<String> = stored
            .iter()
            .filter(|(_, regions)| regions.contains(region))
            .map(|(arn, _)| arn.clone())
            .collect();
        // The store is keyed by ARN, so a listing of it is in ascending ARN order.
        expected.sort();
        assert_eq!(
            listed, expected,
            "case {region:?}: expected the plans available there {expected:?}, got {listed:?}"
        );

        for entry in &entries {
            let reference = account_wide
                .iter()
                .find(|plan| plan["arn"] == entry["arn"])
                .cloned()
                .unwrap_or(Value::Null);
            assert_eq!(
                entry, &reference,
                "case {region:?}: expected the account-wide projection {reference}, got {entry}"
            );
            assert_eq!(
                entry["owner"],
                json!(ACCOUNT),
                "case {region:?}: expected owner {ACCOUNT} on the AbbreviatedPlan, got {entry}"
            );
            assert!(
                entry["version"].is_string(),
                "case {region:?}: expected version on the AbbreviatedPlan, got {entry}"
            );
            assert!(
                entry["regions"]
                    .as_array()
                    .is_some_and(|regions| regions.iter().any(|covered| covered == region)),
                "case {region:?}: expected an entry whose regions names {region}, got {entry}"
            );
        }
    }
}

/// The listing pages over every plan available in the Region exactly once, whatever the
/// page size, and paging terminates. A plan available only elsewhere is never served and
/// never ends a page.
#[tokio::test]
async fn list_plans_in_region_pages_over_every_available_plan_exactly_once() {
    // Rows differ in how many plans the Region holds, how many are stored elsewhere, and
    // the page size asked for.
    for available in [0usize, 1, 3] {
        for elsewhere in [0usize, 2] {
            for page_size in [None, Some(1usize), Some(2), Some(100)] {
                let case = format!(
                    "{available} plans in the Region, {elsewhere} elsewhere, maxResults \
                     {page_size:?}"
                );
                let router = router();
                let mut expected: BTreeSet<String> = BTreeSet::new();
                for index in 0..available {
                    expected.insert(
                        create_plan(&router, &format!("here-{index}"), ["eu-west-1", "eu-central-1"])
                            .await,
                    );
                }
                for index in 0..elsewhere {
                    create_plan(&router, &format!("away-{index}"), ["us-east-1", "us-west-2"]).await;
                }

                let mut seen: Vec<String> = Vec::new();
                let mut token: Option<String> = None;
                for _ in 0..available + 2 {
                    let mut request = json!({});
                    if let Some(size) = page_size {
                        request["maxResults"] = json!(size);
                    }
                    if let Some(token) = &token {
                        request["nextToken"] = json!(token);
                    }
                    let (status, page) =
                        call_in_region(&router, "eu-west-1", "ListPlansInRegion", &request).await;
                    assert_eq!(
                        status, 200,
                        "case {case}: ListPlansInRegion expected 200, got {status} with {page}"
                    );
                    let page_arns = arns_of(&page);
                    match page_size {
                        // Every page is as full as it can be, except the last one.
                        Some(size) => {
                            let remaining = available - seen.len();
                            assert_eq!(
                                page_arns.len(),
                                remaining.min(size),
                                "case {case}: expected {} entries on this page, got {}",
                                remaining.min(size),
                                page_arns.len()
                            );
                        }
                        // An absent `maxResults` asks for as many as the member's `@range`
                        // allows (100), so one page carries every available plan.
                        None => {
                            assert_eq!(
                                page_arns.len(),
                                available,
                                "case {case}: an absent maxResults expected all {available} \
                                 plans on one page, got {}",
                                page_arns.len()
                            );
                            assert!(
                                page["nextToken"].is_null(),
                                "case {case}: an absent maxResults expected no nextToken, got {}",
                                page["nextToken"]
                            );
                        }
                    }
                    seen.extend(page_arns);
                    token = page["nextToken"].as_str().map(str::to_string);
                    if token.is_none() {
                        break;
                    }
                }

                assert!(
                    token.is_none(),
                    "case {case}: paging did not terminate, still holding {token:?}"
                );
                let unique: BTreeSet<String> = seen.iter().cloned().collect();
                assert_eq!(
                    unique.len(),
                    seen.len(),
                    "case {case}: expected every plan once across the pages, got {seen:?}"
                );
                assert_eq!(
                    unique, expected,
                    "case {case}: expected the plans available in the Region {expected:?}, got \
                     {unique:?}"
                );
            }
        }
    }
}

/// The listing follows the store: a created plan appears in each Region it covers, an
/// update is reported as the record now stands, a delete removes it everywhere, and asking
/// twice changes nothing a later caller sees.
#[tokio::test]
async fn list_plans_in_region_follows_plan_creates_updates_and_deletes() {
    let router = router();
    const COVERED: [&str; 2] = ["eu-west-1", "eu-central-1"];
    const UNCOVERED: &str = "me-south-1";

    for region in COVERED.iter().chain(std::iter::once(&UNCOVERED)) {
        let entries = list_in_region(&router, region, None, "before anything is created").await;
        assert!(
            entries.is_empty(),
            "case \"before anything is created\" in {region}: expected no plans, got {entries:?}"
        );
    }

    let arn = create_plan(&router, "tracked", COVERED).await;
    // A second plan, covering other Regions, so each case also shows what is NOT reported.
    let elsewhere = create_plan(&router, "untracked", ["us-east-1", "us-west-2"]).await;

    // Rows: the write to apply (none for the plan as created), then what the listing must
    // report about the tracked plan's `description` and `recoveryTimeObjectiveMinutes`.
    let updates: Vec<(&str, Value, Value, Value)> = vec![
        ("the plan as created", Value::Null, Value::Null, Value::Null),
        (
            "a description and a recovery time objective",
            json!({
                "arn": arn,
                "executionRole": format!("arn:aws:iam::{ACCOUNT}:role/UpdatedRole"),
                "workflows": [workflow("activate", &["single"])],
                "description": "the plan after its first update",
                "recoveryTimeObjectiveMinutes": 45,
            }),
            json!("the plan after its first update"),
            json!(45),
        ),
        (
            "every optional member cleared again",
            json!({
                "arn": arn,
                "executionRole": format!("arn:aws:iam::{ACCOUNT}:role/FinalRole"),
                "workflows": default_workflows(),
            }),
            Value::Null,
            Value::Null,
        ),
    ];

    for (case, update, description, objective) in updates {
        if !update.is_null() {
            let (status, updated) = call(&router, "UpdatePlan", &update).await;
            assert_eq!(
                status, 200,
                "case {case:?}: UpdatePlan expected 200, got {status} with {updated}"
            );
        }
        let (status, fetched) = call(&router, "GetPlan", &json!({"arn": arn})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPlan expected 200, got {status} with {fetched}"
        );

        for region in COVERED {
            // Ask twice: a report must not change what a later caller sees.
            for attempt in 1..=2 {
                let entries = list_in_region(&router, region, Some(1), case).await;
                let listed = arns_in(&entries);
                assert_eq!(
                    listed,
                    vec![arn.clone()],
                    "case {case:?} in {region} (look {attempt}): expected only {arn}, got \
                     {listed:?}"
                );
                let entry = &entries[0];
                assert_eq!(
                    entry["description"], description,
                    "case {case:?} in {region} (look {attempt}): expected description \
                     {description}, got {entry}"
                );
                assert_eq!(
                    entry["recoveryTimeObjectiveMinutes"], objective,
                    "case {case:?} in {region} (look {attempt}): expected \
                     recoveryTimeObjectiveMinutes {objective}, got {entry}"
                );
                assert_eq!(
                    entry["version"], fetched["plan"]["version"],
                    "case {case:?} in {region} (look {attempt}): expected the stored version {}, \
                     got {entry}",
                    fetched["plan"]["version"]
                );
            }
        }

        let entries = list_in_region(&router, UNCOVERED, None, case).await;
        assert!(
            entries.is_empty(),
            "case {case:?} in {UNCOVERED}: expected no plans available there, got {entries:?}"
        );
    }

    // The other plan is reported from the Regions IT covers, and nothing else is.
    let entries = list_in_region(&router, "us-west-2", None, "the other plan's Region").await;
    let listed = arns_in(&entries);
    assert_eq!(
        listed,
        vec![elsewhere.clone()],
        "case \"the other plan's Region\": expected only {elsewhere}, got {listed:?}"
    );

    let (status, body) = call(&router, "DeletePlan", &json!({"arn": arn})).await;
    assert_eq!(
        status, 200,
        "DeletePlan expected 200, got {status} with {body}"
    );
    for region in COVERED {
        let entries = list_in_region(&router, region, None, "after the plan is deleted").await;
        assert!(
            entries.is_empty(),
            "case \"after the plan is deleted\" in {region}: expected no plans, got {entries:?}"
        );
    }
}
