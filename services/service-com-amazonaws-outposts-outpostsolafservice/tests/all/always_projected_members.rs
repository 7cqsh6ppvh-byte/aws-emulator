// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the members this service ALWAYS projects, driven over the wire
//! through the same front door as [`crate::site_and_outpost_lifecycle`] (whose harness
//! this suite reuses).
//!
//! The rule under test, stated once and then exercised over a SET of inputs:
//!
//! > A resource's record is complete from the moment the resource exists, so every 2xx
//! > projection of it carries the members this service always reports for it: a
//! > sub-structure the resource always holds is PRESENT — unfilled, rather than absent,
//! > while nothing has been set in it — and a member with a creation default carries
//! > that default. The same stored record answers the create and every later read, so no
//! > read of it ever drops the member.
//!
//! The members the rule covers here, and the inputs each is exercised over:
//!
//! 1. `Site$RackPhysicalProperties` — a site holds the physical and logistical details
//!    of a rack at it from the moment it exists, so every projection of a site carries
//!    the structure: the rows differ along what the create named in it (nothing at all,
//!    an empty structure, one property, two, and every property the modelled structure
//!    declares) and along which value each property carries.
//! 2. `Outpost$SupportedHardwareType` — the form factor an Outpost is installed as is
//!    reported for every Outpost: the rows differ along what the create named (each
//!    value the modelled enum declares, and the member omitted, which is the rack an
//!    Outpost is by default).
//! 3. `GetPrivateConnectivityConfigOutput$PrivateConnectivityConfig` — an Outpost always
//!    has a private connectivity configuration to report: the rows differ along whether
//!    one was ever created for it and what that create named in it.
//!
//! Each row is read back through EVERY operation that projects the resource, by both
//! identifier forms the modelled `@httpLabel` patterns accept, and read twice, so a
//! member dropped by one projection or materialised by a read shows up.

use serde_json::{json, Value};

use service_com_amazonaws_outposts_outpostsolafservice::ops::types::SUPPORTED_HARDWARE_TYPE_VALUES;

use crate::private_connectivity::{
    config_of, register_payload_vpcs, request as pc_request, route as pc_route, vpc_information,
    MAX_SUBNET_IDS,
};
use crate::site_and_outpost_lifecycle::{
    address, segment, text, Outposts, DEFAULT_SUPPORTED_HARDWARE_TYPE,
};
use crate::update_persistence::RACK_PROPERTY_VALUES;

/// `PATCH /sites/{SiteId}`, returning the `Site` it answered with.
async fn update_site(outposts: &Outposts, identifier: &str, patch: &Value) -> Value {
    outposts
        .ok("PATCH", &format!("/sites/{}", segment(identifier)), Some(patch))
        .await["Site"]
        .clone()
}

/// `PATCH /sites/{SiteId}/rackPhysicalProperties`, returning the `Site` it answered with.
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

/// `PATCH /outposts/{OutpostId}`, returning the `Outpost` it answered with.
async fn update_outpost(outposts: &Outposts, identifier: &str, patch: &Value) -> Value {
    outposts
        .ok(
            "PATCH",
            &format!("/outposts/{}", segment(identifier)),
            Some(patch),
        )
        .await["Outpost"]
        .clone()
}

/// The site `site_id` as `ListSites` reports it in this region's inventory.
async fn listed_site(outposts: &Outposts, site_id: &str) -> Value {
    let answer = outposts.list_sites("?MaxResults=1000").await;
    answer
        .get("Sites")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| text(item, "SiteId") == site_id)
                .cloned()
        })
        .unwrap_or_else(|| panic!("ListSites must report the site {site_id}: {answer}"))
}

/// The Outpost `outpost_id` as `ListOutposts` reports it in this region's inventory.
async fn listed_outpost(outposts: &Outposts, outpost_id: &str) -> Value {
    let answer = outposts.list_outposts("?MaxResults=1000").await;
    answer
        .get("Outposts")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| text(item, "OutpostId") == outpost_id)
                .cloned()
        })
        .unwrap_or_else(|| panic!("ListOutposts must report the Outpost {outpost_id}: {answer}"))
}

/// One member of one projection, or [`Value::Null`] when that projection drops it —
/// which is exactly what the rule forbids.
fn member(projection: &Value, name: &str) -> Value {
    projection.get(name).cloned().unwrap_or(Value::Null)
}

/// The rack properties the rows name at create: nothing at all, the empty structure, one
/// property, two, and every property the modelled structure declares.
///
/// The values come from [`RACK_PROPERTY_VALUES`], whose source is this service's model,
/// and each row takes a DIFFERENT position of each member's value list, so the rows
/// differ along the value as well as the count.
fn rack_property_rows() -> Vec<(&'static str, Option<Value>)> {
    let one: Value = RACK_PROPERTY_VALUES
        .iter()
        .take(1)
        .map(|(member, values)| ((*member).to_string(), json!(values[values.len() - 1])))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    let two: Value = RACK_PROPERTY_VALUES
        .iter()
        .skip(4)
        .take(2)
        .map(|(member, values)| ((*member).to_string(), json!(values[1 % values.len()])))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    let every: Value = RACK_PROPERTY_VALUES
        .iter()
        .map(|(member, values)| ((*member).to_string(), json!(values[values.len() - 1])))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    vec![
        ("the member named at all", None),
        ("an empty structure", Some(json!({}))),
        ("one property, at its last modelled value", Some(one)),
        ("two properties neither of the other rows names", Some(two)),
        ("every property the structure declares", Some(every)),
    ]
}

/// Rule 1: every projection of a site carries its rack-properties record, whatever the
/// create named in it.
#[tokio::test]
async fn every_projection_of_a_site_carries_its_rack_properties_record() {
    let outposts = Outposts::new();

    for (case, at_create) in rack_property_rows() {
        let mut request = serde_json::Map::new();
        request.insert("Name".to_string(), json!(format!("rack record: {case}")));
        request.insert(
            "OperatingAddress".to_string(),
            address("US", "WA", "Seattle"),
        );
        if let Some(properties) = &at_create {
            request.insert("RackPhysicalProperties".to_string(), properties.clone());
        }
        // A site that named no property holds the record unfilled; one that named some
        // holds exactly those.
        let wanted = at_create.clone().unwrap_or_else(|| json!({}));

        let created = outposts.create_site(&Value::Object(request)).await;
        let site_id = text(&created, "SiteId");
        let site_arn = text(&created, "SiteArn");
        assert_eq!(
            member(&created, "RackPhysicalProperties"),
            wanted,
            "case {case:?}: CreateSite must answer the site's rack-properties record, got {:?}",
            member(&created, "RackPhysicalProperties")
        );

        // Every later projection of the site answers the same record — twice, so a
        // record a read materialised rather than one the site holds would show up.
        for pass in ["first read", "second read"] {
            let projections: Vec<(String, Value)> = vec![
                (
                    format!("GetSite by id ({pass})"),
                    outposts.get_site(&site_id).await,
                ),
                (
                    format!("GetSite by ARN ({pass})"),
                    outposts.get_site(&site_arn).await,
                ),
                (
                    format!("ListSites ({pass})"),
                    listed_site(&outposts, &site_id).await,
                ),
                (
                    format!("UpdateSite ({pass})"),
                    update_site(&outposts, &site_id, &json!({ "Notes": pass })).await,
                ),
                (
                    format!("UpdateSiteRackPhysicalProperties carrying no property ({pass})"),
                    update_rack_properties(&outposts, &site_arn, &json!({})).await,
                ),
            ];
            for (projection, site) in &projections {
                assert_eq!(
                    member(site, "RackPhysicalProperties"),
                    wanted,
                    "case {case:?}: {projection} must report the site's rack-properties \
                     record, got {:?}",
                    member(site, "RackPhysicalProperties")
                );
            }
        }

        // Setting a property writes INTO that record, so the record the site reports
        // afterwards is the one it had with that property in it.
        let (property, values) = RACK_PROPERTY_VALUES[2];
        let patch = json!({ property: values[0] });
        let mut expected = wanted.as_object().cloned().unwrap_or_default();
        expected.insert(property.to_string(), json!(values[0]));
        let expected = Value::Object(expected);
        let answered = update_rack_properties(&outposts, &site_id, &patch).await;
        assert_eq!(
            member(&answered, "RackPhysicalProperties"),
            expected,
            "case {case:?}: a property set on the site must land in the record it holds, got \
             {:?}",
            member(&answered, "RackPhysicalProperties")
        );
        let read = outposts.get_site(&site_id).await;
        assert_eq!(
            member(&read, "RackPhysicalProperties"),
            expected,
            "case {case:?}: GetSite must answer the record the update wrote, got {:?}",
            member(&read, "RackPhysicalProperties")
        );
    }
}

/// Rule 2: every projection of an Outpost carries its hardware type — the one the create
/// named, or the rack an Outpost is when the create named none.
#[tokio::test]
async fn every_projection_of_an_outpost_carries_its_hardware_type() {
    let outposts = Outposts::new();
    assert!(
        SUPPORTED_HARDWARE_TYPE_VALUES.contains(&DEFAULT_SUPPORTED_HARDWARE_TYPE),
        "the default hardware type must be a value the modelled enum declares, got \
         {DEFAULT_SUPPORTED_HARDWARE_TYPE:?} against {SUPPORTED_HARDWARE_TYPE_VALUES:?}"
    );
    let site = outposts
        .create_site(&json!({
            "Name": "hardware type site",
            "OperatingAddress": address("IE", "Leinster", "Dublin"),
        }))
        .await;
    let site_id = text(&site, "SiteId");

    // Every value the modelled enum declares, plus the member omitted.
    let mut rows: Vec<Option<&str>> = SUPPORTED_HARDWARE_TYPE_VALUES
        .iter()
        .map(|value| Some(*value))
        .collect();
    rows.push(None);

    for requested in rows {
        let case = format!("SupportedHardwareType {requested:?}");
        let mut request = json!({
            "Name": format!("outpost for {case}"),
            "SiteId": site_id,
        });
        if let Some(requested) = requested {
            request["SupportedHardwareType"] = json!(requested);
        }
        let wanted = json!(requested.unwrap_or(DEFAULT_SUPPORTED_HARDWARE_TYPE));

        let created = outposts.create_outpost(&request).await;
        let outpost_id = text(&created, "OutpostId");
        let outpost_arn = text(&created, "OutpostArn");
        assert_eq!(
            member(&created, "SupportedHardwareType"),
            wanted,
            "case {case:?}: CreateOutpost must answer the Outpost's hardware type, got {:?}",
            member(&created, "SupportedHardwareType")
        );

        for pass in ["first read", "second read"] {
            let projections: Vec<(String, Value)> = vec![
                (
                    format!("GetOutpost by id ({pass})"),
                    outposts.get_outpost(&outpost_id).await,
                ),
                (
                    format!("GetOutpost by ARN ({pass})"),
                    outposts.get_outpost(&outpost_arn).await,
                ),
                (
                    format!("ListOutposts ({pass})"),
                    listed_outpost(&outposts, &outpost_id).await,
                ),
                (
                    format!("UpdateOutpost ({pass})"),
                    update_outpost(&outposts, &outpost_id, &json!({ "Description": pass })).await,
                ),
            ];
            for (projection, outpost) in &projections {
                assert_eq!(
                    member(outpost, "SupportedHardwareType"),
                    wanted,
                    "case {case:?}: {projection} must report the Outpost's hardware type, got \
                     {:?}",
                    member(outpost, "SupportedHardwareType")
                );
            }
        }
    }
}

/// Rule 3: every Outpost reports a private connectivity configuration — the one a create
/// persisted for it, and the unfilled structure for an Outpost nobody configured.
///
/// The rows differ along whether a configuration was created and what it named: nothing
/// at all, a VPC with one subnet, a VPC with every subnet the modelled list takes and an
/// interface VPC endpoint.
#[tokio::test]
async fn every_outpost_reports_a_private_connectivity_configuration() {
    let outposts = Outposts::new();
    let rows: Vec<(&str, Option<Value>)> = vec![
        ("nobody configured it", None),
        (
            "a VPC with one subnet",
            Some(pc_request(vpc_information(
                Some("vpc-0a1b2c3d"),
                Some(1),
                None,
            ))),
        ),
        (
            "every subnet the modelled list takes, and an endpoint",
            Some(pc_request(vpc_information(
                Some("vpc-11112222"),
                Some(MAX_SUBNET_IDS),
                Some("vpce-0a1b2c3d4e5f"),
            ))),
        ),
    ];

    for (case, payload) in &rows {
        let (outpost_id, outpost_arn) = outposts.site_and_outpost(case).await;
        // What the Outpost must report: what its create persisted, or the unfilled
        // structure for one nobody has configured.
        let wanted = match payload {
            Some(payload) => {
                register_payload_vpcs(&outposts, payload);
                config_of(&outposts.ok("POST", &pc_route(&outpost_id), Some(payload)).await)
            }
            None => json!({}),
        };
        assert_ne!(
            wanted,
            Value::Null,
            "case {case:?}: the create must report a configuration to compare against"
        );

        for pass in ["first read", "second read"] {
            for reader in [outpost_id.clone(), outpost_arn.clone()] {
                let answer = outposts.ok("GET", &pc_route(&reader), None).await;
                assert_eq!(
                    config_of(&answer),
                    wanted,
                    "case {case:?}: GetPrivateConnectivityConfig on {reader:?} ({pass}) must \
                     report the Outpost's configuration, got {answer:?}"
                );
            }
        }

        // Reading an unconfigured Outpost's configuration does not CREATE one: the
        // create that follows is still the first, and what it persisted is what the
        // Outpost reports afterwards.
        if payload.is_none() {
            let fresh = pc_request(vpc_information(Some("vpc-33334444"), Some(2), None));
            register_payload_vpcs(&outposts, &fresh);
            let created = config_of(
                &outposts
                    .ok("POST", &pc_route(&outpost_id), Some(&fresh))
                    .await,
            );
            assert_eq!(
                created.get("VpcInformationList"),
                fresh.get("VpcInformationList"),
                "case {case:?}: the reads must have configured nothing, so this create is \
                 still the first, got {created:?}"
            );
            let answer = outposts.ok("GET", &pc_route(&outpost_arn), None).await;
            assert_eq!(
                config_of(&answer),
                created,
                "case {case:?}: the Outpost must report what the create persisted, got \
                 {answer:?}"
            );
        }
    }
}
