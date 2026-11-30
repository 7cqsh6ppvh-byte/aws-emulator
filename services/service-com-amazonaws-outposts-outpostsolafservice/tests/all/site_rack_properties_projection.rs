// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the `RackPhysicalProperties` structure a site carries, driven
//! over the wire through the same front door as every other suite (the harness in
//! [`crate::site_and_outpost_lifecycle`]).
//!
//! The rule under test, stated once and then exercised over a SET of inputs:
//!
//! > A site HAS a rack-properties record from the moment it exists, so every projection
//! > of a site reports `RackPhysicalProperties` as a structure — empty while no property
//! > has been stated for it, never absent — and the structure it reports is the one the
//! > stored site holds, property for property.
//!
//! The rows differ along what the create stated inside that structure, which is what the
//! rule generalises over: nothing at all, the structure with no property in it, one
//! property, a handful, and every property the structure declares. Each row is read back
//! through every operation that projects a site — `CreateSite`'s own answer, `GetSite`,
//! `ListSites`, `UpdateSite` and `UpdateSiteRackPhysicalProperties` — so a projection
//! that dropped the structure shows up wherever it is built.
//!
//! WHICH property a request writes and what it leaves alone is
//! [`crate::update_persistence`]'s subject; this suite is about the structure's presence.

use serde_json::{json, Value};

use crate::site_and_outpost_lifecycle::{address, segment, text, Outposts};
use crate::update_persistence::RACK_PROPERTY_VALUES;

/// The `RackPhysicalProperties` a reported `Site` carries, or `None` when the
/// projection omitted the member — which is the failure this suite is about.
fn reported(site: &Value) -> Option<Value> {
    site.get("RackPhysicalProperties").cloned()
}

/// `GET /sites/{SiteId}`, as the `Site` it answered with.
async fn get_site(outposts: &Outposts, identifier: &str) -> Value {
    outposts.get_site(identifier).await
}

/// The `Site` `ListSites` reports for `site_id`, if it reports one.
async fn listed_site(outposts: &Outposts, site_id: &str) -> Option<Value> {
    outposts.list_sites("").await["Sites"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|site| text(site, "SiteId") == site_id)
}

/// `PATCH /sites/{SiteId}` carrying only a new name — an update that takes no rack
/// property at all, so what it REPORTS about the site's rack properties is the stored
/// structure or nothing.
async fn update_site_name(outposts: &Outposts, identifier: &str, name: &str) -> Value {
    outposts
        .ok(
            "PATCH",
            &format!("/sites/{}", segment(identifier)),
            Some(&json!({ "Name": name })),
        )
        .await["Site"]
        .clone()
}

/// `PATCH /sites/{SiteId}/rackPhysicalProperties` with `patch`, as the `Site` it
/// answered with.
async fn update_rack_properties(outposts: &Outposts, identifier: &str, patch: &Value) -> Value {
    outposts
        .ok(
            "PATCH",
            &format!("/sites/{}/rackPhysicalProperties", segment(identifier)),
            Some(patch),
        )
        .await["Site"]
        .clone()
}

/// The rack-properties structures a create may state: nothing at all, the structure with
/// no property in it, one property, a handful, and every property the modelled structure
/// declares (at its first modelled value, from [`RACK_PROPERTY_VALUES`], whose source is
/// this service's model).
fn creation_cases() -> Vec<(&'static str, Option<Value>)> {
    let every_property: Value = RACK_PROPERTY_VALUES
        .iter()
        .map(|(member, values)| ((*member).to_string(), json!(values[0])))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    vec![
        ("no rack properties member at all", None),
        ("the structure with no property in it", Some(json!({}))),
        (
            "one property",
            Some(json!({ "PowerDrawKva": "POWER_15_KVA" })),
        ),
        (
            "a handful of properties",
            Some(json!({
                "PowerPhase": "THREE_PHASE",
                "PowerConnector": "CS8365C",
                "UplinkGbps": "UPLINK_100G",
            })),
        ),
        ("every property the structure declares", Some(every_property)),
    ]
}

/// The rule over every creation case, through every projection of a site: the structure
/// is present, and it is the one the site was created with (empty when the create stated
/// no property).
#[tokio::test]
async fn every_projection_of_a_site_reports_its_rack_properties_structure() {
    let outposts = Outposts::new();
    for (case, stated) in creation_cases() {
        let mut request = serde_json::Map::new();
        request.insert("Name".to_string(), json!(format!("rack projection: {case}")));
        request.insert(
            "OperatingAddress".to_string(),
            address("US", "WA", "Seattle"),
        );
        if let Some(properties) = &stated {
            request.insert("RackPhysicalProperties".to_string(), properties.clone());
        }
        // A create that states no property still answers the structure, so the expected
        // value of every projection below is the stated structure or an empty one.
        let expected = stated.clone().unwrap_or_else(|| json!({}));

        let created = outposts.create_site(&Value::Object(request)).await;
        let site_id = text(&created, "SiteId");
        let site_arn = text(&created, "SiteArn");
        assert_eq!(
            reported(&created),
            Some(expected.clone()),
            "case {case:?}: CreateSite must answer the site's rack-properties structure, \
             expected {expected:?}, got {created:?}"
        );

        // Every other projection of the same site, by both identifier forms the routes
        // accept, and an update that takes no rack property at all.
        let projections: Vec<(String, Value)> = vec![
            (
                "GetSite by id".to_string(),
                get_site(&outposts, &site_id).await,
            ),
            (
                "GetSite by ARN".to_string(),
                get_site(&outposts, &site_arn).await,
            ),
            (
                "ListSites".to_string(),
                listed_site(&outposts, &site_id)
                    .await
                    .unwrap_or_else(|| panic!("case {case:?}: ListSites must report the site")),
            ),
            (
                "UpdateSite".to_string(),
                update_site_name(&outposts, &site_id, &format!("renamed: {case}")).await,
            ),
            (
                "UpdateSiteRackPhysicalProperties carrying no property".to_string(),
                update_rack_properties(&outposts, &site_arn, &json!({})).await,
            ),
        ];
        for (projection, site) in &projections {
            assert_eq!(
                reported(site),
                Some(expected.clone()),
                "case {case:?} through {projection}: expected the rack-properties \
                 structure {expected:?}, got {site:?}"
            );
        }
    }
}

/// The same rule where the structure is FILLED after the fact: a site created with no
/// property reports the empty structure, and the property a later update writes lands in
/// that same structure, which every projection then reports.
///
/// The rows differ along how many properties one call writes (one, then several), so the
/// rule is exercised on a structure that was empty and on one that already held values.
#[tokio::test]
async fn a_property_written_later_lands_in_the_structure_the_site_already_carries() {
    let outposts = Outposts::new();
    let created = outposts
        .create_site(&json!({ "Name": "rack projection: filled later" }))
        .await;
    let site_id = text(&created, "SiteId");
    assert_eq!(
        reported(&created),
        Some(json!({})),
        "a site created with no property stated reports the empty structure, got {created:?}"
    );

    let patches: Vec<(&str, Value)> = vec![
        ("one property", json!({ "PowerDrawKva": "POWER_5_KVA" })),
        (
            "two more properties",
            json!({ "UplinkGbps": "UPLINK_40G", "UplinkCount": "UPLINK_COUNT_4" }),
        ),
    ];
    let mut expected = serde_json::Map::new();
    for (case, patch) in &patches {
        for (member, value) in patch.as_object().into_iter().flatten() {
            expected.insert(member.clone(), value.clone());
        }
        let want = Value::Object(expected.clone());
        let answered = update_rack_properties(&outposts, &site_id, patch).await;
        assert_eq!(
            reported(&answered),
            Some(want.clone()),
            "case {case:?}: the update must answer the structure it wrote into, expected \
             {want:?}, got {answered:?}"
        );
        let read = get_site(&outposts, &site_id).await;
        assert_eq!(
            reported(&read),
            Some(want.clone()),
            "case {case:?}: GetSite must answer the same structure, expected {want:?}, got \
             {read:?}"
        );
    }
}
