// SPDX-License-Identifier: CC0-1.0

//! A discovery pass that REACHED an instance EC2 no longer holds stops reporting it, whether
//! or not that pass read the rest of the Region's inventory.
//!
//! The rule under test: a pass records everything the part of the inventory it READ
//! establishes — the discovered instances that part holds, and the removal of a record for
//! an instance it reached and found terminated, which is gone — and leaves alone only what
//! it did not reach. `ListLinuxSubscriptionInstances` "lists the running Amazon EC2
//! instances that were discovered", and `Subscription$InstanceCount` is "the total amount of
//! running instances using this subscription", so a record of an instance the account does
//! not hold any more is reported by neither once a pass has read the page it sat on. Why the
//! pass stopped short of the rest of the inventory decides nothing about the part it did
//! read: a complete read of those same pages establishes exactly what a partial read of them
//! does.
//!
//! The rows span what the rule generalises over: WHY the pass is a partial one — a hop of the
//! walk the owner refused, a walk resuming where an earlier pass stopped, and a walk that
//! spent the budget one pass reads
//! (`discovery::MAX_INVENTORY_PAGES`, so a Region holding more inventory than one pass reads
//! is read by partial passes only) — and WHERE in the inventory the instance that went away
//! sits: on a page that pass read, or on one it never reached, which is the one case an
//! earlier pass's record stays the best evidence there is.
//!
//! The instances and the AMIs are EC2's own, launched and terminated through EC2 itself on
//! the one shared engine (`crate::discovery_from_ec2`); what this suite puts in front of EC2
//! is only HOW IT ANSWERS the pass's inventory hops
//! (`crate::discovery_partial_inventory_read`), so a Region's walk can be cut short at a
//! named hop.

use std::sync::Arc;

use serde_json::json;

use service_com_amazonaws_licensemanagerlinuxsubscriptions_licensemanagerlinuxsubscriptions::state::discovery::MAX_INVENTORY_PAGES;

use crate::discovery_from_ec2::{
    reported_instance_ids, reported_subscriptions, Fleet, ENABLED, RHEL,
};
use crate::discovery_partial_inventory_read::{InventoryHop, InventoryHops, PagedEc2};
use crate::harness::REGION;

/// How many items of the Region's inventory each answered page carries, so a fleet one
/// launch call creates still spans several pages of the pass's walk.
const PAGE: usize = 5;

/// How many instances the discovered Region holds for the rows below: three pages at [`PAGE`]
/// items each, the last of them short, so an instance can be taken away on the first page of
/// the walk, in the middle of it, or on its last page.
const FLEET: usize = 12;

/// How many instances a Region holds for the budget case: one page more than
/// [`MAX_INVENTORY_PAGES`], the pages one pass reads, so EVERY pass over that Region is a
/// partial one — the first spends the budget inside the inventory, and the next resumes the
/// remainder it left.
const FLEET_PAST_ONE_PASS: usize = PAGE * (MAX_INVENTORY_PAGES + 1);

/// One row: why the pass that follows the termination read only part of the Region's
/// inventory, which instance of the fleet was taken away, and whether that pass must have
/// reached it.
struct Row {
    case: &'static str,
    /// The hop of the Region's walk the owner refuses, counted from one over every pass of
    /// the row — which is what makes the pass that runs into it a partial one.
    refused: usize,
    /// How many reports run before the instance is terminated. Each materializes one pass,
    /// so this also decides where in the inventory the pass that follows begins: a pass that
    /// stopped inside the Region is resumed by the next one.
    reports_before: usize,
    /// The instance taken away, as an index into the fleet in instance-id order — which is
    /// the order the owner pages its inventory in, so the index names the page it sits on.
    terminated: usize,
    /// Whether the pass that follows the termination must have reached it, and so must have
    /// stopped reporting it.
    reached: bool,
}

#[tokio::test]
async fn a_partial_pass_stops_reporting_an_instance_it_reached_and_found_gone() {
    let rows = vec![
        Row {
            case: "a hop of the walk is refused, and the gone instance is on a page the \
                   owner answered",
            // The first report reads the Region whole (three hops); the second is refused
            // its second hop, after the page the gone instance sits on was answered.
            refused: 5,
            reports_before: 1,
            terminated: 0,
            reached: true,
        },
        Row {
            case: "a hop of the walk is refused, and the gone instance is on a page the \
                   pass never reached",
            refused: 5,
            reports_before: 1,
            terminated: FLEET - 1,
            reached: false,
        },
        Row {
            case: "the pass resumed the Region's inventory where an earlier one stopped, \
                   and the gone instance is on a page it resumed into",
            // The second report is refused its second hop, so it stops inside the Region
            // after the first page; the third resumes at the remainder — a partial pass
            // because it resumed, every hop of it answered.
            refused: 5,
            reports_before: 2,
            terminated: PAGE + 1,
            reached: true,
        },
    ];

    for row in rows {
        let case = row.case;
        let hops = Arc::new(InventoryHops::new(PAGE, Some((REGION, row.refused))));
        let fleet = Fleet::with_ec2({
            let hops = Arc::clone(&hops);
            move |inner| PagedEc2 {
                inner,
                hop: InventoryHop { hops },
            }
        });
        let image_id = fleet.publish_image(RHEL);
        // Launch order IS instance-id order, which is the order the owner pages its
        // inventory in, so the sorted ids are the pages of the walk in the order it reads
        // them.
        let mut launched = fleet.launch_now(REGION, &image_id, FLEET).await;
        launched.sort();
        // The instance list is of the RUNNING instances, so EC2's own clock is given the
        // time it owes the launches before the pass reads the inventory. Those reads are the
        // row's own, not the pass's hops, which is why the paging and the refusal are armed
        // only now.
        for instance_id in &launched {
            fleet.settled_running(REGION, instance_id).await;
        }
        hops.arm();
        fleet.set_discovery(ENABLED, &[REGION]).await;

        // The reports that fill the store, one pass each. Every launch is running and
        // discovered, so each of them reports the whole fleet.
        for report in 1..=row.reports_before {
            let before = &format!("{case}: report {report}, before the termination");
            let reported = sorted_instances(&fleet, before).await;
            assert_eq!(
                reported, launched,
                "case {before:?}: expected the discovered fleet {launched:?}, got {reported:?}"
            );
        }

        // One instance of the fleet goes away, through EC2 itself. The row's own inventory
        // reads — waiting for the state EC2's clock owes the termination — are bracketed out
        // of the pass's walk, so the refused hop stays a hop of that walk.
        let gone = launched[row.terminated].clone();
        hops.disarm();
        fleet.terminate(REGION, &gone).await;
        hops.arm();

        // ONE report, which materializes ONE more pass — a partial one, however it was cut
        // short.
        let after = &format!("{case}: the report after the termination");
        let reported = sorted_instances(&fleet, after).await;
        let expected: Vec<String> = match row.reached {
            true => launched.iter().filter(|id| **id != gone).cloned().collect(),
            false => launched.clone(),
        };
        let why = match row.reached {
            true => "the pass read the page it sat on, so it established the instance is \
                     gone and must stop reporting it",
            false => "the pass never reached the page it sat on, so what an earlier pass \
                      found there is still the best evidence and the record stays",
        };
        assert_eq!(
            reported, expected,
            "case {after:?}: {why}: expected {expected:?}, got {reported:?}"
        );

        // The sibling list aggregates the same records, so once a pass has read the page the
        // instance sat on the subscription counts the instances the account actually runs —
        // which the pass this very report materializes reads for the rows above where the
        // previous one had not.
        let (name, subscription_type) = RHEL.subscription.expect("the row carries a subscription");
        let running = i64::try_from(FLEET - 1).expect("a small instance count");
        let expected_subscriptions = vec![(
            name.to_string(),
            subscription_type.to_string(),
            running,
        )];
        let subscriptions = reported_subscriptions(&fleet.subscriptions(&json!({})).await, after);
        assert_eq!(
            subscriptions, expected_subscriptions,
            "case {after:?}: the subscription must count the {running} running instances the \
             account holds, got {subscriptions:?}"
        );
    }
}

#[tokio::test]
async fn a_pass_that_spent_its_budget_stops_reporting_an_instance_it_reached_and_found_gone() {
    // No hop is refused: what makes every pass over this Region a partial one is that the
    // Region holds more inventory than one pass reads.
    let hops = Arc::new(InventoryHops::new(PAGE, None));
    let fleet = Fleet::with_ec2({
        let hops = Arc::clone(&hops);
        move |inner| PagedEc2 {
            inner,
            hop: InventoryHop { hops },
        }
    });
    let image_id = fleet.publish_image(RHEL);
    let mut launched = fleet
        .launch_now(REGION, &image_id, FLEET_PAST_ONE_PASS)
        .await;
    launched.sort();
    for instance_id in &launched {
        fleet.settled_running(REGION, instance_id).await;
    }
    hops.arm();
    fleet.set_discovery(ENABLED, &[REGION]).await;

    // The first pass reads the pages its budget allows and leaves the remainder behind.
    let first = "the first pass over a Region holding more inventory than one pass reads";
    let read_by_one_pass = PAGE * MAX_INVENTORY_PAGES;
    let reported = sorted_instances(&fleet, first).await;
    let expected = launched[..read_by_one_pass].to_vec();
    assert_eq!(
        reported, expected,
        "case {first:?}: expected the {read_by_one_pass} instances of the pages it read, got \
         {reported:?}"
    );

    // An instance on the FIRST page goes away: the pass that follows resumes at the
    // remainder, so it does not reach that page.
    let gone = launched[0].clone();
    hops.disarm();
    fleet.terminate(REGION, &gone).await;
    hops.arm();

    let unreached = "the pass that resumed the remainder, which does not reach the first page";
    let reported = sorted_instances(&fleet, unreached).await;
    assert_eq!(
        reported, launched,
        "case {unreached:?}: the pass established nothing about the page the gone instance \
         sits on, so every record stays: expected {launched:?}, got {reported:?}"
    );

    // The pass after it begins the plan afresh and reads those first pages again. It, too,
    // is a partial pass — it spends the same budget inside the same inventory — and it
    // REACHED the gone instance, so the record goes.
    let reached = "the pass that read the first page again, spending its budget as every \
                   pass over this Region does";
    let reported = sorted_instances(&fleet, reached).await;
    let expected: Vec<String> = launched.iter().filter(|id| **id != gone).cloned().collect();
    assert_eq!(
        reported, expected,
        "case {reached:?}: expected {expected:?}, got {reported:?}"
    );
}

/// The instances one report of `ListLinuxSubscriptionInstances` lists, in instance-id order
/// — one report, so one discovery pass.
async fn sorted_instances(fleet: &Fleet, case: &str) -> Vec<String> {
    let mut reported = reported_instance_ids(&fleet.instances(&json!({})).await, case);
    reported.sort();
    reported
}
