// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the RACK DESCRIPTORS a published catalog item reports — what
//! kind of hardware the item is and how that hardware is built — driven over the wire
//! through the same front door as every other suite (the harness in
//! [`crate::site_and_outpost_lifecycle`]).
//!
//! The rules under test, each stated once and then exercised over a SET of inputs (the
//! WHOLE published catalog, which spans both item classes, both statuses and items with
//! and without a `RackScalingType`):
//!
//! 1. Every published item describes its own hardware: it reports the class it is
//!    published as (`ItemClass`), the power current that hardware takes (`CurrentType`),
//!    the form factor it is built in (`Dimensions`), its height in rack units
//!    (`RackUnitHeight`) and the uplink speeds it supports (`SupportedUplinkGiB`, the
//!    same speeds the item reports in `SupportedUplinkGbps`).
//! 2. The form factor and the height agree with each other and with the class: a RACK is
//!    the rack enclosure AWS installs at a site, at that rack's height; a SERVER names
//!    the server form factor its own hardware is built in, at the matching height.
//! 3. The single-item read and the listing report the same descriptors for every SKU, so
//!    a client that filtered the list on one of them reads the same facts back by the
//!    SKU it chose.
//!
//! Which members an item carries at all is [`crate::catalog_item_specification`]; what it
//! reports about its power, weight, storage and capacity is [`crate::catalog_items`].

use serde_json::Value;

use crate::site_and_outpost_lifecycle::{segment, text, Outposts};

/// The modelled `CatalogItemClass` values (`RACK` | `SERVER`), as
/// `smithy_query(query="shape", shape="CatalogItemClass")` reports them — what
/// `ListCatalogItems$ItemClassFilter` accepts, and what `ItemClass` reports.
const ITEM_CLASSES: &[&str] = &["RACK", "SERVER"];

/// The five descriptors every published item reports. Source: the recorded
/// `GetCatalogItem` response for a published rack SKU, which carries all five beside the
/// members the model snapshot declares (see `smithy-model/LOCAL-ADDITIONS.md`).
const DESCRIPTORS: &[&str] = &[
    "ItemClass",
    "CurrentType",
    "Dimensions",
    "RackUnitHeight",
    "SupportedUplinkGiB",
];

/// The `CurrentType` of AC-powered hardware, which every Outposts configuration this
/// service publishes is: the value the recorded response reports for a published rack.
const CURRENT_TYPE_AC: &str = "AC";

/// The `Dimensions` of the rack enclosure an Outposts RACK configuration is installed
/// as, as the recorded response reports it for a published rack.
const DIMENSIONS_OUTPOST_RACK: &str = "OUTPOST_RACK";

/// How many rack units that rack is, as the recorded response's `RackUnitHeight`
/// (`HEIGHT_42U`) reports it.
const RACK_UNITS_RACK: i64 = 42;

/// The `Dimensions` prefix a SERVER configuration's own form factor is spelled with,
/// completed by the height of that hardware (`OUTPOST_SERVER_1U` for a 1U server).
const DIMENSIONS_SERVER_PREFIX: &str = "OUTPOST_SERVER_";

/// The `CatalogItems` of one `ListCatalogItems` answer.
fn items(output: &Value) -> Vec<Value> {
    output
        .get("CatalogItems")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The whole published catalog, in the order `ListCatalogItems` reports it — the page
/// size is the modelled `MaxResults` maximum, so one call exhausts it.
async fn catalog(outposts: &Outposts) -> Vec<Value> {
    items(
        &outposts
            .ok("GET", "/catalog/items?MaxResults=1000", None)
            .await,
    )
}

/// The catalog narrowed to one `CatalogItemClass`.
async fn catalog_of_class(outposts: &Outposts, class: &str) -> Vec<Value> {
    items(
        &outposts
            .ok(
                "GET",
                &format!("/catalog/items?MaxResults=1000&ItemClassFilter={class}"),
                None,
            )
            .await,
    )
}

/// `GetCatalogItem` on `sku`, as the `CatalogItem` it answered with.
async fn get_item(outposts: &Outposts, sku: &str) -> Value {
    outposts
        .ok("GET", &format!("/catalog/item/{}", segment(sku)), None)
        .await["CatalogItem"]
        .clone()
}

/// A reported list-of-integers member, empty when the wire omits it.
fn integers(item: &Value, key: &str) -> Vec<i64> {
    item.get(key)
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

/// How many rack units an item's `RackUnitHeight` reports, read out of the form this API
/// spells such a height in (`HEIGHT_42U`), or `None` for a value of any other form.
fn rack_units(item: &Value) -> Option<i64> {
    let height = item.get("RackUnitHeight").and_then(Value::as_str)?;
    height
        .strip_prefix("HEIGHT_")?
        .strip_suffix('U')?
        .parse()
        .ok()
}

/// Rules 1 and 2, over the whole published catalog, with the rows grouped by the class
/// they were published under so the table spans both classes.
#[tokio::test]
async fn every_published_item_describes_the_hardware_it_publishes() {
    let outposts = Outposts::new();
    let whole = catalog(&outposts).await;
    assert!(
        whole.len() > 1,
        "the service publishes a catalog of configurations to describe, got {whole:?}"
    );

    let mut rows: Vec<(&str, Value)> = Vec::new();
    for class in ITEM_CLASSES {
        let of_class = catalog_of_class(&outposts, class).await;
        assert!(
            !of_class.is_empty(),
            "case class {class:?}: the catalog publishes items of every class, got {of_class:?}"
        );
        for item in of_class {
            rows.push((class, item));
        }
    }
    assert_eq!(
        rows.len(),
        whole.len(),
        "the per-class rows must cover the whole catalog exactly once, got {} rows for {} items",
        rows.len(),
        whole.len()
    );

    let mut heights: Vec<i64> = Vec::new();
    for (class, item) in &rows {
        let case = format!("{class} item {}", text(item, "CatalogItemId"));
        // Rule 1: every descriptor is reported, and each describes this item.
        for descriptor in DESCRIPTORS {
            assert!(
                item.get(*descriptor).is_some(),
                "case {case:?}: every published item reports {descriptor}, got {item:?}"
            );
        }
        assert_eq!(
            text(item, "ItemClass"),
            *class,
            "case {case:?}: ItemClass must be the class the item is published as, got {item:?}"
        );
        assert_eq!(
            text(item, "CurrentType"),
            CURRENT_TYPE_AC,
            "case {case:?}: expected the current type of this hardware {CURRENT_TYPE_AC:?}, \
             got {item:?}"
        );
        let uplink_gbps = integers(item, "SupportedUplinkGbps");
        let uplink_gib = integers(item, "SupportedUplinkGiB");
        assert!(
            !uplink_gib.is_empty() && uplink_gib == uplink_gbps,
            "case {case:?}: expected the uplink speeds the item supports {uplink_gbps:?}, \
             got {uplink_gib:?}"
        );

        // Rule 2: the form factor and the height agree with each other and the class.
        let units = rack_units(item);
        assert!(
            units.is_some_and(|units| units > 0),
            "case {case:?}: RackUnitHeight must name the hardware's height in rack units, \
             got {item:?}"
        );
        let units = units.unwrap_or_default();
        let dimensions = text(item, "Dimensions");
        match *class {
            "RACK" => {
                assert_eq!(
                    (dimensions.as_str(), units),
                    (DIMENSIONS_OUTPOST_RACK, RACK_UNITS_RACK),
                    "case {case:?}: expected the rack enclosure at its own height \
                     ({DIMENSIONS_OUTPOST_RACK}, {RACK_UNITS_RACK}U), got {item:?}"
                );
            }
            _ => {
                assert_eq!(
                    dimensions,
                    format!("{DIMENSIONS_SERVER_PREFIX}{units}U"),
                    "case {case:?}: a server's form factor must name the height it reports \
                     ({units}U), got {item:?}"
                );
            }
        }
        heights.push(units);
    }

    // The rows span what rule 2 generalises over: hardware of more than one height, so
    // neither clause above passed for want of a case.
    heights.sort_unstable();
    heights.dedup();
    assert!(
        heights.len() > 1,
        "the catalog must publish hardware of more than one height for the rule to be \
         tested on both, got {heights:?}"
    );
}

/// Rule 3: the single-item read reports the same descriptors the listing does, for every
/// SKU the catalog publishes.
#[tokio::test]
async fn the_single_item_read_reports_the_same_descriptors_as_the_listing() {
    let outposts = Outposts::new();
    let published = catalog(&outposts).await;
    assert!(
        published.len() > 1,
        "the service publishes a catalog of configurations, got {published:?}"
    );

    for listed in &published {
        let sku = text(listed, "CatalogItemId");
        let read = get_item(&outposts, &sku).await;
        for descriptor in DESCRIPTORS {
            assert_eq!(
                read.get(*descriptor),
                listed.get(*descriptor),
                "case {sku:?}: expected {descriptor} {:?} as the listing reports it, got {:?}",
                listed.get(*descriptor),
                read.get(*descriptor)
            );
        }
    }
}
