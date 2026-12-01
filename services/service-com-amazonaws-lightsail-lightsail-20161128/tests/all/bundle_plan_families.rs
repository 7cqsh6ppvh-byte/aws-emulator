// SPDX-License-Identifier: CC0-1.0

//! `GetBundles` — the plan FAMILIES the published instance-plan catalog reports.
//!
//! Every wire case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk, the
//! handler and the awsJson error envelope are all exercised rather than bypassed.
//!
//! The rule under test: the catalog is published family by family, and a page
//! reports EVERY family it publishes — a plan of one family carries that family's
//! own id token, hardware profile and price, not the figures of its namesake in
//! another family, and a size is a separate plan in each family that sells it. So
//! a client enumerating plans sees every published family, and a plan it names
//! from one of them resolves for a create.
//!
//! The cases are tables spanning what the rule generalises over: every size of the
//! memory-optimized family the catalog publishes, both families at each size they
//! share, the columns a family is and is not published in, and a create from a
//! plan of the family the general-purpose table does not hold.
//!
//! The HTTP harness, the paged walk and the state poll are the ones
//! `instance_lifecycle.rs` already has.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::instance_lifecycle::{wait_for_state, Emulator};

/// The one value of the modelled `InstancePlatform` enum the memory-optimized
/// family is published on.
const LINUX_UNIX: &str = "LINUX_UNIX";

/// The token every bundle id of the memory-optimized family opens with, and the
/// generation its ids carry — written out here rather than read off the crate, so
/// this suite pins the id form.
///
/// SOURCE: the memory-optimized bundle ids a recorded `GetBundles` answer reports
/// (`m_large_1_0`, `m_xlarge_1_0`, `m_2xlarge_1_0`, …).
const MEMORY_PREFIX: &str = "m";
const MEMORY_GENERATION: &str = "1_0";

/// The generation the general-purpose family's ids carry.
const GENERAL_PURPOSE_GENERATION: &str = "3_0";

/// One published plan of the memory-optimized family.
///
/// SOURCE: the recorded `GetBundles` answer, which names both rows' figures: the
/// `m_large_1_0` row in full — 2 vCPUs, 16 GB of RAM, a 160 GB SSD, 5,120 GB of
/// monthly transfer, power 3,000, $74 a month, one public IPv4 address,
/// `LINUX_UNIX`, active — and the `m_xlarge_1_0` row's 4 vCPUs, 32 GB, 320 GB,
/// power 4,000, 6,144 GB of transfer and $144. The family's further sizes are
/// named by id only in any source this suite can read, so the catalog publishes
/// none of them and this table pins none.
struct MemoryPlan {
    size: &'static str,
    name: &'static str,
    cpu_count: i64,
    ram_size_in_gb: f64,
    disk_size_in_gb: i64,
    transfer_per_month_in_gb: i64,
    power: i64,
    price: f64,
}

/// Every size the catalog publishes for the family, smallest first — the rows
/// differ along what the rule generalises over: the size (and so the vCPU count,
/// RAM, SSD, transfer, power and price), including the size at which the family's
/// vCPU count starts doubling.
const MEMORY_PLANS: &[MemoryPlan] = &[
    MemoryPlan {
        size: "large",
        name: "Large",
        cpu_count: 2,
        ram_size_in_gb: 16.0,
        disk_size_in_gb: 160,
        transfer_per_month_in_gb: 5_120,
        power: 3_000,
        price: 74.0,
    },
    MemoryPlan {
        size: "xlarge",
        name: "Xlarge",
        cpu_count: 4,
        ram_size_in_gb: 32.0,
        disk_size_in_gb: 320,
        transfer_per_month_in_gb: 6_144,
        power: 4_000,
        price: 144.0,
    },
];

impl MemoryPlan {
    /// The id this plan is published under: the family's token, the size, then the
    /// family's generation.
    fn bundle_id(&self) -> String {
        format!("{MEMORY_PREFIX}_{}_{MEMORY_GENERATION}", self.size)
    }

    /// The id the general-purpose plan of the same size is published under.
    fn general_purpose_bundle_id(&self) -> String {
        format!("{}_{GENERAL_PURPOSE_GENERATION}", self.size)
    }
}

/// Whether a reported dollar figure is `expected`, to the cent.
fn is_price(reported: Option<f64>, expected: f64) -> bool {
    reported.is_some_and(|price| (price - expected).abs() < 0.005)
}

/// Whether a reported GB figure is `expected`, to a hundredth of a GB.
fn is_gb(reported: Option<f64>, expected: f64) -> bool {
    reported.is_some_and(|size| (size - expected).abs() < 0.01)
}

/// One page of the plan catalog: the page's bundles and its `nextPageToken`.
async fn page(emulator: &Emulator, request: Value) -> (Vec<Value>, Option<String>) {
    let case = request.clone();
    let body = emulator.ok("GetBundles", request).await;
    let bundles = body["bundles"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a bundles array, got {body:?}"))
        .clone();
    (bundles, body["nextPageToken"].as_str().map(str::to_string))
}

/// Every bundle the paged walk from `request` reports, in page order.
async fn walk(emulator: &Emulator, request: Value) -> Vec<Value> {
    let mut bundles = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let mut body = request.clone();
        if let Some(token) = &token {
            body["pageToken"] = json!(token);
        }
        let (reported, next) = page(emulator, body).await;
        bundles.extend(reported);
        pages += 1;
        assert!(
            pages < 100,
            "case {request:?}: the walk did not terminate after {pages} pages"
        );
        match next {
            Some(next) => token = Some(next),
            None => break,
        }
    }
    bundles
}

/// The reported plan whose id is `bundle_id`, or `None`.
fn plan_of(bundles: &[Value], bundle_id: &str) -> Option<Value> {
    bundles
        .iter()
        .find(|bundle| bundle["bundleId"].as_str() == Some(bundle_id))
        .cloned()
}

/// RULE: a page reports every family the catalog publishes, each plan with its own
/// family's figures — so the memory-optimized plans are reported beside the
/// general-purpose ones rather than left out of the catalog.
#[tokio::test]
async fn the_catalog_reports_every_plan_of_the_memory_optimized_family() {
    let emulator = Emulator::new();

    // Rows: the default slice and the one that includes retired plans. Neither
    // hides a published family.
    for request in [json!({}), json!({"includeInactive": true})] {
        let bundles = walk(&emulator, request.clone()).await;
        let reported: Vec<String> = bundles
            .iter()
            .filter_map(|bundle| bundle["bundleId"].as_str().map(str::to_string))
            .collect();

        for want in MEMORY_PLANS {
            let case = want.bundle_id();
            let found = plan_of(&bundles, &case).unwrap_or_else(|| {
                panic!(
                    "case {case} with {request:?}: expected the catalog to publish this plan, got \
                     {reported:?}"
                )
            });

            for (member, expected, got) in [
                ("cpuCount", want.cpu_count, found["cpuCount"].as_i64()),
                (
                    "diskSizeInGb",
                    want.disk_size_in_gb,
                    found["diskSizeInGb"].as_i64(),
                ),
                (
                    "transferPerMonthInGb",
                    want.transfer_per_month_in_gb,
                    found["transferPerMonthInGb"].as_i64(),
                ),
                ("power", want.power, found["power"].as_i64()),
                (
                    "publicIpv4AddressCount",
                    1,
                    found["publicIpv4AddressCount"].as_i64(),
                ),
            ] {
                assert_eq!(
                    got,
                    Some(expected),
                    "case {case}: expected {member} {expected}, got {got:?}"
                );
            }
            assert!(
                is_gb(found["ramSizeInGb"].as_f64(), want.ram_size_in_gb),
                "case {case}: expected {} GB of RAM, got {:?}",
                want.ram_size_in_gb,
                found["ramSizeInGb"]
            );
            assert!(
                is_price(found["price"].as_f64(), want.price),
                "case {case}: expected the family's monthly price {}, got {:?}",
                want.price,
                found["price"]
            );
            assert_eq!(
                found["instanceType"].as_str(),
                Some(want.size),
                "case {case}: expected the size token as instanceType, got {found:?}"
            );
            assert_eq!(
                found["name"].as_str(),
                Some(want.name),
                "case {case}: expected the friendly name {:?}, got {found:?}",
                want.name
            );
            assert_eq!(
                found["supportedPlatforms"],
                json!([LINUX_UNIX]),
                "case {case}: expected exactly the platform the family is sold on, got {found:?}"
            );
            assert_eq!(
                found["isActive"].as_bool(),
                Some(true),
                "case {case}: expected a plan the family still sells, got {found:?}"
            );
        }

        // Adding a family hides none of the other: the general-purpose plans are
        // still all reported, and no id is reported twice.
        for want in MEMORY_PLANS {
            let case = want.general_purpose_bundle_id();
            assert!(
                reported.contains(&case),
                "case {case}: the general-purpose family must still be reported whole, got \
                 {reported:?}"
            );
        }
        let unique: BTreeSet<&String> = reported.iter().collect();
        assert_eq!(
            unique.len(),
            reported.len(),
            "case {request:?}: a plan was reported twice, got {reported:?}"
        );
    }

    // The published catalog is answered WHOLE in one page, with no next page
    // token: the family is reported in the first page a default request gets,
    // never left for a page the recorded answer does not announce.
    let (first_page, next) = page(&emulator, json!({})).await;
    assert_eq!(
        next, None,
        "case the default page: the published catalog is answered whole, got {next:?}"
    );
    for want in MEMORY_PLANS {
        let case = want.bundle_id();
        assert!(
            plan_of(&first_page, &case).is_some(),
            "case {case}: expected it in the one page the catalog is answered in, got {} plans",
            first_page.len()
        );
    }
}

/// RULE: a plan of one family is not its namesake in another — at a size two
/// families share, each reports its own family's hardware and price.
#[tokio::test]
async fn a_plan_of_a_family_carries_that_family_s_profile_not_its_namesake_s() {
    let emulator = Emulator::new();
    let bundles = walk(&emulator, json!({"includeInactive": true})).await;

    for want in MEMORY_PLANS {
        let case = want.bundle_id();
        let general_purpose_id = want.general_purpose_bundle_id();
        let memory = plan_of(&bundles, &case)
            .unwrap_or_else(|| panic!("case {case}: expected the memory-optimized plan"));
        let general_purpose = plan_of(&bundles, &general_purpose_id).unwrap_or_else(|| {
            panic!("case {case}: expected the general-purpose plan {general_purpose_id}")
        });

        // The two are different plans with different ids, and the memory-optimized
        // one carries twice the RAM at the same compute and storage.
        assert_ne!(
            case, general_purpose_id,
            "case {case}: the two families' plans of a size are different bundles"
        );
        let general_purpose_ram = general_purpose["ramSizeInGb"].as_f64().unwrap_or_default();
        assert!(
            is_gb(memory["ramSizeInGb"].as_f64(), general_purpose_ram * 2.0),
            "case {case}: expected twice the {general_purpose_id} plan's {general_purpose_ram} GB, \
             got {:?}",
            memory["ramSizeInGb"]
        );
        for member in [
            "cpuCount",
            "diskSizeInGb",
            "transferPerMonthInGb",
            "power",
            "instanceType",
            "name",
        ] {
            assert_eq!(
                memory[member], general_purpose[member],
                "case {case}: the two families share the size's {member}, got {memory:?} against \
                 {general_purpose:?}"
            );
        }

        // And the plan costs more than its general-purpose namesake: the RAM it
        // adds is what the family charges for, so the two columns cannot be the
        // same price.
        let general_purpose_price = general_purpose["price"].as_f64().unwrap_or_default();
        let memory_price = memory["price"].as_f64().unwrap_or_default();
        assert!(
            memory_price > general_purpose_price,
            "case {case}: the plan carries more RAM than {general_purpose_id}, so it costs more \
             than {general_purpose_price}, got {memory_price}"
        );
    }
}

/// RULE: a family is reported in the columns the plan table prices it in and in no
/// other — the memory-optimized family is sold on Linux/Unix with a public IPv4
/// address, so no Windows and no IPv6-only row of it is published.
#[tokio::test]
async fn the_memory_optimized_family_is_reported_only_in_the_column_it_is_sold_in() {
    let emulator = Emulator::new();
    let bundles = walk(&emulator, json!({"includeInactive": true})).await;

    let family_ids: Vec<String> = bundles
        .iter()
        .filter_map(|bundle| bundle["bundleId"].as_str())
        .filter(|id| id.starts_with(&format!("{MEMORY_PREFIX}_")))
        .map(str::to_string)
        .collect();

    assert_eq!(
        family_ids.len(),
        MEMORY_PLANS.len(),
        "case the whole catalog: expected one row per published size of the family, got \
         {family_ids:?}"
    );
    for id in &family_ids {
        // Rows: the two column tokens a plan id carries where the table sells the
        // plan in that column.
        for token in ["_win_", "_ipv6_"] {
            assert!(
                !id.contains(token),
                "case {id}: the plan table prices this family in no {token:?} column, so no such \
                 plan may be reported"
            );
        }
        let reported = plan_of(&bundles, id).unwrap_or_else(|| panic!("case {id}: just reported"));
        assert_eq!(
            reported["publicIpv4AddressCount"].as_i64(),
            Some(1),
            "case {id}: a plan of this family includes the one public IPv4 address, got {reported:?}"
        );
    }
}

/// RULE: a plan the catalog reports can be created from, and the instance then
/// reports that plan's own hardware — so the family resolves for a create and not
/// only in the listing.
#[tokio::test]
async fn an_instance_created_on_a_plan_of_the_family_reports_that_plan_s_hardware() {
    let emulator = Emulator::new();
    let bundles = walk(&emulator, json!({})).await;

    // Rows: both sizes the family publishes — each created from a Linux/Unix
    // blueprint, the platform the family is sold on.
    for (index, size) in ["large", "xlarge"].iter().enumerate() {
        let want = MEMORY_PLANS
            .iter()
            .find(|plan| plan.size == *size)
            .unwrap_or_else(|| panic!("case {size}: the family publishes this size"));
        let bundle_id = want.bundle_id();
        let case = bundle_id.clone();
        let reported = plan_of(&bundles, &bundle_id)
            .unwrap_or_else(|| panic!("case {case}: expected the catalog to report it"));

        let name = format!("memory-plan-reader-{index}");
        emulator
            .ok(
                "CreateInstances",
                json!({
                    "instanceNames": [name],
                    "availabilityZone": "us-east-1a",
                    "blueprintId": "amazon_linux_2023",
                    "bundleId": bundle_id,
                }),
            )
            .await;
        let instance = emulator
            .ok("GetInstance", json!({"instanceName": name}))
            .await["instance"]
            .clone();

        assert_eq!(
            instance["bundleId"].as_str(),
            Some(bundle_id.as_str()),
            "case {case}: the instance must report the plan it was created on, got {instance:?}"
        );
        assert_eq!(
            instance["hardware"]["cpuCount"], reported["cpuCount"],
            "case {case}: expected the plan's vCPU count, got {instance:?}"
        );
        assert!(
            is_gb(
                instance["hardware"]["ramSizeInGb"].as_f64(),
                want.ram_size_in_gb
            ),
            "case {case}: expected the plan's {} GB of RAM, got {instance:?}",
            want.ram_size_in_gb
        );
        assert_eq!(
            instance["hardware"]["disks"][0]["sizeInGb"], reported["diskSizeInGb"],
            "case {case}: expected the plan's SSD as the system disk, got {instance:?}"
        );
        assert_eq!(
            instance["networking"]["monthlyTransfer"]["gbPerMonthAllocated"],
            reported["transferPerMonthInGb"],
            "case {case}: expected the plan's monthly transfer, got {instance:?}"
        );
    }
}

/// RULE: the "newer-generation equivalent" of a plan is a plan of the SAME family
/// — `auto` on an instance running a memory-optimized plan leaves it on that
/// family, never on the same-named general-purpose plan, whose hardware is not the
/// one the instance was sized for.
#[tokio::test]
async fn the_generation_equivalent_of_a_plan_stays_in_its_own_family() {
    let emulator = Emulator::new();
    let name = "memory-plan-auto";
    let bundle_id = format!("{MEMORY_PREFIX}_large_{MEMORY_GENERATION}");

    emulator
        .ok(
            "CreateInstances",
            json!({
                "instanceNames": [name],
                "availabilityZone": "us-east-1a",
                "blueprintId": "amazon_linux_2023",
                "bundleId": bundle_id,
            }),
        )
        .await;
    wait_for_state(&emulator, name, "running").await;
    emulator
        .ok("StopInstance", json!({"instanceName": name}))
        .await;
    wait_for_state(&emulator, name, "stopped").await;

    emulator
        .ok(
            "StartInstance",
            json!({"instanceName": name, "attributeUpdates": {"bundleId": "auto"}}),
        )
        .await;

    let instance = emulator
        .ok("GetInstance", json!({"instanceName": name}))
        .await["instance"]
        .clone();
    assert_eq!(
        instance["bundleId"].as_str(),
        Some(bundle_id.as_str()),
        "case auto on {bundle_id}: expected the equivalent plan of its own family, got {instance:?}"
    );
    let want = MEMORY_PLANS
        .iter()
        .find(|plan| plan.size == "large")
        .expect("the family publishes this size");
    assert!(
        is_gb(
            instance["hardware"]["ramSizeInGb"].as_f64(),
            want.ram_size_in_gb
        ),
        "case auto on {bundle_id}: expected the family's {} GB of RAM, got {instance:?}",
        want.ram_size_in_gb
    );
}
