// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHAT the published hardware catalog carries, driven over the
//! wire through the same front door as every other suite (the harness in
//! [`crate::site_and_outpost_lifecycle`]).
//!
//! The rule under test, stated once and then exercised over a SET of inputs: a read of
//! the catalog publishes the service's own catalog of orderable hardware
//! configurations, and every entry of it is ONE configuration — one piece of hardware
//! with its own power draw, weight, status, uplink and storage options, scaling type
//! and EC2 capacity. That capacity is what the hardware is BUILT OUT OF: whole hosts
//! of one or two instance families, each with that configuration's own quantity. It is
//! therefore never a projection of the instance types a generation runs, and a
//! `Quantity` is never a figure computed from one capacity total: two configurations
//! that carry hosts of the same family publish their own quantity of it.
//!
//! The rows below span what the rule generalises over: both modelled item classes,
//! configurations built out of one family and out of two, published and no longer
//! offered statuses, every family the catalog carries capacity of, and a family
//! nothing publishes.
//!
//! What the operation's filters, pages and refusals do with that catalog is
//! [`crate::catalog_items`]; the per-SKU read of one entry is
//! [`crate::get_catalog_item`].

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::site_and_outpost_lifecycle::{query_value, segment, text, Outposts};

/// How many instance families one published configuration carries capacity of at
/// most.
///
/// A published item is one piece of hardware built out of whole hosts, so it carries a
/// specific, small number of hosts of one family or of two — never one host of every
/// family the hardware's generation runs.
const MAX_FAMILIES: usize = 2;

/// A well-formed modelled `Family` (pattern `^[a-z0-9]+[a-z0-9-]*[a-z0-9]+$`, length
/// 1..10, from `smithy_query(query="shape", shape="EC2Capacity")`) that no published
/// configuration is expected to carry capacity of. Checked against the catalog itself
/// before it is used.
const ABSENT_FAMILY: &str = "u7in";

/// The `CatalogItems` of one answer.
fn items(output: &Value) -> Vec<Value> {
    output
        .get("CatalogItems")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The whole published catalog, in the order the operation reports it — the page size
/// is the modelled `MaxResults` maximum, so one call exhausts it.
async fn catalog(outposts: &Outposts) -> Vec<Value> {
    items(
        &outposts
            .ok("GET", "/catalog/items?MaxResults=1000", None)
            .await,
    )
}

/// The `EC2Capacities` one item reports.
fn capacities(item: &Value) -> Vec<Value> {
    item.get("EC2Capacities")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The instance families one item carries capacity of, in the order it reports them.
fn families_of(item: &Value) -> Vec<String> {
    capacities(item)
        .iter()
        .map(|capacity| text(capacity, "Family"))
        .collect()
}

/// The `Quantity` one published capacity reports, as the whole number of hosts it is.
fn quantity_of(capacity: &Value) -> i64 {
    text(capacity, "Quantity")
        .parse::<i64>()
        .unwrap_or_else(|_| panic!("Quantity must be a whole count, got {capacity:?}"))
}

/// The `CatalogItemId` of every item of one answer, in the order it reported them.
fn ids(answer: &[Value]) -> Vec<String> {
    answer
        .iter()
        .map(|item| text(item, "CatalogItemId"))
        .collect()
}

/// The whole host of every family this service holds specifications for, as `(family,
/// size suffix, vCPUs)`: the largest size of the family, which is the size one
/// physical host of it is.
///
/// Read off the service's own specification table
/// ([`crate::instance_type_catalogs::specifications`]) rather than spelled out, so a
/// published capacity is checked against the hardware this service publishes rather
/// than against a copy of it.
fn whole_hosts() -> BTreeMap<String, (String, i64)> {
    let mut largest: BTreeMap<String, (String, i64)> = BTreeMap::new();
    for entry in crate::instance_type_catalogs::specifications() {
        let instance_type = text(&entry, "InstanceType");
        let Some((family, size)) = instance_type.split_once('.') else {
            continue;
        };
        let vcpus = entry
            .get("VCPUs")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let host = largest
            .entry(family.to_string())
            .or_insert_with(|| (size.to_string(), vcpus));
        if vcpus > host.1 {
            *host = (size.to_string(), vcpus);
        }
    }
    largest
}

/// Rule: every published item is the capacity of ONE piece of hardware — whole hosts
/// of one or two families, each family once, each quantity a whole positive count of
/// that family's whole host.
#[tokio::test]
async fn every_published_item_carries_the_capacity_of_one_piece_of_hardware() {
    let outposts = Outposts::new();
    let published = catalog(&outposts).await;
    let hosts = whole_hosts();

    assert!(
        published.len() > MAX_FAMILIES,
        "the service publishes a catalog of configurations, got {published:?}"
    );

    // How many families the catalog carries capacity of per class: the family set of a
    // whole class of hardware, which is what a configuration of that class must NOT be
    // a projection of.
    let mut families_per_class: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for item in &published {
        families_per_class
            .entry(text(item, "ItemClass"))
            .or_default()
            .extend(families_of(item));
    }

    let mut counts: BTreeSet<usize> = BTreeSet::new();
    for item in &published {
        let case = text(item, "CatalogItemId");
        let published_families = families_of(item);
        assert!(
            !published_families.is_empty() && published_families.len() <= MAX_FAMILIES,
            "case {case:?}: a configuration is built out of whole hosts of at most \
             {MAX_FAMILIES} families, got {published_families:?}"
        );
        assert_eq!(
            published_families.iter().collect::<BTreeSet<_>>().len(),
            published_families.len(),
            "case {case:?}: a family's capacity is published once, got {published_families:?}"
        );
        counts.insert(published_families.len());

        for capacity in capacities(item) {
            let family = text(&capacity, "Family");
            let (max_size, _) = hosts.get(&family).cloned().unwrap_or_else(|| {
                panic!(
                    "case {case:?}: {family:?} must be a family this service holds \
                     specifications for, got {capacity:?}"
                )
            });
            assert_eq!(
                text(&capacity, "MaxSize"),
                max_size,
                "case {case:?}: a published capacity names that family's whole host, got \
                 {capacity:?}"
            );
            let quantity = quantity_of(&capacity);
            assert!(
                quantity >= 1,
                "case {case:?}: a configuration carries at least one whole host of a \
                 family it publishes, got {quantity}"
            );
        }

        // A configuration is not the family list of its hardware: where a class of
        // hardware runs more families than one configuration is built out of, no
        // configuration publishes them all.
        let class = text(item, "ItemClass");
        let of_class = families_per_class.get(&class).cloned().unwrap_or_default();
        if of_class.len() > MAX_FAMILIES {
            assert!(
                published_families.len() < of_class.len(),
                "case {case:?}: a configuration publishes the capacity it is built out of, \
                 not every family {class:?} hardware runs, got {published_families:?} \
                 against {of_class:?}"
            );
        }
    }

    // The rule generalises over how many families one configuration is built out of,
    // so the catalog has to exercise both.
    assert!(
        counts.contains(&1) && counts.contains(&MAX_FAMILIES),
        "the catalog must publish configurations built out of one family and out of \
         {MAX_FAMILIES}, got family counts {counts:?}"
    );
}

/// Rule: a `Quantity` is the configuration's OWN figure — two configurations that
/// carry hosts of the same family publish their own count of them, so the figure is
/// neither the family's nor computed from one capacity total.
#[tokio::test]
async fn a_published_quantity_is_the_configurations_own_figure() {
    let outposts = Outposts::new();
    let published = catalog(&outposts).await;

    // Every quantity each family is published at, by family: the table the rule is
    // asserted over, one row per family the catalog carries capacity of.
    let mut by_family: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    for item in &published {
        for capacity in capacities(item) {
            by_family
                .entry(text(&capacity, "Family"))
                .or_default()
                .insert(quantity_of(&capacity));
        }
    }
    assert!(
        !by_family.is_empty(),
        "the catalog must publish EC2 capacity, got {published:?}"
    );

    let varying: Vec<&String> = by_family
        .iter()
        .filter(|(_, quantities)| quantities.len() > 1)
        .map(|(family, _)| family)
        .collect();
    assert!(
        !varying.is_empty(),
        "a configuration's own quantity of a family must differ between configurations, \
         got {by_family:?}"
    );

    // A configuration built out of a single whole host and one built out of several of
    // the same family are both configurations: the figure is the hardware's, not a
    // function of the family's host size.
    let single_host = by_family
        .iter()
        .find(|(_, quantities)| quantities.contains(&1) && quantities.iter().any(|count| *count > 1));
    assert!(
        single_host.is_some(),
        "the catalog must publish a configuration carrying one whole host of a family and \
         another carrying several, got {by_family:?}"
    );
}

/// Rule: each published configuration reports its own facts, and the catalog is a SET
/// of configurations — no two of them are the same hardware, and each reads back whole
/// through the per-SKU reader.
#[tokio::test]
async fn each_published_configuration_reports_its_own_facts_and_reads_back_whole() {
    let outposts = Outposts::new();
    let published = catalog(&outposts).await;

    let mut seen: BTreeSet<String> = BTreeSet::new();
    for item in &published {
        let case = text(item, "CatalogItemId");
        // Every fact of the hardware except its published id: two rows agreeing on all
        // of them would be one configuration published twice.
        let mut facts = item.clone();
        if let Some(object) = facts.as_object_mut() {
            object.remove("CatalogItemId");
        }
        assert!(
            seen.insert(facts.to_string()),
            "case {case:?}: no two published items are the same configuration, got {facts:?}"
        );

        let read = outposts
            .ok("GET", &format!("/catalog/item/{}", segment(&case)), None)
            .await["CatalogItem"]
            .clone();
        assert_eq!(
            &read, item,
            "case {case:?}: the per-SKU read reports the catalog's own entry {item:?}, got \
             {read:?}"
        );
    }

    // The published figures are the hardware's own: configurations built out of the
    // same family do not all draw the same power or weigh the same.
    let mut power_by_family: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for item in &published {
        for family in families_of(item) {
            power_by_family.entry(family).or_default().insert(format!(
                "{:?}/{:?}",
                item.get("PowerKva"),
                item.get("WeightLbs")
            ));
        }
    }
    assert!(
        power_by_family
            .values()
            .any(|figures| figures.len() > 1),
        "a configuration's power draw and weight are its own hardware's figures, so \
         configurations carrying one family must not all report one pair, got \
         {power_by_family:?}"
    );

    // Reading the catalog changes nothing a later caller sees.
    assert_eq!(
        ids(&catalog(&outposts).await),
        ids(&published),
        "reading the catalog must not change what a later caller sees"
    );
}

/// Rule: `EC2FamilyFilter` selects from the published population — exactly the
/// configurations whose own capacity names a family, over every family the catalog
/// carries and one it does not.
#[tokio::test]
async fn a_family_filter_selects_exactly_the_configurations_that_publish_that_family() {
    let outposts = Outposts::new();
    let published = catalog(&outposts).await;

    let mut families: BTreeSet<String> = BTreeSet::new();
    for item in &published {
        families.extend(families_of(item));
    }
    assert!(
        !families.contains(ABSENT_FAMILY),
        "the row for a family nothing publishes needs one the catalog carries no capacity \
         of, got {families:?}"
    );

    for family in families.iter().map(String::as_str).chain([ABSENT_FAMILY]) {
        let want: Vec<String> = published
            .iter()
            .filter(|item| families_of(item).iter().any(|published| published == family))
            .map(|item| text(item, "CatalogItemId"))
            .collect();
        let selected = ids(&items(
            &outposts
                .ok(
                    "GET",
                    &format!(
                        "/catalog/items?MaxResults=1000&EC2FamilyFilter={}",
                        query_value(family)
                    ),
                    None,
                )
                .await,
        ));
        assert_eq!(
            selected, want,
            "case {family:?}: expected exactly the configurations built out of that \
             family, got {selected:?}"
        );
    }
}
