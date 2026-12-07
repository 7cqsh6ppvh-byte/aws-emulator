// SPDX-License-Identifier: CC0-1.0

//! The tag list a Lightsail STATIC IP reports — driven over the wire.
//!
//! Every case here goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk, the
//! handlers and the awsJson error envelope are all exercised rather than
//! bypassed.
//!
//! The rule under test: every read of a static IP reports `tags` as a LIST that
//! is PRESENT — the empty list, since nothing in this service puts a tag on a
//! static IP — rather than leaving the member out. A client reading the tag list
//! off the resource without a null guard, which is the natural shape when the
//! member is always there, must not fault on a resource that simply has no tags,
//! and the two readers of the record must not report two different shapes.
//!
//! SOURCE: the recorded `GetStaticIp` response, which carries `staticIp.tags` as
//! `[]`. The on-disk Smithy `StaticIp` shape is the one that lagged behind it.
//!
//! The rows span what the rule generalises over: the Region the static IP is
//! reserved in — including a request that carries no credential scope at all —
//! the form of its name, whether it is ATTACHED to an instance or not, and which
//! reader reports it (the single read, the listing).

use serde_json::{json, Value};

use crate::disk_attachment::wait_for_instance_state;
use crate::instance_lifecycle::Emulator;

/// The blueprint and plan the instance an attached row needs is created from.
const BLUEPRINT_ID: &str = "amazon_linux_2023";
/// See [`BLUEPRINT_ID`].
const BUNDLE_ID: &str = "nano_3_0";

/// One static IP the service must report the tag list of.
struct Row {
    case: &'static str,
    name: &'static str,
    /// The Region the allocation is made in, or `None` for a request that
    /// carries no credential scope at all.
    region: Option<&'static str>,
    /// The instance the static IP is attached to, and the zone that instance
    /// runs in — `None` for a static IP nothing is attached to.
    attached_to: Option<(&'static str, &'static str)>,
}

const ROWS: &[Row] = &[
    Row {
        case: "an unattached static IP in no named Region",
        name: "tag-list-default-region",
        region: None,
        attached_to: None,
    },
    Row {
        case: "an unattached static IP with an underscored name in us-west-2",
        name: "tag_list_us_west_2",
        region: Some("us-west-2"),
        attached_to: None,
    },
    Row {
        case: "a static IP ATTACHED to an instance in eu-west-1",
        name: "tag-list-attached",
        region: Some("eu-west-1"),
        attached_to: Some(("tag-list-host", "eu-west-1a")),
    },
    Row {
        case: "the shortest name the modelled ResourceName pattern admits",
        name: "ip",
        region: Some("ap-southeast-2"),
        attached_to: None,
    },
];

/// Assert `static_ip` reports `tags` as the present, empty list.
fn assert_empty_tag_list(case: &str, what: &str, static_ip: &Value) {
    let tags = &static_ip["tags"];
    assert!(
        tags.is_array(),
        "case {case}: expected {what} to report tags as a list, got {tags:?} ({static_ip:?})"
    );
    assert_eq!(
        tags.as_array().map(Vec::len),
        Some(0),
        "case {case}: nothing tags a static IP, so expected {what} to report an empty list, got \
         {tags:?}"
    );
}

/// The entry of `name` in `GetStaticIps`, walking every page of the listing.
async fn listed(emulator: &Emulator, region: Option<&str>, name: &str) -> Value {
    let mut token: Option<String> = None;
    let mut pages = 0;
    loop {
        let body = match &token {
            Some(token) => {
                emulator
                    .ok_at(None, region, "GetStaticIps", json!({"pageToken": token}))
                    .await
            }
            None => emulator.ok_at(None, region, "GetStaticIps", json!({})).await,
        };
        let page = body["staticIps"]
            .as_array()
            .unwrap_or_else(|| panic!("case listing {name}: expected an array, got {body:?}"))
            .clone();
        if let Some(found) = page
            .into_iter()
            .find(|entry| entry["name"].as_str() == Some(name))
        {
            return found;
        }
        pages += 1;
        assert!(pages < 100, "case listing {name}: the walk did not terminate");
        match body["nextPageToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => panic!("case listing {name}: the listing does not report it"),
        }
    }
}

/// RULE: both readers of a static IP report `tags` as the present, empty list,
/// whether or not the address is attached and whichever Region it was reserved
/// in.
#[tokio::test]
async fn every_read_of_a_static_ip_reports_the_empty_tag_list() {
    for row in ROWS {
        let emulator = Emulator::new();
        let case = row.case;
        emulator
            .ok_at(
                None,
                row.region,
                "AllocateStaticIp",
                json!({"staticIpName": row.name}),
            )
            .await;

        if let Some((instance_name, zone)) = row.attached_to {
            emulator
                .ok_at(
                    None,
                    row.region,
                    "CreateInstances",
                    json!({
                        "instanceNames": [instance_name],
                        "availabilityZone": zone,
                        "blueprintId": BLUEPRINT_ID,
                        "bundleId": BUNDLE_ID,
                    }),
                )
                .await;
            wait_for_instance_state(&emulator, instance_name, "running").await;
            emulator
                .ok_at(
                    None,
                    row.region,
                    "AttachStaticIp",
                    json!({"staticIpName": row.name, "instanceName": instance_name}),
                )
                .await;
        }

        let read = emulator
            .ok_at(
                None,
                row.region,
                "GetStaticIp",
                json!({"staticIpName": row.name}),
            )
            .await["staticIp"]
            .clone();
        assert_eq!(
            read["isAttached"].as_bool(),
            Some(row.attached_to.is_some()),
            "case {case}: expected the row's own attachment, got {read:?}"
        );
        assert_empty_tag_list(case, "the single read", &read);

        let entry = listed(&emulator, row.region, row.name).await;
        assert_empty_tag_list(case, "the listed entry", &entry);
        assert_eq!(
            entry["tags"], read["tags"],
            "case {case}: one record, two readers, so expected the same tag list, got {entry:?}"
        );
    }
}

/// RULE (why the list is always empty): a static IP is not a resource this
/// service's tag plane addresses, so a tag change naming one is refused and no
/// read of it ever reports a tag.
#[tokio::test]
async fn nothing_puts_a_tag_on_a_static_ip() {
    let emulator = Emulator::new();
    emulator
        .ok("AllocateStaticIp", json!({"staticIpName": "untaggable-ip"}))
        .await;

    let (status, refused) = emulator
        .call(
            "TagResource",
            json!({
                "resourceName": "untaggable-ip",
                "tags": [{"key": "env", "value": "test"}],
            }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case tagging a static IP: expected the refusal, got {status} {refused:?}"
    );

    let read = emulator
        .ok("GetStaticIp", json!({"staticIpName": "untaggable-ip"}))
        .await["staticIp"]
        .clone();
    assert_empty_tag_list("after a refused tag change", "the single read", &read);
}
