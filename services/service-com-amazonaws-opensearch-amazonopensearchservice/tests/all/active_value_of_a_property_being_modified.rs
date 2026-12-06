// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the value a descriptor of a domain reports as IN EFFECT for a
//! property a configuration change is modifying — `ModifyingProperties$ActiveValue`, beside
//! the `PendingValue` the same entry carries.
//!
//! Every case drives the real wire path — a `restJson1` request through the multi-service
//! router into the mounted service — so what is asserted is what a client sees. The harness,
//! the shared change table and the settle poll come from [`super::domain_lifecycle`]; this
//! suite adds no second copy of them.
//!
//! ONE rule:
//!
//! > a change this service accepts is applied over the span the clock owes it, so while that
//! > span is open the configuration the change was applied ON TOP OF is still in effect: each
//! > entry of `ModifyingProperties` reports that earlier value as `ActiveValue` beside the
//! > value the property is moving to as `PendingValue`, rendered the one way a descriptor
//! > renders a property's value — which makes the value in effect the value the LAST change
//! > to land put there, and the empty value only where no change had put anything (the
//! > properties a create establishes).
//!
//! What a client does with it is why both halves matter: `ModifyingProperties` is the one
//! place the control plane states what a change is moving a property FROM and TO, so a
//! console rendering a diff, or a drift detector deciding whether the value it submitted is
//! live yet, reads the pair — and an entry whose active value is empty says nothing is in
//! effect for a property that has a value, which reads as a property being established
//! rather than changed.
//!
//! Neither half is written out here: the value a property is in is read off what the service
//! reported as that property's PENDING value when the change that put it there was accepted,
//! so the rows state the rule rather than this emulator's rendering of any one value. The
//! rows span the whole shared change table ([`super::domain_lifecycle::change_rows`]) — a
//! structure, a policy document, two maps keyed two ways, an enum, a toggle block and the
//! cluster's topology, which the service reports property by property — and the chain case
//! below spans two changes landing one after the other.
//!
//! [`super::provisioning_is_observable_after_a_create`] pins what every reader answers while
//! a domain is being CREATED, where no property has a value in effect yet; this suite is
//! about the change that moves properties a domain already holds.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::DOMAIN_WORK;

use super::domain_lifecycle::{
    change_rows, create_baseline, hold_work, settled_domain, string_member, Emulator,
    CHANGE_LOG_GROUP,
};

/// The entries of a `ModifyingProperties` list, each keyed by the property it reports.
type Reported = BTreeMap<String, Entry>;

/// One entry of `ModifyingProperties` as a client reads it, less the name it is keyed by:
/// the value in effect for the property and the value it is moving to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    active: String,
    pending: String,
}

/// The [`Reported`] view of the `ModifyingProperties` a descriptor carries.
fn entries(descriptor: &Value, case: &str) -> Reported {
    descriptor["ModifyingProperties"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected ModifyingProperties, got {descriptor:?}"))
        .iter()
        .map(|entry| {
            let name = string_member(entry, "Name", case);
            assert!(
                !name.is_empty(),
                "case {case}: expected a named property, got {entry:?}"
            );
            (
                name,
                Entry {
                    active: string_member(entry, "ActiveValue", case),
                    pending: string_member(entry, "PendingValue", case),
                },
            )
        })
        .collect()
}

/// The `ModifyingProperties` `DescribeDomain` reports for `name`.
async fn modifying(emulator: &Emulator, name: &str, case: &str) -> Reported {
    let answer = emulator.describe(name).await;
    assert_eq!(
        answer.status, 200,
        "case {case} (DescribeDomain): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    entries(&answer.body["DomainStatus"], case)
}

/// The same list as the domain's CONFIGURATION reports it, so the two descriptors are held
/// to one rule rather than to a renderer each.
async fn modifying_in_config(emulator: &Emulator, name: &str, case: &str) -> Reported {
    let answer = emulator.describe_config(name).await;
    assert_eq!(
        answer.status, 200,
        "case {case} (DescribeDomainConfig): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    entries(&answer.body["DomainConfig"], case)
}

/// `UpdateDomainConfig` setting `option` to `value` on `name`, asserting it was accepted,
/// and then holding the change it started in flight for the span work on a domain is owed —
/// so the reads a case takes next are of the record resting in the state the update left it
/// in rather than of a record racing the host.
async fn update_held(emulator: &Emulator, name: &str, option: &str, value: &Value, case: &str) {
    let answer = emulator
        .update_config(name, json!({ option: value.clone() }))
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case} (UpdateDomainConfig): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    hold_work(emulator, name, DOMAIN_WORK);
}

/// RULE: while a change on a domain that already holds a configuration is in flight, each
/// entry of `ModifyingProperties` reports the value that configuration held for the property
/// as the value in effect — which is the value the create that established it reported as
/// pending — beside the value the change is moving it to, and reports the empty value only
/// where nothing was in effect.
#[tokio::test]
async fn a_change_reports_the_value_in_effect_beside_the_value_it_is_moving_to() {
    let emulator = Emulator::with_log_groups();
    // The log-publishing row of the shared table publishes to a log group, which has to
    // exist before an option enabling it is accepted.
    emulator.created_log_group(CHANGE_LOG_GROUP).await;
    let rows = change_rows();

    // What each domain's create ESTABLISHED, read off the create's own report of the change
    // it started: the properties that change was applying, with the value each was moving
    // to. Nothing was in effect before a create, so every entry of it reports the empty
    // active value.
    let mut established: Vec<Reported> = Vec::new();
    for (index, (option, _, _)) in rows.iter().enumerate() {
        let name = format!("in-effect-{index}");
        let case = format!("{option} (the create that established the configuration)");
        create_baseline(&emulator, &name).await;
        // Held resting in the state the create left it in, so the read below is of the
        // projection rather than of however fast the host runs; the wait further down then
        // lands it.
        hold_work(&emulator, &name, DOMAIN_WORK);
        let created = modifying(&emulator, &name, &case).await;
        assert!(
            !created.is_empty(),
            "case {case}: expected the properties the create is establishing, got {created:?}"
        );
        for (property, entry) in &created {
            assert_eq!(
                entry.active, "",
                "case {case} ({property}): a property a create establishes had no value in \
                 effect before it, got {entry:?}"
            );
        }
        established.push(created);
    }

    // Every domain is settled before the change under test: the change a create starts is
    // not one that was applied on top of anything.
    for index in 0..rows.len() {
        settled_domain(&emulator, &format!("in-effect-{index}")).await;
    }

    for (index, (option, value, _)) in rows.iter().enumerate() {
        let name = format!("in-effect-{index}");
        let case = format!("{option} (a change on the configuration the domain holds)");
        update_held(&emulator, &name, option, value, &case).await;

        let reported = modifying(&emulator, &name, &case).await;
        assert!(
            !reported.is_empty(),
            "case {case}: expected the properties the change is modifying, got {reported:?}"
        );
        // Each property's value in effect is the one the configuration held — the value the
        // create reported this property moving to — and the value it is moving to now is
        // reported beside it.
        for (property, entry) in &reported {
            let before = established[index].get(property).unwrap_or_else(|| {
                panic!(
                    "case {case} ({property}): expected the create to have established the \
                     property, which it reported as {:?}",
                    established[index]
                )
            });
            assert_eq!(
                entry.active, before.pending,
                "case {case} ({property}): expected the value the configuration holds ({:?}) \
                 in effect, got {entry:?}",
                before.pending
            );
        }
        // And the change really is moving something: at least one property's value in
        // effect is NOT the value it is moving to, so the two halves of an entry are two
        // readings rather than one repeated.
        assert!(
            reported.values().any(|entry| entry.active != entry.pending),
            "case {case}: expected a property whose value the change moves, got {reported:?}"
        );
        // The domain's configuration reports the same entries as the domain itself: one
        // rule, not a renderer per surface.
        assert_eq!(
            modifying_in_config(&emulator, &name, &case).await,
            reported,
            "case {case} (DescribeDomainConfig): expected the entries the domain reports"
        );
        // A read reports the change; it does not move it on.
        assert_eq!(
            modifying(&emulator, &name, &case).await,
            reported,
            "case {case}: expected a second read to report the same entries"
        );
    }

    // Once each change has landed nothing is being modified any more, so no value is
    // reported in effect or pending for anything.
    for (index, (option, _, _)) in rows.iter().enumerate() {
        let name = format!("in-effect-{index}");
        let case = format!("{option} (settled)");
        let settled = settled_domain(&emulator, &name).await;
        assert!(
            entries(&settled, &case).is_empty(),
            "case {case}: a domain with no change in flight modifies nothing, got {:?}",
            settled["ModifyingProperties"]
        );
    }
}

/// The data node counts the chain case resizes its cluster to, in order — neither of them
/// the count the baseline create gives the cluster, so the value in effect for the second
/// change can only be the value the first change put there.
const CHAIN_INSTANCE_COUNTS: [i64; 2] = [4, 6];

/// RULE (the chain): the value in effect for a property is the value the last change to LAND
/// put there — so the second change of a chain reports as active exactly what the first
/// reported as pending, not what the domain was created with.
#[tokio::test]
async fn the_value_in_effect_is_what_the_last_change_to_land_put_there() {
    let emulator = Emulator::new();
    let name = "in-effect-chain";
    let property = "ClusterConfig.InstanceCount";

    // The count the create gives the cluster, which is what the FIRST change of the chain
    // moves the domain away from.
    let created = create_baseline(&emulator, name).await;
    let created_count = created["ClusterConfig"]["InstanceCount"]
        .as_i64()
        .unwrap_or_else(|| panic!("case the chain: expected the count the create set, got {created:?}"));
    assert!(
        !CHAIN_INSTANCE_COUNTS.contains(&created_count),
        "case the chain: expected the create's count ({created_count}) to differ from every \
         count the chain resizes to"
    );
    settled_domain(&emulator, name).await;

    let mut in_effect = created_count;
    for count in CHAIN_INSTANCE_COUNTS {
        let case = format!("a cluster resized to {count} data nodes");
        update_held(
            &emulator,
            name,
            "ClusterConfig",
            &json!({ "InstanceCount": count }),
            &case,
        )
        .await;
        let reported = modifying(&emulator, name, &case).await;
        let entry = reported
            .get(property)
            .unwrap_or_else(|| panic!("case {case}: expected {property} among {reported:?}"));
        assert_eq!(
            entry,
            &Entry {
                active: in_effect.to_string(),
                pending: count.to_string(),
            },
            "case {case} ({property}): expected the count in effect beside the one it is \
             moving to, got {entry:?}"
        );
        // The change lands, which is what makes its pending value the one in effect for the
        // change after it. Polled for — the condition a client waits on — rather than
        // waited out.
        settled_domain(&emulator, name).await;
        in_effect = count;
    }

    // And the cluster really was resized twice: the configuration holds the last count, and
    // nothing is left in flight on the domain.
    let answer = emulator.describe_config(name).await;
    assert_eq!(
        answer.body["DomainConfig"]["ClusterConfig"]["Options"]["InstanceCount"].as_i64(),
        CHAIN_INSTANCE_COUNTS.last().copied(),
        "case the chain (DescribeDomainConfig): expected the count the last change landed, got \
         {:?}",
        answer.body["DomainConfig"]["ClusterConfig"]
    );
    assert!(
        entries(&settled_domain(&emulator, name).await, "the chain").is_empty(),
        "case the chain: a domain with no change in flight modifies nothing"
    );
}
