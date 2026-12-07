// SPDX-License-Identifier: CC0-1.0

//! The flat `maintenanceWindow` a channel-shaped body carries is THAT CHANNEL's window.
//!
//! The modelled maintenance surface — `Maintenance` -> `MaintenanceStatus`
//! (`smithy_query(query="shape", shape="MaintenanceStatus")`: maintenanceDay,
//! maintenanceStartTime, maintenanceDeadline, maintenanceScheduledDate) — is the channel's
//! own persisted state: the day and the start time its create request chose member by
//! member ("Choose one day of the week for maintenance", "Choose the hour that maintenance
//! will start"), with the service selecting, per channel, whichever of the two the request
//! left out. The flat member the recorded wire carries beside that sub-structure is read out
//! of it, so it moves with the channel's stored settings and is NOT one value every channel
//! shares.
//!
//! `crate::channel_maintenance_and_egress` pins which members a channel body carries and
//! that the window a request CHOOSES is the one it reports. This suite pins the other half:
//! that the reported window belongs to the channel it was read from — it differs between
//! channels created by the same request, it is the same on every read of one channel, and it
//! follows an update that moves it.
//!
//! Every test drives the service the way a client does — through
//! `MultiServiceRouter::dispatch` with real HTTP requests — so what is asserted is the
//! emulator's wire behaviour, not an internal function's return value.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::channel_lifecycle::{describe, described_once_in};
use crate::wire::{call, medialive};

/// Every value `MaintenanceDay` declares, in the model's own order
/// (`smithy_query(query="shape", shape="MaintenanceDay")`: MONDAY | TUESDAY | WEDNESDAY |
/// THURSDAY | FRIDAY | SATURDAY | SUNDAY), which is the set a selected maintenance day comes
/// from.
const MAINTENANCE_DAYS: [&str; 7] = [
    "MONDAY",
    "TUESDAY",
    "WEDNESDAY",
    "THURSDAY",
    "FRIDAY",
    "SATURDAY",
    "SUNDAY",
];

/// How many channels the per-channel test creates: one for every day the enum declares, so a
/// service that selected a window per channel cannot answer them all alike by accident.
const CHANNELS: usize = MAINTENANCE_DAYS.len();

async fn create(router: &MultiServiceRouter, body: Value) -> Value {
    let body = crate::support::resolved_channel_body(router, body).await;
    let (status, response) = call(router, "POST", "/prod/channels", Some(body)).await;
    assert_eq!(
        status, 201,
        "CreateChannel: expected 201, got {status}: {response}"
    );
    response["channel"].clone()
}

/// The flat `maintenanceWindow` member one channel-shaped body reports.
fn flat_window(body: &Value) -> String {
    body["maintenanceWindow"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The window the body's own modelled sub-structure selects, as the flat member reports it:
/// the day it falls on and the time it starts at.
fn window_of_the_stored_settings(body: &Value) -> String {
    let settings = &body["maintenance"];
    let day = settings["maintenanceDay"].as_str().unwrap_or_default();
    let start = settings["maintenanceStartTime"].as_str().unwrap_or_default();
    format!("{day} {start}")
}

/// The flat member reports the window THIS body's maintenance settings select, and those
/// settings name a day the enum declares and a whole hour of the day.
fn assert_the_window_is_the_bodys_own(case: &str, read: &str, body: &Value) {
    let settings = &body["maintenance"];
    let day = settings["maintenanceDay"].as_str().unwrap_or_default();
    assert!(
        MAINTENANCE_DAYS.contains(&day),
        "case {case:?}: {read}: expected a maintenanceDay from {MAINTENANCE_DAYS:?}, got {:?}",
        settings["maintenanceDay"]
    );
    let start = settings["maintenanceStartTime"].as_str().unwrap_or_default();
    let hour = start.strip_suffix(":00").unwrap_or_default();
    assert!(
        hour.len() == 2 && hour.parse::<u32>().is_ok_and(|hour| hour < 24),
        "case {case:?}: {read}: expected a maintenanceStartTime naming a whole hour (HH:00), \
         got {:?}",
        settings["maintenanceStartTime"]
    );
    assert_eq!(
        flat_window(body),
        window_of_the_stored_settings(body),
        "case {case:?}: {read}: expected the flat member to report this channel's own window \
         {:?}, got {:?}",
        settings,
        body["maintenanceWindow"]
    );
}

/// Rule: the window a channel-shaped body reports is the window of the channel that body
/// describes. Channels created by the SAME request each get their own selection, so the
/// member cannot be one value shared by all of them, and the window one channel reports is
/// the same through its create and through a later read.
///
/// The rows are channels, created identically and differing only in being different
/// channels — one per day the enum declares.
#[tokio::test]
async fn each_channel_reports_its_own_selected_window() {
    let router = medialive();
    let mut reported: BTreeSet<String> = BTreeSet::new();

    for index in 0..CHANNELS {
        let case = format!("channel {index} of {CHANNELS}, created with no maintenance member");
        let created = create(&router, json!({ "name": format!("window-{index}") })).await;
        let id = created["id"].as_str().unwrap_or_default().to_string();
        assert_the_window_is_the_bodys_own(&case, "CreateChannel", &created);

        let settled = described_once_in(&router, &case, &id, "IDLE").await;
        assert_the_window_is_the_bodys_own(&case, "DescribeChannel", &settled);
        assert_eq!(
            flat_window(&settled),
            flat_window(&created),
            "case {case:?}: expected the channel's window to be the same on every read, \
             CreateChannel reported {:?} and DescribeChannel {:?}",
            created["maintenanceWindow"],
            settled["maintenanceWindow"]
        );

        reported.insert(flat_window(&created));
    }

    assert!(
        reported.len() > 1,
        "expected the {CHANNELS} channels to report windows of their own, got the single \
         value {reported:?} for all of them"
    );
}

/// One row of the account table: the case, the `maintenance` the create request names, and
/// the day and the start time that request chose (`None` where it left the choice to the
/// service).
type AccountRow = (
    &'static str,
    Option<Value>,
    Option<&'static str>,
    Option<&'static str>,
);

/// The window the write below moves one channel to: a day and a whole hour no row of the
/// account table chooses, so a channel reporting it is a channel the write reached.
const MOVED: &str = "SATURDAY 11:00";

/// Rule: the window is the CHANNEL's own state, so a write that moves one channel's window
/// moves only that channel's — every other channel of the same account keeps reporting the
/// window its own settings select, and no read of it answers the account's last write.
///
/// The rows are the channels of ONE account, differing along which maintenance members their
/// create request chose: both, the day alone, the start time alone, and neither. The first of
/// them is the one the write moves; the rest must not budge.
#[tokio::test]
async fn moving_one_channels_window_leaves_every_other_channel_alone() {
    let table: [AccountRow; 4] = [
        (
            "both the day and the hour",
            Some(json!({ "maintenanceDay": "MONDAY", "maintenanceStartTime": "02:00" })),
            Some("MONDAY"),
            Some("02:00"),
        ),
        (
            "the day alone",
            Some(json!({ "maintenanceDay": "FRIDAY" })),
            Some("FRIDAY"),
            None,
        ),
        (
            "the start time alone",
            Some(json!({ "maintenanceStartTime": "23:00" })),
            None,
            Some("23:00"),
        ),
        ("the service's own selection", None, None, None),
    ];

    let router = medialive();
    // (case, the channel's id, the window it reports)
    let mut channels: Vec<(&str, String, String)> = Vec::new();

    for (case, requested, chosen_day, chosen_start) in table {
        let mut body = json!({ "name": format!("account-{case}") });
        if let Some(requested) = requested {
            body["maintenance"] = requested;
        }
        let created = create(&router, body).await;
        let id = created["id"].as_str().unwrap_or_default().to_string();
        assert_the_window_is_the_bodys_own(case, "CreateChannel", &created);

        // What the request chose is what this channel reports; what it left out the
        // service selected for this channel.
        if let Some(day) = chosen_day {
            assert_eq!(
                created["maintenance"]["maintenanceDay"],
                json!(day),
                "case {case:?}: expected the chosen maintenanceDay {day}, got {:?}",
                created["maintenance"]
            );
        }
        if let Some(start) = chosen_start {
            assert_eq!(
                created["maintenance"]["maintenanceStartTime"],
                json!(start),
                "case {case:?}: expected the chosen maintenanceStartTime {start}, got {:?}",
                created["maintenance"]
            );
        }

        let window = flat_window(&created);
        assert_ne!(
            window, MOVED,
            "case {case:?}: the row must start from a window the write below does not name, \
             got {window:?}"
        );
        channels.push((case, id, window));
    }

    // Every channel of the account takes a write only once the clock has settled it, so
    // reach that state by polling for it rather than by waiting a fixed span.
    for (case, id, window) in &channels {
        let settled = described_once_in(&router, case, id, "IDLE").await;
        assert_the_window_is_the_bodys_own(case, "DescribeChannel once settled", &settled);
        assert_eq!(
            &flat_window(&settled),
            window,
            "case {case:?}: expected the channel's own window {window:?}, got {:?}",
            settled["maintenanceWindow"]
        );
    }

    let (moved_case, moved_id, _) = channels[0].clone();
    let (status, updated) = call(
        &router,
        "PUT",
        &format!("/prod/channels/{moved_id}"),
        Some(json!({
            "maintenance": { "maintenanceDay": "SATURDAY", "maintenanceStartTime": "11:00" },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {moved_case:?}: UpdateChannel: expected 200, got {status}: {updated}"
    );
    assert_the_window_is_the_bodys_own(moved_case, "UpdateChannel", &updated["channel"]);
    assert_eq!(
        flat_window(&updated["channel"]),
        MOVED,
        "case {moved_case:?}: expected the moved window {MOVED:?}, got {:?}",
        updated["channel"]["maintenanceWindow"]
    );

    // The write reached ONE channel: every other one still reports its own window.
    for (case, id, window) in channels.iter().skip(1) {
        let (status, described) = describe(&router, id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeChannel: expected 200, got {status}: {described}"
        );
        assert_the_window_is_the_bodys_own(
            case,
            "DescribeChannel after another channel's window moved",
            &described,
        );
        assert_eq!(
            &flat_window(&described),
            window,
            "case {case:?}: expected the channel to keep its own window {window:?} when \
             another channel's moved, got {:?}",
            described["maintenanceWindow"]
        );
    }

    let settled = described_once_in(&router, moved_case, &moved_id, "IDLE").await;
    assert_eq!(
        flat_window(&settled),
        MOVED,
        "case {moved_case:?}: expected the moved channel to keep reporting {MOVED:?}, got {:?}",
        settled["maintenanceWindow"]
    );
}

/// Rule: the flat member follows the channel's stored settings, so a write that moves the
/// window moves what every channel-shaped response reports — the member is read out of
/// state, not fixed for the channel's lifetime.
///
/// The rows differ along which members the update names: both, the day alone and the start
/// time alone, at days and hours the create did not choose, including the last hour of the
/// day.
#[tokio::test]
async fn a_window_a_caller_moves_is_the_window_every_read_reports() {
    // (case, the `maintenance` the update names, the day it moves to, the start time it
    //  moves to)
    let table: [(&str, Value, Option<&str>, Option<&str>); 3] = [
        (
            "both, at the last hour of the day",
            json!({ "maintenanceDay": "SATURDAY", "maintenanceStartTime": "23:00" }),
            Some("SATURDAY"),
            Some("23:00"),
        ),
        (
            "the day alone",
            json!({ "maintenanceDay": "THURSDAY" }),
            Some("THURSDAY"),
            None,
        ),
        (
            "the start time alone",
            json!({ "maintenanceStartTime": "07:00" }),
            None,
            Some("07:00"),
        ),
    ];

    for (case, patch, moved_day, moved_start) in table {
        let router = medialive();
        let created = create(
            &router,
            json!({
                "name": format!("moved-{case}"),
                "maintenance": { "maintenanceDay": "MONDAY", "maintenanceStartTime": "02:00" },
            }),
        )
        .await;
        let id = created["id"].as_str().unwrap_or_default().to_string();
        assert_eq!(
            flat_window(&created),
            "MONDAY 02:00",
            "case {case:?}: CreateChannel: expected the window the request chose, got {:?}",
            created["maintenanceWindow"]
        );

        // A channel takes a write only once the clock has settled it, so reach IDLE by
        // polling for it rather than by waiting a fixed span.
        described_once_in(&router, case, &id, "IDLE").await;

        let (status, updated) = call(
            &router,
            "PUT",
            &format!("/prod/channels/{id}"),
            Some(json!({ "maintenance": patch.clone() })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateChannel: expected 200, got {status}: {updated}"
        );
        let channel = updated["channel"].clone();
        assert_the_window_is_the_bodys_own(case, "UpdateChannel", &channel);

        // What the patch named moved; what it left out kept the window the create chose.
        let expected = format!(
            "{} {}",
            moved_day.unwrap_or("MONDAY"),
            moved_start.unwrap_or("02:00")
        );
        assert_eq!(
            flat_window(&channel),
            expected,
            "case {case:?}: UpdateChannel: expected the moved window {expected:?}, got {:?}",
            channel["maintenanceWindow"]
        );

        let (status, described) = describe(&router, &id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeChannel: expected 200, got {status}: {described}"
        );
        assert_the_window_is_the_bodys_own(case, "DescribeChannel after the update", &described);
        assert_eq!(
            flat_window(&described),
            expected,
            "case {case:?}: DescribeChannel after the update: expected {expected:?}, got {:?}",
            described["maintenanceWindow"]
        );

        // An update leaves the channel settling again, and a delete is taken only once it
        // has settled: poll for that state rather than waiting a fixed span.
        let settled = described_once_in(&router, case, &id, "IDLE").await;
        assert_the_window_is_the_bodys_own(case, "DescribeChannel once settled again", &settled);

        let (status, deleted) =
            call(&router, "DELETE", &format!("/prod/channels/{id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteChannel: expected 200, got {status}: {deleted}"
        );
        assert_the_window_is_the_bodys_own(case, "DeleteChannel", &deleted);
        assert_eq!(
            flat_window(&deleted),
            expected,
            "case {case:?}: DeleteChannel: expected the channel's moved window {expected:?}, \
             got {:?}",
            deleted["maintenanceWindow"]
        );
    }
}
