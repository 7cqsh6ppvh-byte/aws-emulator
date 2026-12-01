// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the Multi-Availability Zone volume slice and for `FailoverVolumes`,
//! driven over the wire the service actually speaks — `ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! The rules under test are:
//!
//! 1. a volume created with a `MultiAvailabilityZoneConfiguration` IS a volume with a standby
//!    replica in a second Availability Zone: its active zone and its standby zone are
//!    reported, under both spellings of each, however the request named them;
//! 2. a FAILOVER PROMOTES the standby replica: "after the failover, the volume's active and
//!    standby Availability Zones are swapped" (`FailoverVolumes`), which the response reports
//!    and a later `DescribeVolumes` reads back — so a second failover takes the volume back;
//! 3. a failover named by INSTANCE takes every Multi-Availability Zone volume that instance
//!    holds whose active replica is in the zone the request named, and nothing else —
//!    neither a volume that is not a Multi-Availability Zone one, nor one whose active
//!    replica is elsewhere, nor one the instance does not hold;
//! 4. a volume reports the TRIM support its own type defaults to, and an attachment carries
//!    the volume's setting as of the attach and the zone it was made in;
//! 5. every request a failover cannot serve is refused with EC2's own error code, and nothing
//!    moves.
//!
//! Each table row is a distinct input along what the rule generalises over — which zone the
//! standby replica is in, which spelling the request names it by, which volume type, which
//! subject the failover names — so no row is the specification.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use ec2::state::{
    DEFAULT_INSTANCE_TYPE, MULTI_AZ_CONFIGURATION_TYPE, TRIM_DISABLED, TRIM_ENABLED,
    TRIM_ENABLED_BY_DEFAULT_VOLUME_TYPES, VOLUME_SIZE_RANGES,
};

use super::ec2_query::{element, elements, error_code};
use super::volume_lifecycle::{REGION, p, required_iops, zone_id, zone_name};

/// One request's form parameters, as the ec2Query harness takes them.
type Params = Vec<(String, String)>;

/// The AMI every launch here names: the launch path stores the id it was given, so an id of
/// the long form is all a launch needs.
const AMI: &str = "ami-0123456789abcdef0";

/// How long a poll waits for a transition the clock owes before giving up. Generous on
/// purpose: the only thing under test is that the move HAPPENS, never how fast the host runs.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between asks.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call signed for the Region the suite works in.
async fn op(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// The `MultiAvailabilityZoneConfiguration` parameters naming `standby` as the standby
/// Availability Zone by NAME, with the configuration type the model publishes.
fn multi_az_by_name(standby: &str) -> Params {
    vec![
        p(
            "MultiAvailabilityZoneConfiguration.ConfigurationType",
            MULTI_AZ_CONFIGURATION_TYPE,
        ),
        p(
            "MultiAvailabilityZoneConfiguration.StandbyAvailabilityZone.1.AvailabilityZone",
            standby,
        ),
    ]
}

/// The same configuration naming the standby zone by its ID, and naming no configuration type
/// at all — the only type there is.
fn multi_az_by_id(standby_id: &str) -> Params {
    vec![p(
        "MultiAvailabilityZoneConfiguration.StandbyAvailabilityZone.1.AvailabilityZoneId",
        standby_id,
    )]
}

/// Create one 8 GiB volume in `zone` with `extra`, and answer the status, the body and the
/// volume id the call minted (empty when it minted none).
async fn create(router: &MultiServiceRouter, zone: &str, extra: Params) -> (u16, String) {
    let mut params = vec![p("AvailabilityZone", zone), p("Size", "8")];
    params.extend(extra);
    op(router, "CreateVolume", &params).await
}

/// Create one volume that MUST succeed, and answer its id.
async fn volume(router: &MultiServiceRouter, case: &str, zone: &str, extra: Params) -> String {
    let (status, body) = create(router, zone, extra).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateVolume, got {status} with body {body}"
    );
    element(&body, "volumeId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVolume must report the volume it minted: {body}"))
}

/// `DescribeVolumes` for the one volume `volume_id`.
async fn describe(router: &MultiServiceRouter, case: &str, volume_id: &str) -> String {
    let (status, body) = op(router, "DescribeVolumes", &[p("VolumeId.1", volume_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeVolumes, got {status} with body {body}"
    );
    body
}

/// The `multiAvailabilityZoneConfiguration` section of a volume body, and `None` for a volume
/// that reports none at all.
fn configuration(body: &str) -> Option<String> {
    element(body, "multiAvailabilityZoneConfiguration")
}

/// The standby Availability Zone NAMES a volume body reports, in the order it reported them.
fn standby_zones(body: &str) -> Vec<String> {
    configuration(body)
        .map(|section| elements(&section, "availabilityZone"))
        .unwrap_or_default()
}

/// The standby Availability Zone IDS the same section reports.
fn standby_zone_ids(body: &str) -> Vec<String> {
    configuration(body)
        .map(|section| elements(&section, "availabilityZoneId"))
        .unwrap_or_default()
}

/// The ACTIVE Availability Zone a volume body reports: the volume's own
/// `availabilityZone`, read with the sections that carry a zone of their own — the standby
/// replicas and the attachments — taken out first, so the reading cannot pick one of theirs.
fn active_zone(body: &str) -> String {
    let mut stripped = body.to_string();
    for section in ["multiAvailabilityZoneConfiguration", "attachmentSet"] {
        if let Some(inner) = element(&stripped, section) {
            stripped = stripped.replace(&format!("<{section}>{inner}</{section}>"), "");
        }
    }
    element(&stripped, "availabilityZone").unwrap_or_default()
}

/// The `attachmentSet` section of a volume body.
fn attachments(body: &str) -> String {
    element(body, "attachmentSet").unwrap_or_default()
}

/// Wait until `volume_id` reports the state `wanted`, polling the operation that reports it
/// until it does or [`POLL_DEADLINE`] passes: the move is the CLOCK's, so the test waits for
/// the condition rather than for a span of its own.
async fn wait_for_volume_state(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    wanted: &str,
) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = describe(router, case, volume_id).await;
        let state = elements(&body, "status").first().cloned().unwrap_or_default();
        if state == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: volume {volume_id} never reached {wanted:?}, last state {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Launch one instance in `zone` and answer its id.
async fn launch(router: &MultiServiceRouter, case: &str, zone: &str) -> String {
    let (status, body) = op(
        router,
        "RunInstances",
        &[
            p("ImageId", AMI),
            p("MinCount", "1"),
            p("MaxCount", "1"),
            p("InstanceType", DEFAULT_INSTANCE_TYPE),
            p("Placement.AvailabilityZone", zone),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from RunInstances, got {status} with body {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must report the instance it minted: {body}"))
}

/// Wait until `instance_id` reports `running`, by the same poll [`wait_for_volume_state`]
/// makes: an instance is launched `pending` and the clock moves it.
async fn wait_running(router: &MultiServiceRouter, case: &str, instance_id: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, body) = op(
            router,
            "DescribeInstances",
            &[p("InstanceId.1", instance_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeInstances, got {status} with \
             body {body}"
        );
        let state = element(&body, "instanceState")
            .and_then(|section| element(&section, "name"))
            .unwrap_or_default();
        if state == "running" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: instance {instance_id} never reached running, last state {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// An instance in `zone` that is `running` and so can hold an attachment.
async fn running_instance(router: &MultiServiceRouter, case: &str, zone: &str) -> String {
    let instance_id = launch(router, case, zone).await;
    wait_running(router, case, &instance_id).await;
    instance_id
}

/// Attach `volume_id` to `instance_id` at `device`, asserting the call was served, and answer
/// the response body.
async fn attach(
    router: &MultiServiceRouter,
    case: &str,
    volume_id: &str,
    instance_id: &str,
    device: &str,
) -> String {
    let (status, body) = op(
        router,
        "AttachVolume",
        &[
            p("VolumeId", volume_id),
            p("InstanceId", instance_id),
            p("Device", device),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from AttachVolume, got {status} with body {body}"
    );
    body
}

/// Fail over whatever `subject` names, from the Availability Zone `source_active`.
async fn failover(router: &MultiServiceRouter, subject: Params, source_active: &str) -> (u16, String) {
    let mut params = subject;
    params.push(p("SourceActiveAvailabilityZone", source_active));
    op(router, "FailoverVolumes", &params).await
}

/// RULE 1: a volume created with a Multi-Availability Zone configuration reports the zones its
/// replicas are in, under both spellings, whichever spelling the request named them by — and a
/// volume created without one reports no configuration at all.
#[tokio::test]
async fn a_multi_az_volume_reports_the_replicas_it_was_created_with() {
    // (case, the configuration parameters, the standby zone index the volume must report)
    let rows: Vec<(&str, Params, Option<usize>)> = vec![
        (
            "a standby zone named by name",
            multi_az_by_name(&zone_name(1)),
            Some(1),
        ),
        (
            "a different standby zone, named by name",
            multi_az_by_name(&zone_name(2)),
            Some(2),
        ),
        (
            "a standby zone named by id, with no configuration type",
            multi_az_by_id(&zone_id(1)),
            Some(1),
        ),
        ("no configuration at all", Vec::new(), None),
    ];

    let router = emulator();
    for (case, configuration_params, standby) in rows {
        let created = create(&router, &zone_name(0), configuration_params).await;
        let (status, body) = created;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateVolume, got {status} with body {body}"
        );
        let volume_id =
            element(&body, "volumeId").expect("CreateVolume reports the volume it minted");
        let described = describe(&router, case, &volume_id).await;
        assert_eq!(
            active_zone(&described),
            zone_name(0),
            "case {case:?}: the active replica is in the zone the volume was created in, \
             got body {described}"
        );
        match standby {
            None => assert!(
                configuration(&described).is_none(),
                "case {case:?}: a volume with one replica reports no \
                 multiAvailabilityZoneConfiguration, got body {described}"
            ),
            Some(index) => {
                assert_eq!(
                    standby_zones(&described),
                    vec![zone_name(index)],
                    "case {case:?}: expected the standby replica in zone {}, got body {described}",
                    zone_name(index)
                );
                assert_eq!(
                    standby_zone_ids(&described),
                    vec![zone_id(index)],
                    "case {case:?}: expected the standby zone id {}, got body {described}",
                    zone_id(index)
                );
                assert_eq!(
                    configuration(&described).and_then(|section| element(
                        &section,
                        "configurationType"
                    )),
                    Some(MULTI_AZ_CONFIGURATION_TYPE.to_string()),
                    "case {case:?}: expected the configuration type \
                     {MULTI_AZ_CONFIGURATION_TYPE:?}, got body {described}"
                );
            }
        }
    }
}

/// RULE 2: a failover swaps the active and the standby Availability Zones, reports both sides
/// of the swap, and leaves the volume reporting the swap — so failing the volume over from its
/// new active zone takes it back to the zone it started in.
#[tokio::test]
async fn a_failover_swaps_the_active_and_standby_replicas_and_back_again() {
    // (case, the standby zone index the volume is created with)
    let rows: &[(&str, usize)] = &[
        ("a standby replica in the Region's second zone", 1),
        ("a standby replica in the Region's third zone", 2),
    ];

    let router = emulator();
    for (case, standby) in rows.iter().copied() {
        let volume_id = volume(
            &router,
            case,
            &zone_name(0),
            multi_az_by_name(&zone_name(standby)),
        )
        .await;
        wait_for_volume_state(&router, case, &volume_id, "available").await;

        let (status, body) = failover(
            &router,
            vec![p("VolumeId", &volume_id)],
            &zone_name(0),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from FailoverVolumes, got {status} with body {body}"
        );
        assert_eq!(
            elements(&body, "volumeId"),
            vec![volume_id.clone()],
            "case {case:?}: the failover reports the one volume it promoted, got body {body}"
        );
        assert_eq!(
            element(&body, "sourceActiveAvailabilityZone"),
            Some(zone_name(0)),
            "case {case:?}: the failover came FROM the zone the active replica was in, \
             got body {body}"
        );
        assert_eq!(
            element(&body, "targetActiveAvailabilityZone"),
            Some(zone_name(standby)),
            "case {case:?}: the failover went TO the zone the standby replica was in, \
             got body {body}"
        );
        assert_eq!(
            element(&body, "sourceActiveAvailabilityZoneId"),
            Some(zone_id(0)),
            "case {case:?}: both spellings of the source zone are reported, got body {body}"
        );
        assert_eq!(
            element(&body, "targetActiveAvailabilityZoneId"),
            Some(zone_id(standby)),
            "case {case:?}: both spellings of the target zone are reported, got body {body}"
        );
        assert_eq!(
            element(&body, "sourceStandbyAvailabilityZoneSet")
                .map(|section| elements(&section, "availabilityZone"))
                .unwrap_or_default(),
            vec![zone_name(standby)],
            "case {case:?}: the standby replica the failover promoted is reported as the \
             source standby zone, got body {body}"
        );
        assert_eq!(
            element(&body, "targetStandbyAvailabilityZoneSet")
                .map(|section| elements(&section, "availabilityZone"))
                .unwrap_or_default(),
            vec![zone_name(0)],
            "case {case:?}: the zone the active replica was in becomes the standby zone, \
             got body {body}"
        );

        let described = describe(&router, case, &volume_id).await;
        assert_eq!(
            active_zone(&described),
            zone_name(standby),
            "case {case:?}: the volume reports the promoted replica's zone as its own, \
             got body {described}"
        );
        assert_eq!(
            standby_zones(&described),
            vec![zone_name(0)],
            "case {case:?}: and the zone it failed over from as its standby, got body {described}"
        );

        // The swap is the volume's state, so failing it over again from its NEW active zone
        // takes it back: the pair of zones is an invariant of the volume.
        let (status, body) = failover(
            &router,
            vec![p("VolumeId", &volume_id)],
            &zone_name(standby),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the second FailoverVolumes, got {status} \
             with body {body}"
        );
        let described = describe(&router, case, &volume_id).await;
        assert_eq!(
            (active_zone(&described), standby_zones(&described)),
            (zone_name(0), vec![zone_name(standby)]),
            "case {case:?}: a second failover takes the volume back to the zone it started \
             in, got body {described}"
        );
    }
}

/// RULE 3: a failover named by instance promotes every Multi-Availability Zone volume that
/// instance holds whose active replica is in the zone the request named, and touches nothing
/// else.
#[tokio::test]
async fn an_instances_failover_takes_only_its_multi_az_volumes_in_the_named_zone() {
    let case = "an instance holding four volumes of three kinds";
    let router = emulator();
    let instance_zone = zone_name(0);
    let other_zone = zone_name(1);
    let instance_id = running_instance(&router, case, &instance_zone).await;

    // The volume that must fail over: Multi-Availability Zone, active replica in the
    // instance's zone.
    let promoted = volume(&router, case, &instance_zone, multi_az_by_name(&other_zone)).await;
    // A volume that is not a Multi-Availability Zone volume at all.
    let single = volume(&router, case, &instance_zone, Vec::new()).await;
    // A Multi-Availability Zone volume whose STANDBY replica is in the instance's zone: its
    // active replica is elsewhere, so it is not failed over.
    let standby_here = volume(&router, case, &other_zone, multi_az_by_name(&instance_zone)).await;
    // A Multi-Availability Zone volume in the instance's zone that the instance does NOT
    // hold.
    let unattached = volume(&router, case, &instance_zone, multi_az_by_name(&other_zone)).await;

    for volume_id in [&promoted, &single, &standby_here, &unattached] {
        wait_for_volume_state(&router, case, volume_id, "available").await;
    }
    for (volume_id, device) in [
        (&promoted, "/dev/sdf"),
        (&single, "/dev/sdg"),
        (&standby_here, "/dev/sdh"),
    ] {
        attach(&router, case, volume_id, &instance_id, device).await;
    }

    let (status, body) = failover(
        &router,
        vec![p("InstanceId", &instance_id)],
        &instance_zone,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from FailoverVolumes, got {status} with body {body}"
    );
    assert_eq!(
        elements(&body, "volumeId"),
        vec![promoted.clone()],
        "case {case:?}: only the instance's Multi-Availability Zone volume with its active \
         replica in {instance_zone} is failed over, got body {body}"
    );

    let described = describe(&router, case, &promoted).await;
    assert_eq!(
        (active_zone(&described), standby_zones(&described)),
        (other_zone.clone(), vec![instance_zone.clone()]),
        "case {case:?}: the promoted volume's zones are swapped, got body {described}"
    );
    for (name, volume_id, zone, standby) in [
        ("the volume that is not Multi-AZ", &single, &instance_zone, Vec::new()),
        (
            "the volume whose standby replica is in the instance's zone",
            &standby_here,
            &other_zone,
            vec![instance_zone.clone()],
        ),
        (
            "the volume the instance does not hold",
            &unattached,
            &instance_zone,
            vec![other_zone.clone()],
        ),
    ] {
        let described = describe(&router, case, volume_id).await;
        assert_eq!(
            (active_zone(&described), standby_zones(&described)),
            (zone.clone(), standby),
            "case {case:?}: {name} is left where it was, got body {described}"
        );
    }
}

/// RULE 4: every volume type reports the TRIM support its own type defaults to, and an
/// attachment carries that setting and the zone it was made in.
///
/// The catalog is the service's own [`VOLUME_SIZE_RANGES`], whose source is
/// `CreateVolumeRequest$Size`, so every modelled volume type is covered — including the ones
/// that default to reporting TRIM support ([`TRIM_ENABLED_BY_DEFAULT_VOLUME_TYPES`], from
/// `CreateVolumeRequest$TrimOnAttach`).
#[tokio::test]
async fn a_volume_reports_the_trim_support_its_type_defaults_to() {
    let router = emulator();
    for (volume_type, min_size, _) in VOLUME_SIZE_RANGES {
        let case = format!("a {volume_type} volume created without trimOnAttach");
        let mut params = vec![
            p("AvailabilityZone", zone_name(0)),
            p("VolumeType", volume_type),
            p("Size", min_size.to_string()),
        ];
        params.extend(required_iops(volume_type));
        let (status, body) = op(&router, "CreateVolume", &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateVolume, got {status} with body {body}"
        );
        let expected = if TRIM_ENABLED_BY_DEFAULT_VOLUME_TYPES.contains(&volume_type) {
            TRIM_ENABLED
        } else {
            TRIM_DISABLED
        };
        assert_eq!(
            element(&body, "trimOnAttach").as_deref(),
            Some(expected),
            "case {case:?}: expected trimOnAttach {expected:?}, got body {body}"
        );
        let volume_id =
            element(&body, "volumeId").expect("CreateVolume reports the volume it minted");
        let described = describe(&router, &case, &volume_id).await;
        assert_eq!(
            element(&described, "trimOnAttach").as_deref(),
            Some(expected),
            "case {case:?}: a describe reports the same setting the create did, got body \
             {described}"
        );
    }
}

/// RULE 4, the attachment half: the request's own `TrimOnAttach` decides the volume's setting,
/// and the attachment made from it reports that setting as its `TrimState` and the zone the
/// instance is in as its own.
#[tokio::test]
async fn an_attachment_carries_the_volumes_trim_setting_and_its_own_zone() {
    // (case, the TrimOnAttach the request names, the setting the volume must report)
    let rows: &[(&str, &str)] = &[
        ("a volume asked to report TRIM support", TRIM_ENABLED),
        ("a volume asked not to report it", TRIM_DISABLED),
    ];

    let router = emulator();
    let instance_zone = zone_name(0);
    let instance_id = running_instance(&router, "an instance holding the volumes", &instance_zone)
        .await;
    for (index, (case, trim)) in rows.iter().enumerate() {
        let volume_id = volume(
            &router,
            case,
            &instance_zone,
            vec![p("TrimOnAttach", *trim)],
        )
        .await;
        wait_for_volume_state(&router, case, &volume_id, "available").await;
        let device = format!("/dev/sd{}", char::from(b'f' + index as u8));
        let attached = attach(&router, case, &volume_id, &instance_id, &device).await;
        assert_eq!(
            element(&attached, "trimState").as_deref(),
            Some(*trim),
            "case {case:?}: the attachment reports the volume's TRIM setting, got body \
             {attached}"
        );
        assert_eq!(
            element(&attached, "availabilityZone"),
            Some(instance_zone.clone()),
            "case {case:?}: the attachment reports the zone the instance is in, got body \
             {attached}"
        );
        assert_eq!(
            element(&attached, "availabilityZoneId"),
            Some(zone_id(0)),
            "case {case:?}: and that zone's id, got body {attached}"
        );
        let held = attachments(&describe(&router, case, &volume_id).await);
        assert_eq!(
            element(&held, "trimState").as_deref(),
            Some(*trim),
            "case {case:?}: the stored attachment reports the same setting, got {held}"
        );
    }
}

/// RULE 2 and RULE 4: a modify that changes `TrimOnAttach` reports where the volume came from
/// and where it is going, and leaves the volume reporting the new setting.
#[tokio::test]
async fn a_modify_reports_the_trim_setting_it_moved_the_volume_to() {
    let case = "a volume moved from reporting TRIM support to not reporting it";
    let router = emulator();
    let volume_id = volume(
        &router,
        case,
        &zone_name(0),
        vec![p("TrimOnAttach", TRIM_ENABLED)],
    )
    .await;
    let (status, body) = op(
        &router,
        "ModifyVolume",
        &[p("VolumeId", &volume_id), p("TrimOnAttach", TRIM_DISABLED)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ModifyVolume, got {status} with body {body}"
    );
    assert_eq!(
        (
            element(&body, "originalTrimOnAttach").as_deref(),
            element(&body, "targetTrimOnAttach").as_deref()
        ),
        (Some(TRIM_ENABLED), Some(TRIM_DISABLED)),
        "case {case:?}: the modification reports the setting it moved the volume from and \
         to, got body {body}"
    );
    let described = describe(&router, case, &volume_id).await;
    assert_eq!(
        element(&described, "trimOnAttach").as_deref(),
        Some(TRIM_DISABLED),
        "case {case:?}: the volume reports the setting the modify left it with, got body \
         {described}"
    );
}

/// RULE 1 and RULE 2: a modify that names a new standby Availability Zone MOVES the standby
/// replica there — "to move the standby replica to a different Availability Zone, specify the
/// new standby Availability Zone in StandbyAvailabilityZones"
/// (`ModifyVolumeRequest$MultiAvailabilityZoneConfiguration`) — reporting the configuration the
/// volume came from and the one it is going to, and is refused where there is no standby
/// replica to move or no second zone to move it to.
#[tokio::test]
async fn a_modify_moves_the_standby_replica_to_the_zone_it_names() {
    let case = "a standby replica moved from the second zone to the third";
    let router = emulator();
    let volume_id = volume(&router, case, &zone_name(0), multi_az_by_name(&zone_name(1))).await;
    let (status, body) = op(
        &router,
        "ModifyVolume",
        &[
            p("VolumeId", &volume_id),
            p(
                "MultiAvailabilityZoneConfiguration.StandbyAvailabilityZone.1.AvailabilityZone",
                zone_name(2),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ModifyVolume, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "originalMultiAvailabilityZoneConfiguration")
            .map(|section| elements(&section, "availabilityZone"))
            .unwrap_or_default(),
        vec![zone_name(1)],
        "case {case:?}: the modification reports the standby zone the volume came from, \
         got body {body}"
    );
    assert_eq!(
        element(&body, "targetMultiAvailabilityZoneConfiguration")
            .map(|section| elements(&section, "availabilityZone"))
            .unwrap_or_default(),
        vec![zone_name(2)],
        "case {case:?}: and the standby zone it is going to, got body {body}"
    );
    let described = describe(&router, case, &volume_id).await;
    assert_eq!(
        (active_zone(&described), standby_zones(&described)),
        (zone_name(0), vec![zone_name(2)]),
        "case {case:?}: the volume reports the standby replica's new zone, got body {described}"
    );
    assert_eq!(
        standby_zone_ids(&described),
        vec![zone_id(2)],
        "case {case:?}: under both spellings, got body {described}"
    );

    // (case, the volume to modify, the standby zone the request names, the error code)
    let single = volume(&router, "a volume with one replica", &zone_name(0), Vec::new()).await;
    let rows: Vec<(&str, &str, String, &str)> = vec![
        (
            "a volume that has no standby replica to move",
            &single,
            zone_name(1),
            "InvalidParameterCombination",
        ),
        (
            "a standby replica asked for in the zone the active one is in",
            &volume_id,
            zone_name(0),
            "InvalidParameterValue",
        ),
    ];
    for (case, target, standby, code) in rows {
        let (status, body) = op(
            &router,
            "ModifyVolume",
            &[
                p("VolumeId", target),
                p(
                    "MultiAvailabilityZoneConfiguration.StandbyAvailabilityZone.1.AvailabilityZone",
                    standby,
                ),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 from ModifyVolume, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {case:?}: expected the error code {code:?}, got body {body}"
        );
    }
}

/// RULE 2: the standby replica cannot be moved while an instance in the zone it is in still
/// holds the volume — "before EBS can relocate the standby replica, the volume must be
/// detached from the current standby Availability Zone […] if the volume is attached and you
/// do not set this parameter, the request fails"
/// (`MultiAvailabilityZoneVolumeConfigurationModifyRequest$ForceDetachStandby`) — and with that
/// parameter EBS takes the attachment down itself.
#[tokio::test]
async fn a_standby_relocation_needs_the_standby_zone_detached() {
    let case = "a volume an instance in the standby zone holds";
    let router = emulator();
    let standby = zone_name(1);
    let instance_id = running_instance(&router, case, &standby).await;
    let volume_id = volume(&router, case, &zone_name(0), multi_az_by_name(&standby)).await;
    wait_for_volume_state(&router, case, &volume_id, "available").await;
    attach(&router, case, &volume_id, &instance_id, "/dev/sdf").await;

    let relocate = |force: bool| {
        let mut params = vec![
            p("VolumeId", &volume_id),
            p(
                "MultiAvailabilityZoneConfiguration.StandbyAvailabilityZone.1.AvailabilityZone",
                zone_name(2),
            ),
        ];
        if force {
            params.push(p(
                "MultiAvailabilityZoneConfiguration.ForceDetachStandby",
                "true",
            ));
        }
        params
    };

    let (status, body) = op(&router, "ModifyVolume", &relocate(false)).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 from a relocation that detaches nothing, got \
         {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        "VolumeInUse",
        "case {case:?}: expected the in-use refusal, got body {body}"
    );
    let described = describe(&router, case, &volume_id).await;
    assert_eq!(
        standby_zones(&described),
        vec![standby.clone()],
        "case {case:?}: a refused relocation moves nothing, got body {described}"
    );

    let (status, body) = op(&router, "ModifyVolume", &relocate(true)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from a relocation that force-detaches, got {status} \
         with body {body}"
    );
    let described = describe(&router, case, &volume_id).await;
    assert_eq!(
        standby_zones(&described),
        vec![zone_name(2)],
        "case {case:?}: the standby replica moved to the zone the request named, got body \
         {described}"
    );
    assert_eq!(
        elements(&attachments(&described), "status"),
        vec!["detaching".to_string()],
        "case {case:?}: and the attachment in the zone it left is being taken down, got body \
         {described}"
    );
}

/// RULE 5: every failover the service cannot serve is refused with EC2's own code, and the
/// volume the request named is left where it was.
#[tokio::test]
async fn a_failover_is_refused_for_every_request_it_cannot_serve() {
    let router = emulator();
    let standby = zone_name(1);
    let multi_az = volume(
        &router,
        "the Multi-Availability Zone volume the refusals name",
        &zone_name(0),
        multi_az_by_name(&standby),
    )
    .await;
    let single = volume(
        &router,
        "the single-replica volume the refusals name",
        &zone_name(0),
        Vec::new(),
    )
    .await;
    let elsewhere = volume(
        &router,
        "the volume whose active replica is in another zone",
        &zone_name(1),
        multi_az_by_name(&zone_name(0)),
    )
    .await;
    let instance_id = running_instance(
        &router,
        "the instance the refusals name",
        &zone_name(2),
    )
    .await;

    // (case, the parameters, the HTTP status, the error code)
    let rows: Vec<(&str, Params, u16, &str)> = vec![
        (
            "neither a volume nor an instance",
            vec![p("SourceActiveAvailabilityZone", zone_name(0))],
            400,
            "MissingParameter",
        ),
        (
            "both a volume and an instance",
            vec![
                p("VolumeId", &multi_az),
                p("InstanceId", &instance_id),
                p("SourceActiveAvailabilityZone", zone_name(0)),
            ],
            400,
            "InvalidParameterCombination",
        ),
        (
            "no source active Availability Zone at all",
            vec![p("VolumeId", &multi_az)],
            400,
            "MissingParameter",
        ),
        (
            "the source zone named both ways",
            vec![
                p("VolumeId", &multi_az),
                p("SourceActiveAvailabilityZone", zone_name(0)),
                p("SourceActiveAvailabilityZoneId", zone_id(0)),
            ],
            400,
            "InvalidParameterCombination",
        ),
        (
            "a zone the Region does not have",
            vec![
                p("VolumeId", &multi_az),
                p("SourceActiveAvailabilityZone", "us-west-2zzz"),
            ],
            400,
            "InvalidParameterValue",
        ),
        (
            "a value that is no volume id at all",
            vec![
                p("VolumeId", "not-a-volume"),
                p("SourceActiveAvailabilityZone", zone_name(0)),
            ],
            400,
            "InvalidVolumeID.Malformed",
        ),
        (
            "a well-formed volume id the account holds no volume for",
            vec![
                p("VolumeId", "vol-12345678"),
                p("SourceActiveAvailabilityZone", zone_name(0)),
            ],
            400,
            "InvalidVolume.NotFound",
        ),
        (
            "a volume that is not a Multi-Availability Zone volume",
            vec![
                p("VolumeId", &single),
                p("SourceActiveAvailabilityZone", zone_name(0)),
            ],
            400,
            "InvalidParameterValue",
        ),
        (
            "a volume whose active replica is in another zone",
            vec![
                p("VolumeId", &elsewhere),
                p("SourceActiveAvailabilityZone", zone_name(0)),
            ],
            400,
            "InvalidParameterValue",
        ),
        (
            "an instance that is not in the zone the request named",
            vec![
                p("InstanceId", &instance_id),
                p("SourceActiveAvailabilityZone", zone_name(0)),
            ],
            400,
            "InvalidParameterValue",
        ),
        (
            // "If you have the required permissions, the error response is DryRunOperation"
            // (`FailoverVolumesRequest$DryRun`), which EC2 answers with HTTP 412 rather than
            // with the 400 a refusal carries.
            "a probe that asks whether the failover would have worked",
            vec![
                p("VolumeId", &multi_az),
                p("SourceActiveAvailabilityZone", zone_name(0)),
                p("DryRun", "true"),
            ],
            412,
            "DryRunOperation",
        ),
    ];

    // The zones each volume is in before any of the refusals, so the assertion below is
    // against what the store held rather than against a zone written out here twice.
    let before: Vec<(String, String, Vec<String>)> = {
        let mut held = Vec::new();
        for volume_id in [&multi_az, &single, &elsewhere] {
            let described = describe(&router, "before the refusals", volume_id).await;
            held.push((
                volume_id.clone(),
                active_zone(&described),
                standby_zones(&described),
            ));
        }
        held
    };

    for (case, params, expected_status, code) in rows {
        let (status, body) = op(&router, "FailoverVolumes", &params).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status} from FailoverVolumes, got {status} \
             with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {case:?}: expected the error code {code:?}, got body {body}"
        );
    }

    for (volume_id, zone, standby_set) in before {
        let described = describe(&router, "after the refusals", &volume_id).await;
        assert_eq!(
            (active_zone(&described), standby_zones(&described)),
            (zone, standby_set),
            "a refused failover moves nothing: volume {volume_id} changed, got body {described}"
        );
    }
}

/// RULE 1 and RULE 3: an instance in the STANDBY Availability Zone of a Multi-Availability
/// Zone volume may hold it — "compare this value with the volume's AvailabilityZone (the
/// active Availability Zone) and the standby Availability Zone in its
/// MultiAvailabilityZoneConfiguration to determine whether the instance is in the active or
/// the standby Availability Zone" (`VolumeAttachment$AvailabilityZone`) — while an instance in
/// a zone the volume has no replica in may not.
#[tokio::test]
async fn an_attach_is_admitted_from_either_zone_a_volumes_replicas_are_in() {
    // (case, the zone the instance is launched in, the zone the volume's active replica is in,
    // the zone its standby replica is in, whether the attach must be served)
    let rows: &[(&str, usize, usize, usize, bool)] = &[
        ("an instance in the active zone", 0, 0, 1, true),
        ("an instance in the standby zone", 1, 0, 1, true),
        ("an instance in a third zone", 2, 0, 1, false),
    ];

    let router = emulator();
    for (case, instance_zone, active, standby, served) in rows.iter().copied() {
        let instance_id = running_instance(&router, case, &zone_name(instance_zone)).await;
        let volume_id = volume(
            &router,
            case,
            &zone_name(active),
            multi_az_by_name(&zone_name(standby)),
        )
        .await;
        wait_for_volume_state(&router, case, &volume_id, "available").await;
        let (status, body) = op(
            &router,
            "AttachVolume",
            &[
                p("VolumeId", &volume_id),
                p("InstanceId", &instance_id),
                p("Device", "/dev/sdf"),
            ],
        )
        .await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from AttachVolume, got {status} with body \
                 {body}"
            );
            assert_eq!(
                element(&body, "availabilityZone"),
                Some(zone_name(instance_zone)),
                "case {case:?}: the attachment reports the zone the instance is in, got body \
                 {body}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from AttachVolume, got {status} with body \
                 {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidVolume.ZoneMismatch",
                "case {case:?}: expected the zone-mismatch refusal, got body {body}"
            );
        }
    }
}
