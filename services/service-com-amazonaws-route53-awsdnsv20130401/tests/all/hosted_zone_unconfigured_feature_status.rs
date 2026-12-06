// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage of ONE rule about an optional FEATURE STATUS a hosted-zone
//! projection reports: a single-zone projection reports the POSTURE of every feature of
//! the `Features` container that applies to the zone, so a zone nothing has ever
//! configured accelerated recovery on still reports the OFF status for it — the setting
//! such a zone implicitly holds — while a zone the feature does not apply to reports no
//! status for it at all.
//!
//! The account-wide listing reports less: it carries the accelerated-recovery status of
//! the zones something CONFIGURED the feature on, which is what lets a client enumerating
//! the account tell "the feature was configured on this zone" from "this zone was never
//! touched" without reading each zone. The WRITE path reads the same absent setting as
//! "not configured", which is why asking it to disable the feature on a fresh zone is
//! refused as invalid input rather than served as a no-op.
//!
//! One zone and one reader are ONE row of that class, so the tables below span it: zones
//! differing in label count, in trailing dot, in whether they carry a comment, in whether
//! the config block names the public flag at all and in public/private, each asserted on
//! EVERY projection of a `HostedZone` — the create, the single read, the comment update and
//! both listings — because the rule is about the projection of the zone's state, not about
//! one operation.
//!
//! Every test drives the service through the real router, using the SAME harness the
//! sibling hosted-zone suites use, so what is asserted is the HTTP/restXml behaviour a
//! Route 53 client sees.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_route53_awsdnsv20130401::state::{
    ACCELERATED_RECOVERY_DISABLED, ACCELERATED_RECOVERY_DISABLING, ACCELERATED_RECOVERY_ENABLED,
    ACCELERATED_RECOVERY_ENABLING,
};

// The settling zone is looked at through the sibling features suite's poll-until-condition
// helper, and the comment update is driven through the sibling envelope suite's request
// body, so no copy of either lives here.
use crate::hosted_zone_features::poll_until_status;
use crate::hosted_zone_features_envelope::update_comment;
use crate::hosted_zone_records::{call, router, Reply};
use crate::vpc_associations::{bare_zone_id, create_zone, get_zone, vpc_block, HOME_REGION};

/// How the service words the refusal of a disable asked for on a zone whose accelerated
/// recovery is not on — the sentence a client reads when the zone holds no setting of the
/// feature at all. Fixed text: no part of it is derived from the request or from the store.
const ALREADY_DISABLED_REFUSAL: &str = "Accelerated recovery is already disabled for this hosted zone";

/// The VPC the private row's zone is visible in. Which VPC it is is immaterial to the
/// rule: a private zone names one, and the feature does not apply to it either way — but
/// it has to be one the account HOLDS, because Route 53 resolves the VPC a private-zone
/// create names against the account's own Amazon EC2 inventory.
const PRIVATE_ZONE_VPC: &str = "vpc-1a2b3c4d";

/// One zone of the table: how it is created, and whether it is private.
struct ZoneRow {
    case: &'static str,
    name: &'static str,
    /// The `HostedZoneConfig` block a PUBLIC row's create carries, if any.
    config: &'static str,
    /// Whether the zone is PRIVATE, which also names the VPC it is visible in.
    private: bool,
}

impl ZoneRow {
    /// The `HostedZoneConfig` (and, for a private zone, `VPC`) block this row's create
    /// carries.
    fn config_block(&self) -> String {
        if self.private {
            return format!(
                "<HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>{}",
                vpc_block(Some(PRIVATE_ZONE_VPC), Some(HOME_REGION))
            );
        }
        self.config.to_string()
    }

    /// The `AcceleratedRecoveryStatus` a SINGLE-ZONE projection of this row's zone must
    /// report while nothing has configured the feature on it: the OFF status for a zone the
    /// feature applies to, and nothing for a private zone, which it cannot be configured
    /// on.
    fn expected_status(&self) -> Option<&'static str> {
        (!self.private).then_some(ACCELERATED_RECOVERY_DISABLED)
    }
}

/// The zones every table below spans: label count, trailing dot, comment, an explicit
/// public flag and public/private differ from row to row. None of them is ever configured
/// for the feature, which is the state the rule is about.
fn zone_rows() -> [ZoneRow; 5] {
    [
        ZoneRow {
            case: "a public zone created with no HostedZoneConfig",
            name: "unconfigured-plain.example.com",
            config: "",
            private: false,
        },
        ZoneRow {
            case: "a public zone created with a comment",
            name: "unconfigured-commented.example.net",
            config: "<HostedZoneConfig><Comment>a comment</Comment></HostedZoneConfig>",
            private: false,
        },
        ZoneRow {
            case: "a three-label public zone whose name carries the trailing dot",
            name: "zone.sub.unconfigured.example.org.",
            config: "",
            private: false,
        },
        ZoneRow {
            case: "a public zone whose config names the public flag explicitly",
            name: "unconfigured-explicit.example.com",
            config: "<HostedZoneConfig><PrivateZone>false</PrivateZone></HostedZoneConfig>",
            private: false,
        },
        ZoneRow {
            case: "a private zone, which the feature does not apply to",
            name: "unconfigured-private.example.com",
            config: "",
            private: true,
        },
    ]
}

/// Create one row's zone and return the create's reply together with the zone's bare id.
async fn create_row(
    router: &MultiServiceRouter,
    row: &ZoneRow,
    reference: &str,
) -> (Reply, String) {
    let created = create_zone(router, row.name, reference, &row.config_block()).await;
    assert_eq!(
        created.status, 201,
        "case {:?}: expected 201 from CreateHostedZone, got {} with body {}",
        row.case, created.status, created.body
    );
    let id = bare_zone_id(&created);
    (created, id)
}

/// An `UpdateHostedZoneFeatures` request asking for one accelerated-recovery setting.
async fn update_features(router: &MultiServiceRouter, zone_id: &str, enable: bool) -> Reply {
    call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/features"),
        &format!(
            "<UpdateHostedZoneFeaturesRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <EnableAcceleratedRecovery>{enable}</EnableAcceleratedRecovery>\
             </UpdateHostedZoneFeaturesRequest>"
        ),
    )
    .await
}

/// The `AcceleratedRecoveryStatus` values a reply reports, in document order — one per
/// `Features` container that carries the member, and none at all for a reply whose
/// containers report no status for the feature.
fn reported_statuses(reply: &Reply) -> Vec<&str> {
    reply.all("Features/AcceleratedRecoveryStatus")
}

/// Assert the ONE zone `reply` projects reports `expected` for the feature — and no status
/// at all when the feature does not apply to that zone.
fn assert_status(case: &str, reader: &str, reply: &Reply, expected: Option<&str>) {
    let seen = reported_statuses(reply);
    let want: Vec<&str> = expected.into_iter().collect();
    assert_eq!(
        seen, want,
        "case {case:?} read by {reader}: expected the Features container to report \
         {expected:?} for the accelerated-recovery feature, got {seen:?} with body {}",
        reply.body
    );
}

/// Assert the reply OPENS the container: a zone the feature does not apply to carries the
/// container with no status inside it rather than no container.
fn assert_container_present(case: &str, reader: &str, reply: &Reply) {
    // Looked for in the RAW body, because an empty container carries no text to flatten,
    // and `<Features/>` is the same empty container as `<Features></Features>`.
    assert!(
        reply.body.contains("<Features"),
        "case {case:?} read by {reader}: the Features container must still be opened, got body {}",
        reply.body
    );
}

// ---------------------------------------------------------------------------
// While nothing configured the feature, a projection reports the OFF posture
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_single_zone_projection_reports_the_off_posture_of_an_unconfigured_feature() {
    // The rule: the status reports the posture of a feature that APPLIES to the zone, so
    // while nothing has configured it, every single-zone projection of a public zone
    // reports the OFF status and every projection of a private zone, which the feature
    // cannot be configured on, reports none. The rows span the zone; the readers span every
    // single-zone projection of a `HostedZone`.
    let router = router();
    let rows = zone_rows();
    let mut ids = Vec::new();

    for (index, row) in rows.iter().enumerate() {
        let (created, zone_id) = create_row(&router, row, &format!("unconfigured-{index}")).await;
        assert_status(row.case, "CreateHostedZone", &created, row.expected_status());
        assert_container_present(row.case, "CreateHostedZone", &created);

        let read = get_zone(&router, &zone_id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: expected 200 from GetHostedZone, got {} with body {}",
            row.case, read.status, read.body
        );
        assert_status(row.case, "GetHostedZone", &read, row.expected_status());
        assert_container_present(row.case, "GetHostedZone", &read);

        let updated = update_comment(&router, &zone_id, "a later comment").await;
        assert_eq!(
            updated.status, 200,
            "case {:?}: expected 200 from UpdateHostedZoneComment, got {} with body {}",
            row.case, updated.status, updated.body
        );
        assert_status(
            row.case,
            "UpdateHostedZoneComment",
            &updated,
            row.expected_status(),
        );
        assert_container_present(row.case, "UpdateHostedZoneComment", &updated);

        // A read is a report: reading the zone again reports the same thing, so no reader
        // above configured anything on the way past.
        let again = get_zone(&router, &zone_id).await;
        assert_status(
            row.case,
            "GetHostedZone, read again",
            &again,
            row.expected_status(),
        );

        ids.push(zone_id);
    }
    assert_eq!(
        ids.len(),
        rows.len(),
        "every row of the table must have created its zone, got {ids:?}"
    );

    // The ACCOUNT-WIDE listing reports the status of a zone something configured the
    // feature on, and nothing configured it on any row of the table; the name-ordered
    // listing projects each zone as the single-zone readers do, so it reports what they
    // report.
    let listed = call(&router, "GET", "/2013-04-01/hostedzone", "").await;
    assert_eq!(
        listed.status, 200,
        "ListHostedZones: expected 200, got {} with body {}",
        listed.status, listed.body
    );
    assert!(
        reported_statuses(&listed).is_empty(),
        "ListHostedZones: no zone of the account was configured for the feature, so the \
         listing reports no status for any, got {:?} with body {}",
        reported_statuses(&listed),
        listed.body
    );

    let by_name = call(&router, "GET", "/2013-04-01/hostedzonesbyname", "").await;
    assert_eq!(
        by_name.status, 200,
        "ListHostedZonesByName: expected 200, got {} with body {}",
        by_name.status, by_name.body
    );
    let public_rows = rows.iter().filter(|row| !row.private).count();
    let reported = reported_statuses(&by_name);
    assert_eq!(
        reported,
        vec![ACCELERATED_RECOVERY_DISABLED; public_rows],
        "ListHostedZonesByName: expected the OFF posture for each of the {public_rows} public \
         zone(s) and nothing for the private one, got {reported:?} with body {}",
        by_name.body
    );
}

// ---------------------------------------------------------------------------
// The write path reads the same absence as "not configured"
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_disable_on_a_zone_nothing_configured_is_refused_and_changes_no_read() {
    // The other half of the rule: the absent setting means "not configured", which the
    // write path reads as the feature being off — so a disable against such a zone asks
    // for no change and is refused as invalid input, and the refusal leaves the read
    // reporting the same OFF posture. The rows span the zone, over the public rows of the
    // table, which are the zones the feature applies to.
    let router = router();
    for (index, row) in zone_rows().iter().filter(|row| !row.private).enumerate() {
        let (_, zone_id) = create_row(&router, row, &format!("already-disabled-{index}")).await;

        let refusal = update_features(&router, &zone_id, false).await;
        assert_eq!(
            refusal.status, 400,
            "case {:?}: expected HTTP 400, got {} with body {}",
            row.case, refusal.status, refusal.body
        );
        assert_eq!(
            refusal.error_code(),
            "InvalidInput",
            "case {:?}: expected error code InvalidInput, got {:?} with body {}",
            row.case,
            refusal.error_code(),
            refusal.body
        );
        assert_eq!(
            refusal.first("Error/Message"),
            Some(ALREADY_DISABLED_REFUSAL),
            "case {:?}: expected the message {ALREADY_DISABLED_REFUSAL:?}, got {:?} with body {}",
            row.case,
            refusal.first("Error/Message"),
            refusal.body
        );

        // Nothing was configured, so the read still reports the posture it did before.
        let read = get_zone(&router, &zone_id).await;
        assert_status(
            row.case,
            "GetHostedZone after the refusal",
            &read,
            row.expected_status(),
        );
        assert_container_present(row.case, "GetHostedZone after the refusal", &read);
    }
}

#[tokio::test]
async fn a_features_update_for_an_id_that_names_no_zone_is_a_not_found() {
    // The rule the same check exercises next: a zone-addressed update answers
    // NoSuchHostedZone for an id no zone carries, naming the id it was asked about, and
    // leaves every real zone's report alone. The rows span the id shapes a caller can
    // send, including the `/hostedzone/`-prefixed form a HostedZone hands back.
    let router = router();
    let row = &zone_rows()[0];
    let (_, real) = create_row(&router, row, "not-found-contrast").await;

    for (case, sent, looked_for) in [
        ("a minted shape", "Z00000000000000000000", "Z00000000000000000000"),
        ("another minted shape", "Z12345678901234567890", "Z12345678901234567890"),
        ("not an id at all", "BOGUS", "BOGUS"),
        ("one character", "Z", "Z"),
        (
            // The prefixed form, kept inside `ResourceId`'s modelled length of 32.
            "the prefixed form a HostedZone hands back",
            "%2Fhostedzone%2FZ000000000000000001",
            "Z000000000000000001",
        ),
    ] {
        for enable in [true, false] {
            let label = format!("{case}, enable={enable}");
            let refusal = update_features(&router, sent, enable).await;
            assert_eq!(
                refusal.status, 404,
                "case {label:?}: expected HTTP 404, got {} with body {}",
                refusal.status, refusal.body
            );
            assert_eq!(
                refusal.error_code(),
                "NoSuchHostedZone",
                "case {label:?}: expected error code NoSuchHostedZone, got {:?} with body {}",
                refusal.error_code(),
                refusal.body
            );
            // Fixed text plus the id the request asked about, which is what lets a caller
            // tell which id of a batch was the missing one.
            let expected = format!("No hosted zone found with ID: {looked_for}");
            assert_eq!(
                refusal.first("Error/Message"),
                Some(expected.as_str()),
                "case {label:?}: expected the message {expected:?}, got {:?} with body {}",
                refusal.first("Error/Message"),
                refusal.body
            );
        }
    }

    // The real zone is untouched by any of that.
    let read = get_zone(&router, &real).await;
    assert_status(
        row.case,
        "GetHostedZone after the not-founds",
        &read,
        row.expected_status(),
    );
}

// ---------------------------------------------------------------------------
// A configured zone and a never-configured one are told apart by the listing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_account_listing_reports_the_status_of_the_zone_an_update_configured() {
    // The rule's point: both zones report their posture on their own read, and the
    // ACCOUNT-WIDE listing reports the status of the one an accepted update configured —
    // so a client enumerating the account can still tell the two apart. The rows are the
    // settings an update can ask for, each read back off the zone that was asked for it.
    let router = router();
    let configured = {
        let (_, id) = create_row(&router, &zone_rows()[0], "configured-zone").await;
        id
    };
    let untouched_row = &zone_rows()[3];
    let untouched = {
        let (_, id) = create_row(&router, untouched_row, "untouched-zone").await;
        id
    };

    for (case, enable, moving_to, settles_at) in [
        (
            "an accepted enable",
            true,
            ACCELERATED_RECOVERY_ENABLING,
            ACCELERATED_RECOVERY_ENABLED,
        ),
        (
            "an accepted disable",
            false,
            ACCELERATED_RECOVERY_DISABLING,
            ACCELERATED_RECOVERY_DISABLED,
        ),
    ] {
        let reply = update_features(&router, &configured, enable).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected 200 from UpdateHostedZoneFeatures, got {} with body {}",
            reply.status, reply.body
        );
        // The propagation span is never zero, so the zone is reported MOVING straight
        // after the call that started it.
        let moving = get_zone(&router, &configured).await;
        assert_eq!(
            reported_statuses(&moving),
            vec![moving_to],
            "case {case:?}: the zone must report {moving_to} straight after the update, got {:?} \
             with body {}",
            reported_statuses(&moving),
            moving.body
        );

        let (settled, body) = poll_until_status(&router, &configured, settles_at).await;
        assert_eq!(
            settled.as_deref(),
            Some(settles_at),
            "case {case:?}: the zone must reach {settles_at}, got {settled:?} with body {body}"
        );

        // The zone beside it, which nothing configured, reports its own posture — each
        // zone's container is filled from that zone's own state.
        let other = get_zone(&router, &untouched).await;
        assert_status(
            case,
            "GetHostedZone on the untouched zone",
            &other,
            untouched_row.expected_status(),
        );
    }

    // And the listing tells the two apart: exactly one zone of the account holds a setting
    // of the feature, and the status it reports is that zone's own.
    let listed = call(&router, "GET", "/2013-04-01/hostedzone", "").await;
    assert_eq!(
        reported_statuses(&listed),
        vec![ACCELERATED_RECOVERY_DISABLED],
        "the listing must report the configured zone's own status and none for the untouched \
         zone, got {:?} with body {}",
        reported_statuses(&listed),
        listed.body
    );
}
