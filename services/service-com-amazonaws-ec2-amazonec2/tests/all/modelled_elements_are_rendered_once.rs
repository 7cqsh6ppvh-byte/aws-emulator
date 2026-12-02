// SPDX-License-Identifier: CC0-1.0

//! How MANY times one element of a reported shape appears in a success body.
//!
//! THE RULE: an element a response carries for a member the MODEL declares is written exactly
//! ONCE, from that modelled member. A body that renders the same element name twice inside
//! one structure is a different document from AWS's: a client reading it with an XML binding
//! gets a list where the model says one value, so the member it asked for either fails to
//! decode or decodes to whichever of the two the parser kept. The elements the live wire
//! renders BESIDE the model are the other half of the same rule — they are written only for
//! a member the model declares none for, so adding one can never double an element the model
//! already carries.
//!
//! Driven over a volume ATTACHMENT, the shape whose Availability Zone members
//! (`VolumeAttachment$AvailabilityZone`, `VolumeAttachment$AvailabilityZoneId`,
//! `smithy_query(query="shape", shape="VolumeAttachment")`) every reporting path renders, and
//! over the VOLUME that carries it. The rows span what the rule generalises over: how the
//! attachment came to exist (a launch's own root volume, and an `AttachVolume` of a volume
//! the caller created), which zone of the Region it is in, and which operation reports it
//! (`AttachVolume`'s own answer, `DescribeVolumes`, and `DetachVolume`'s answer).
//!
//! Every expectation is read back out of the emulator — the zone ids come from
//! `DescribeAvailabilityZones`, the zone of each attachment from the volume reporting it — so
//! no row of the table is itself the specification.

use std::time::{Duration, Instant};

use ec2::state::VOLUME_STATE_AVAILABLE;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, indexed};
use super::wire::{child, child_text, document, set_items};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-west-2";

/// An AMI id of the right FORM that this account holds no image for: the launch is served and
/// the instance gets the root volume this crate's default image publishes.
const UNHELD_AMI: &str = "ami-0123456789abcdef0";

/// How long a poll loop keeps looking before it gives up — far past the span this service
/// owes a volume its `creating` -> `available` move, so a loaded or slow host is never the
/// reason a case fails.
const POLL_DEADLINE: Duration = Duration::from_secs(120);

/// How long a poll loop waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The two elements a reported volume attachment names its Availability Zone with, which the
/// model declares as members of `VolumeAttachment` and every reporting path therefore renders
/// from those members.
const ZONE_ELEMENTS: [&str; 2] = ["availabilityZone", "availabilityZoneId"];

fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One call that must be served, as its body.
async fn ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// How many child elements of `node` are named `name`.
fn children_named(node: roxmltree::Node<'_, '_>, name: &str) -> usize {
    node.children()
        .filter(|inner| inner.is_element() && inner.tag_name().name() == name)
        .count()
}

/// Assert that `node` renders each of `ZONE_ELEMENTS` exactly once, carrying the zone name
/// and zone id the row expects.
fn assert_zone_rendered_once(
    node: roxmltree::Node<'_, '_>,
    zone_name: &str,
    zone_id: &str,
    case: &str,
    body: &str,
) {
    for (element_name, expected) in ZONE_ELEMENTS.iter().zip([zone_name, zone_id]) {
        let rendered = children_named(node, element_name);
        assert_eq!(
            rendered, 1,
            "case {case:?}: <{element_name}> is a member the model declares, so it is \
             rendered exactly once: expected 1, got {rendered} in {body}"
        );
        let reported = child_text(node, element_name);
        assert_eq!(
            reported.as_deref(),
            Some(expected),
            "case {case:?}: expected <{element_name}> {expected:?}, got {reported:?} in {body}"
        );
    }
}

/// The `(zone name, zone id)` pairs the Region publishes, as the service reports them.
async fn published_zones(router: &MultiServiceRouter) -> Vec<(String, String)> {
    let case = "the Region's zones";
    let body = ok(router, case, "DescribeAvailabilityZones", &[]).await;
    let parsed = document(case, &body);
    let zones: Vec<(String, String)> = parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "zoneId").is_some())
        .filter_map(|zone| Some((child_text(zone, "zoneName")?, child_text(zone, "zoneId")?)))
        .collect();
    assert!(
        zones.len() >= 2,
        "the Region must publish at least two zones, got {zones:?}"
    );
    zones
}

/// Wait until the volume `volume_id` reports `available`, looking again until it does — the
/// CONDITION an attach needs, never a fixed wait — bounded by [`POLL_DEADLINE`].
async fn available(router: &MultiServiceRouter, case: &str, volume_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = ok(
            router,
            case,
            "DescribeVolumes",
            &indexed("VolumeId", &[volume_id]),
        )
        .await;
        if element(&body, "status").as_deref() == Some(VOLUME_STATE_AVAILABLE) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: volume {volume_id:?} must become available, last read {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: every element a volume and its attachments carry for a member the model declares is
/// rendered exactly once, on every path that reports one.
#[tokio::test]
async fn a_reported_volume_attachment_renders_each_modelled_element_once() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = published_zones(&router).await;

    // The rows: which zone of the Region the instance and its volume are in, and the device
    // the attach uses.
    let rows: [(&str, usize, &str); 2] = [
        ("the Region's first zone", 0, "/dev/sdf"),
        ("another zone of the Region", 1, "/dev/sdg"),
    ];

    // How many attachments the whole table examined, so a body that reported none cannot pass
    // this suite by having nothing to count.
    let mut examined = 0_usize;

    for (case, index, device) in rows {
        let (zone_name, zone_id) = zones[index].clone();
        let launched = ok(
            &router,
            case,
            "RunInstances",
            &[
                p("ImageId", UNHELD_AMI),
                p("MinCount", "1"),
                p("MaxCount", "1"),
                p("Placement.AvailabilityZone", &zone_name),
            ],
        )
        .await;
        let instance_id = element(&launched, "instanceId")
            .unwrap_or_else(|| panic!("case {case:?}: the launch must mint an instance: {launched}"));
        let created = ok(
            &router,
            case,
            "CreateVolume",
            &[p("AvailabilityZone", &zone_name), p("Size", "8")],
        )
        .await;
        let volume_id = element(&created, "volumeId")
            .unwrap_or_else(|| panic!("case {case:?}: CreateVolume must mint a volume: {created}"));
        available(&router, case, &volume_id).await;

        // === the attach's own answer, which IS a `VolumeAttachment` ===
        let attached = ok(
            &router,
            case,
            "AttachVolume",
            &[
                p("VolumeId", &volume_id),
                p("InstanceId", &instance_id),
                p("Device", device),
            ],
        )
        .await;
        let parsed = document(case, &attached);
        assert_zone_rendered_once(
            parsed.root_element(),
            &zone_name,
            &zone_id,
            &format!("{case}, AttachVolume"),
            &attached,
        );
        examined += 1;

        // === every volume this store holds, read through the describe ===
        //
        // Unnarrowed, so the launch's OWN root volume — an attachment no `AttachVolume`
        // made — is walked beside the one just attached, and the rule is asserted over every
        // attachment the store can report rather than over the row's own.
        let described = ok(&router, case, "DescribeVolumes", &[]).await;
        let parsed = document(case, &described);
        let volumes: Vec<roxmltree::Node<'_, '_>> = parsed
            .descendants()
            .filter(|node| node.is_element() && child(*node, "volumeId").is_some())
            .collect();
        assert!(
            volumes.len() >= 2,
            "case {case:?}: the store holds the launch's root volume beside the attached \
             one, got {described}"
        );
        for volume in volumes {
            let reported_volume_id = child_text(volume, "volumeId").unwrap_or_default();
            let volume_case = format!("{case}, DescribeVolumes of {reported_volume_id}");
            // The volume's own zone members, each rendered once: the attachments below are
            // asserted against what the volume holding them reported.
            let volume_zone = child_text(volume, "availabilityZone").unwrap_or_default();
            let volume_zone_id = child_text(volume, "availabilityZoneId").unwrap_or_default();
            assert_zone_rendered_once(
                volume,
                &volume_zone,
                &volume_zone_id,
                &volume_case,
                &described,
            );
            assert!(
                zones
                    .iter()
                    .any(|(name, id)| *name == volume_zone && *id == volume_zone_id),
                "case {volume_case:?}: the volume names a zone of the Region by both its \
                 name and its own id, got {volume_zone:?}/{volume_zone_id:?} in {described}"
            );
            for attachment in set_items(volume, "attachmentSet") {
                // "The volume must be in the same Availability Zone as the instance"
                // (`AttachVolume`), so the zone an attachment names is the volume's own.
                assert_zone_rendered_once(
                    attachment,
                    &volume_zone,
                    &volume_zone_id,
                    &volume_case,
                    &described,
                );
                examined += 1;
            }
        }

        // === the detach's answer, the other path that reports one attachment alone ===
        let detached = ok(
            &router,
            case,
            "DetachVolume",
            &[p("VolumeId", &volume_id)],
        )
        .await;
        let parsed = document(case, &detached);
        assert_zone_rendered_once(
            parsed.root_element(),
            &zone_name,
            &zone_id,
            &format!("{case}, DetachVolume"),
            &detached,
        );
        examined += 1;
    }

    assert!(
        examined >= 8,
        "the table must have examined the attachments of both rows, got {examined}"
    );
}
