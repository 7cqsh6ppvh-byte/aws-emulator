// SPDX-License-Identifier: CC0-1.0

//! The ONE configuration-change rule every campaign-configuration operation judges a
//! call by, driven end to end over the wire through each of those operations.
//!
//! `UpdateCampaignSource`, `UpdateCampaignSchedule`, `UpdateCampaignFlowAssociation`,
//! the entry-limits, communication-limits and communication-time updates and the three
//! deletions beside them all resolve and judge a campaign through the same entry point
//! on this service's store, so these cases hold every one of them to that rule rather
//! than to one copy of it:
//!
//! * a campaign in a state the LIFECYCLE moves nothing out of — whether a call wrote it
//!   there or the clock did — takes no further configuration change: it is refused with
//!   HTTP 409 `InvalidCampaignStateException` naming that state, with the same sentence
//!   from every one of the operations, and nothing about the campaign is written. Which
//!   states those are is the lifecycle transition table's own answer, read off it rather
//!   than listed a second time, so this gate and the lifecycle cannot come to disagree
//!   about which campaigns are past running;
//! * a campaign in any state that still takes the change is served, and the call moves
//!   no lifecycle;
//! * an id the request's region holds no campaign under is HTTP 404
//!   `ResourceNotFoundException` with the sentence that operation's own wire states — the
//!   lookup sentence, naming the id or not, as `campaign_not_found_message.rs` tables it.
//!
//! The campaign's `lastModifiedTime` is the same one rule read from the other side: it
//! is the instant of the write that last changed a part of the campaign a reader
//! projects — its definition, its configuration or its tag map — so every operation
//! that writes one of those moves it, and a call that is refused or that writes nothing
//! — a read, a lifecycle move, a removal with nothing to remove, a rename onto the name
//! the campaign already carries, a configuration update restating the value the campaign
//! already holds, a tag write leaving the map the campaign already held —
//! leaves it exactly as it was. `UpdateCampaignName`, the two channel-subtype-config
//! operations and the two tagging operations are writers of the campaign as well, so
//! they are driven here beside the operations the state rule above covers.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::ops::types::CAMPAIGN_STATE_VALUES;
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state::{
    campaign_id_not_found_message, CampaignAction, CampaignState, CAMPAIGN_NOT_FOUND_MESSAGE,
    TAG_KEY_MAX_LENGTH,
};
use smithy_server_runtime::MultiServiceRouter;

use super::common::{
    call, campaign_state, create_campaign_with, describe_campaign, drive_lifecycle, error_code,
    instant, last_modified_time, router, tag_path, Harness,
};

/// One campaign-configuration operation: the request the model binds it to, relative
/// to `/v2/campaigns/{id}`, and a well-formed body for it.
#[derive(Debug, Clone)]
struct Configure {
    operation: &'static str,
    method: &'static str,
    suffix: String,
    body: Value,
    /// Whether this operation's not-found sentence NAMES the id it was asked about, as
    /// its own wire states it (`campaign_not_found_message.rs` holds the whole table).
    names_the_id: bool,
}

/// Every operation that changes a campaign's configuration — the ones whose model
/// declares `InvalidCampaignStateException` beside `ResourceNotFoundException`.
///
/// The `config` query values come from the model's own catalogs
/// (`CommunicationLimitsConfigType` and `CommunicationTimeConfigType`, as
/// `COMMUNICATION_LIMITS_CONFIG_TYPE_VALUES` / `COMMUNICATION_TIME_CONFIG_TYPE_VALUES`
/// in this crate's `ops::types` render them).
fn configuration_operations() -> Vec<Configure> {
    let row = |operation: &'static str,
               method: &'static str,
               suffix: &str,
               body: Value,
               names_the_id: bool| Configure {
        operation,
        method,
        suffix: suffix.to_string(),
        body,
        names_the_id,
    };
    vec![
        row(
            "UpdateCampaignSource",
            "POST",
            "/source",
            json!({"source": {
                "customerProfilesSegmentArn":
                    "arn:aws:profile:us-east-1:000000000000:segment/one-rule"
            }}),
            true,
        ),
        row(
            "UpdateCampaignSchedule",
            "POST",
            "/schedule",
            // A window that is still open, so a served call leaves the campaign's
            // clock-derived state exactly where it was.
            json!({"schedule": {"startTime": instant(60.0), "endTime": instant(7_200.0)}}),
            false,
        ),
        row(
            "UpdateCampaignFlowAssociation",
            "POST",
            "/flow",
            json!({
                "connectCampaignFlowArn":
                    "arn:aws:connect:us-east-1:000000000000:instance/i-1/flow/f-1"
            }),
            true,
        ),
        row(
            "UpdateCampaignEntryLimits",
            "POST",
            "/entry-limits",
            json!({"entryLimitsConfig": {"maxEntryCount": 4, "minEntryInterval": "PT45M"}}),
            true,
        ),
        row(
            "DeleteCampaignEntryLimits",
            "DELETE",
            "/entry-limits",
            Value::Null,
            true,
        ),
        row(
            "UpdateCampaignCommunicationLimits",
            "POST",
            "/communication-limits",
            json!({"communicationLimitsOverride": {"allChannelSubtypes": {
                "communicationLimitsList": [
                    {"maxCountPerRecipient": 3, "frequency": 2, "unit": "DAY"}
                ]
            }}}),
            true,
        ),
        row(
            "DeleteCampaignCommunicationLimits",
            "DELETE",
            "/communication-limits?config=ALL_CHANNEL_SUBTYPES",
            Value::Null,
            true,
        ),
        row(
            "UpdateCampaignCommunicationTime",
            "POST",
            "/communication-time",
            json!({"communicationTimeConfig": {
                "localTimeZoneConfig": {"defaultTimeZone": "America/Los_Angeles"},
                "telephony": {"openHours": {
                    "dailyHours": {"TUESDAY": [{"startTime": "T08:00", "endTime": "T18:00"}]}
                }}
            }}),
            false,
        ),
        row(
            "DeleteCampaignCommunicationTime",
            "DELETE",
            "/communication-time?config=TELEPHONY",
            Value::Null,
            false,
        ),
    ]
}

/// The configuration a case's campaign is created carrying, so a write that slipped
/// past a refusal would show in `DescribeCampaign` whichever operation made it.
fn created_configuration() -> Value {
    json!({
        "source": {
            "customerProfilesSegmentArn":
                "arn:aws:profile:us-east-1:000000000000:segment/as-created"
        },
        "connectCampaignFlowArn":
            "arn:aws:connect:us-east-1:000000000000:instance/i-0/flow/f-0",
        "entryLimitsConfig": {"maxEntryCount": 9, "minEntryInterval": "P1D"},
        "communicationLimitsOverride": {"allChannelSubtypes": {
            "communicationLimitsList": [
                {"maxCountPerRecipient": 1, "frequency": 1, "unit": "DAY"}
            ]
        }},
        "communicationTimeConfig": {
            "localTimeZoneConfig": {"defaultTimeZone": "America/New_York"},
            "telephony": {"openHours": {
                "dailyHours": {"MONDAY": [{"startTime": "T09:00", "endTime": "T17:00"}]}
            }}
        },
    })
}

/// One configuration call on `id`, as the request the model binds it to.
async fn configure(
    router: &MultiServiceRouter,
    region: &str,
    id: &str,
    op: &Configure,
) -> (u16, Value) {
    call(
        router,
        region,
        op.method,
        &format!("/v2/campaigns/{id}{}", op.suffix),
        &op.body,
    )
    .await
}

/// A campaign carrying [`created_configuration`], plus `window` as its schedule when
/// given (offsets in seconds from now — a closed window is how a case reaches the
/// state the CLOCK owns), put through `setup`. Hands back the minted id.
async fn configured_campaign(
    router: &Harness,
    region: &str,
    instance: &str,
    name: &str,
    window: Option<(f64, f64)>,
    setup: &[&str],
    case: &str,
) -> String {
    let mut extra = created_configuration();
    if let Some((start, end)) = window {
        extra["schedule"] = json!({"startTime": instant(start), "endTime": instant(end)});
    }
    let id = create_campaign_with(router, region, instance, name, extra).await;
    drive_lifecycle(router, region, &id, setup, case).await;
    id
}

/// A state a case drives a campaign to, and how it gets there: the run window the
/// campaign is created with (`None` for no schedule at all) and the lifecycle actions
/// driven over it.
#[derive(Debug, Clone, Copy)]
struct StateFixture {
    state: &'static str,
    window: Option<(f64, f64)>,
    setup: &'static [&'static str],
}

/// Every value of the model's `CampaignState` catalog the API can reach whose run the
/// lifecycle can still move: `Initialized` before any action, and the two a lifecycle
/// call writes without ending the run. `Failed` is the one value no call in this slice
/// reaches, and the states the lifecycle moves nothing out of are [`TERMINAL`].
const CONFIGURABLE: &[StateFixture] = &[
    StateFixture {
        state: "Initialized",
        window: None,
        setup: &[],
    },
    StateFixture {
        state: "Running",
        window: None,
        setup: &["start"],
    },
    StateFixture {
        state: "Paused",
        window: None,
        setup: &["start", "pause"],
    },
    // Started inside a window that is still OPEN: the clock has not finished this
    // campaign, so it is still configurable.
    StateFixture {
        state: "Running",
        window: Some((-60.0, 7_200.0)),
        setup: &["start"],
    },
];

/// Every state the API can reach that the lifecycle moves nothing out of, and how a case
/// gets a campaign there — one written by a CALL (`StopCampaign` ends the run) and one
/// the CLOCK wrote on its own (a run window that has closed), so the rule is read the
/// same whoever left the campaign where it is.
const TERMINAL: &[StateFixture] = &[
    StateFixture {
        state: "Stopped",
        window: None,
        setup: &["start", "stop"],
    },
    StateFixture {
        state: "Completed",
        window: Some((-7_200.0, -3_600.0)),
        setup: &["start"],
    },
];

/// Every configuration operation refuses a campaign in a state the lifecycle moves
/// nothing out of, with one status, one code, one reported state and one sentence — and
/// writes nothing.
#[tokio::test]
async fn every_configuration_operation_refuses_a_terminal_campaign_alike() {
    let region = "us-west-2";
    let instance = "configuration-one-rule";
    let router = router();

    for op in configuration_operations() {
        for (index, row) in TERMINAL.iter().enumerate() {
            let case = format!("{} on a {} campaign", op.operation, row.state);
            let id = configured_campaign(
                &router,
                region,
                instance,
                &format!("one-rule-terminal-{}-{index}", op.operation),
                row.window,
                row.setup,
                &case,
            )
            .await;
            let state = campaign_state(&router, region, &id, &case).await;
            assert_eq!(
                state, row.state,
                "case {case:?}: expected the setup to leave the campaign at {:?}, got {state:?}",
                row.state
            );
            let before = describe_campaign(&router, region, &id, &case).await;

            let (status, body) = configure(&router, region, &id, &op).await;
            assert_eq!(
                status, 409,
                "case {case:?}: expected HTTP 409, got {status} {body}"
            );
            assert!(
                error_code(&body).ends_with("InvalidCampaignStateException"),
                "case {case:?}: expected InvalidCampaignStateException, got {}",
                error_code(&body)
            );
            assert_eq!(
                body["state"].as_str(),
                Some(row.state),
                "case {case:?}: expected the refusal to name state {:?}, got {:?}",
                row.state,
                body["state"]
            );
            let expected_message =
                format!("A campaign in state {} cannot be reconfigured", row.state);
            assert_eq!(
                body["message"].as_str(),
                Some(expected_message.as_str()),
                "case {case:?}: expected {expected_message:?}, got {:?}",
                body["message"]
            );

            let after = describe_campaign(&router, region, &id, &case).await;
            assert_eq!(
                after, before,
                "case {case:?}: a refusal must write nothing, got {after}"
            );
        }
    }
}

/// The set of states this gate refuses in is the LIFECYCLE table's own set of states
/// nothing moves out of — not a second set beside it.
///
/// The table spans the whole `CampaignState` catalog (source: `CAMPAIGN_STATE_VALUES`,
/// the model's `CampaignState` enum) against the whole action catalog
/// (`CampaignAction::ALL`, one action per lifecycle operation the model binds), so a
/// state the lifecycle moves nowhere is exactly a state no configuration change is taken
/// in, whichever side a maintainer reads first.
#[tokio::test]
async fn the_configuration_gate_refuses_exactly_the_states_the_lifecycle_moves_nothing_out_of() {
    let catalog = [
        CampaignState::Initialized,
        CampaignState::Running,
        CampaignState::Paused,
        CampaignState::Stopped,
        CampaignState::Completed,
        CampaignState::Failed,
    ];
    for state in catalog {
        let moves_nowhere = CampaignAction::ALL
            .iter()
            .all(|action| state.after(*action).is_none());
        let case = state.as_wire();
        assert_eq!(
            state.is_terminal(),
            moves_nowhere,
            "case {case:?}: expected is_terminal {moves_nowhere}, got {}",
            state.is_terminal()
        );
        assert_eq!(
            state.accepts_configuration_change(),
            !moves_nowhere,
            "case {case:?}: expected accepts_configuration_change {}, got {}",
            !moves_nowhere,
            state.accepts_configuration_change()
        );
    }

    // Exhaustive over the model's own catalog, so a state the model gains cannot slip
    // past this unjudged.
    let judged: Vec<&str> = catalog.iter().map(|state| state.as_wire()).collect();
    assert_eq!(
        judged.len(),
        CAMPAIGN_STATE_VALUES.len(),
        "case \"the catalog\": expected {CAMPAIGN_STATE_VALUES:?} to be judged, got {judged:?}"
    );
    for value in CAMPAIGN_STATE_VALUES {
        assert!(
            judged.contains(value),
            "case {value:?}: expected the state to be judged, got {judged:?}"
        );
    }
}

/// A state the API can reach as the STORE's own value, beside how a case gets a campaign
/// there: a row weighed against [`CampaignState::after`] as well as against the wire.
#[derive(Debug, Clone, Copy)]
struct Reachable {
    state: CampaignState,
    window: Option<(f64, f64)>,
    setup: &'static [&'static str],
}

/// The same one set, read over the WIRE: in every state the API can reach, whether a
/// lifecycle call still moves the campaign and whether a configuration change is taken
/// are the same answer.
///
/// Each row is driven on a campaign of its own, so a lifecycle call that IS accepted
/// cannot carry the next row's campaign somewhere else: for every state the slice
/// reaches, every one of the four lifecycle actions is called from it and weighed
/// against `CampaignState::after`, and `UpdateCampaignSource` is weighed against the
/// gate — served, with the new source stored, exactly where some action still moves the
/// campaign, and refused as HTTP 409 with the stored source untouched exactly where none
/// does.
#[tokio::test]
async fn a_lifecycle_that_moves_nothing_and_a_configuration_change_refused_are_one_answer() {
    let region = "ca-central-1";
    let instance = "configuration-one-rule-terminality";
    let router = router();

    // Every reachable state, with the setup that gets a campaign there — `Failed` is the
    // one catalog value no call in this slice reaches.
    let reachable: &[Reachable] = &[
        Reachable {
            state: CampaignState::Initialized,
            window: None,
            setup: &[],
        },
        Reachable {
            state: CampaignState::Running,
            window: None,
            setup: &["start"],
        },
        Reachable {
            state: CampaignState::Paused,
            window: None,
            setup: &["start", "pause"],
        },
        Reachable {
            state: CampaignState::Stopped,
            window: None,
            setup: &["start", "stop"],
        },
        Reachable {
            state: CampaignState::Completed,
            window: Some((-7_200.0, -3_600.0)),
            setup: &["start"],
        },
    ];
    // The wire path each action is asked for on, beside the action the store reads.
    let actions: &[(CampaignAction, &str)] = &[
        (CampaignAction::Start, "start"),
        (CampaignAction::Pause, "pause"),
        (CampaignAction::Resume, "resume"),
        (CampaignAction::Stop, "stop"),
    ];

    for (index, row) in reachable.iter().enumerate() {
        let (state, window, setup) = (row.state, row.window, row.setup);
        for (action, path) in actions {
            let case = format!("{path} on a {} campaign", state.as_wire());
            let id = configured_campaign(
                &router,
                region,
                instance,
                &format!("terminality-{index}-{path}"),
                window,
                setup,
                &case,
            )
            .await;
            let reported = campaign_state(&router, region, &id, &case).await;
            assert_eq!(
                reported,
                state.as_wire(),
                "case {case:?}: expected the setup to leave the campaign at {:?}, got {reported:?}",
                state.as_wire()
            );

            let (status, body) = call(
                &router,
                region,
                "POST",
                &format!("/v2/campaigns/{id}/{path}"),
                &Value::Null,
            )
            .await;
            let expected = if state.after(*action).is_some() { 200 } else { 409 };
            assert_eq!(
                status, expected,
                "case {case:?}: expected HTTP {expected}, got {status} {body}"
            );
        }

        let case = format!("UpdateCampaignSource on a {} campaign", state.as_wire());
        let id = configured_campaign(
            &router,
            region,
            instance,
            &format!("terminality-{index}-source"),
            window,
            setup,
            &case,
        )
        .await;
        let source = json!({"customerProfilesSegmentArn": format!(
            "arn:aws:profile:ca-central-1:000000000000:segment/{}",
            state.as_wire()
        )});
        let before = describe_campaign(&router, region, &id, &case).await;
        let (status, body) = call(
            &router,
            region,
            "POST",
            &format!("/v2/campaigns/{id}/source"),
            &json!({"source": source}),
        )
        .await;
        let moves = CampaignAction::ALL
            .iter()
            .any(|action| state.after(*action).is_some());
        let after = describe_campaign(&router, region, &id, &case).await;
        if moves {
            assert_eq!(
                status, 200,
                "case {case:?}: a campaign the lifecycle still moves takes the change, \
                 got {status} {body}"
            );
            assert_eq!(
                after["source"], source,
                "case {case:?}: expected the source {source}, got {:?}",
                after["source"]
            );
        } else {
            assert_eq!(
                status, 409,
                "case {case:?}: a campaign the lifecycle moves nowhere takes no change, \
                 got {status} {body}"
            );
            assert!(
                error_code(&body).ends_with("InvalidCampaignStateException"),
                "case {case:?}: expected InvalidCampaignStateException, got {}",
                error_code(&body)
            );
            assert_eq!(
                after, before,
                "case {case:?}: a refusal must write nothing, got {after}"
            );
        }
    }
}

/// Every configuration operation is SERVED for a campaign in any state that still
/// takes the change, and the call moves no lifecycle.
#[tokio::test]
async fn every_configuration_operation_serves_a_configurable_campaign() {
    let region = "eu-west-1";
    let instance = "configuration-one-rule-served";
    let router = router();

    for op in configuration_operations() {
        for (index, row) in CONFIGURABLE.iter().enumerate() {
            let case = format!(
                "{} on a {} campaign (row {index})",
                op.operation, row.state
            );
            let id = configured_campaign(
                &router,
                region,
                instance,
                &format!("one-rule-served-{}-{index}", op.operation),
                row.window,
                row.setup,
                &case,
            )
            .await;
            let before = campaign_state(&router, region, &id, &case).await;
            assert_eq!(
                before, row.state,
                "case {case:?}: expected the setup to leave the campaign at {:?}, \
                 got {before:?}",
                row.state
            );

            let (status, body) = configure(&router, region, &id, &op).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} {body}"
            );
            let after = campaign_state(&router, region, &id, &case).await;
            assert_eq!(
                after, before,
                "case {case:?}: a configuration change moves no lifecycle, got {after:?}"
            );
        }
    }
}

/// An id no campaign of the request's region answers to is the same refusal from every
/// configuration operation, over several well-formed ids — so the refusal is "no such
/// campaign" rather than anything about one id's shape, and a campaign of another
/// region is exactly that: absent here, and untouched.
#[tokio::test]
async fn every_configuration_operation_refuses_an_unknown_id_alike() {
    let home = "us-east-1";
    let away = "ap-south-1";
    let instance = "configuration-one-rule-404";
    let router = router();
    let kept = configured_campaign(&router, home, instance, "kept", None, &[], "the kept campaign")
        .await;
    let before = describe_campaign(&router, home, &kept, "the kept campaign").await;

    // Each row is within `CampaignId`'s pattern `^[-:/a-zA-Z0-9]+$` and its 1..256
    // length bound (source: the operations' `id` member), carries no `/` — the id
    // travels as one path label — and none of them is the id the create above minted.
    let unknown = [
        ("a minted-shaped id", "000000009999".to_string()),
        ("a word", "no-such-campaign".to_string()),
        ("a single character", "x".to_string()),
        ("a colon-shaped id", "campaign:42".to_string()),
        ("the longest id the model takes", "a".repeat(256)),
        // The campaign another region holds: absent from this one.
        ("a campaign of another region", kept.clone()),
    ];

    for op in configuration_operations() {
        for (id_case, id) in &unknown {
            let case = format!("{} on {id_case}", op.operation);
            let region = if id_case == &"a campaign of another region" {
                away
            } else {
                home
            };
            let (status, body) = configure(&router, region, id, &op).await;
            assert_eq!(
                status, 404,
                "case {case:?}: expected HTTP 404, got {status} {body}"
            );
            assert!(
                error_code(&body).ends_with("ResourceNotFoundException"),
                "case {case:?}: expected ResourceNotFoundException, got {}",
                error_code(&body)
            );
            let expected = if op.names_the_id {
                campaign_id_not_found_message(id)
            } else {
                CAMPAIGN_NOT_FOUND_MESSAGE.to_string()
            };
            assert_eq!(
                body["message"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {:?}",
                body["message"]
            );
        }
    }

    // The refusals changed nothing: the campaign the home region does hold is exactly
    // as its create left it.
    let after = describe_campaign(&router, home, &kept, "the kept campaign").await;
    assert_eq!(
        after, before,
        "case \"the kept campaign\": the refusals must write nothing, got {after}"
    );
}

/// The instant a projected `lastModifiedTime` names, for comparing two of them.
///
/// Ordered by the instant, which string comparison is not: the member travels as an
/// RFC 3339 `date-time`, whose fractional part is absent when it is zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Stamp {
    secs: i64,
    subsec_nanos: u32,
}

impl Stamp {
    /// `text` as the instant it names, refusing anything that is not an RFC 3339
    /// `date-time` kept to the MILLISECOND — the precision this service stores a
    /// `date-time` at, so a stamp carrying a finer remainder would be one no other
    /// member of the record could be compared with.
    fn parse(text: &str, case: &str) -> Self {
        let instant = ::aws_smithy_types::DateTime::from_str(
            text,
            ::aws_smithy_types::date_time::Format::DateTime,
        )
        .unwrap_or_else(|error| {
            panic!("case {case:?}: expected an RFC 3339 instant, got {text:?} ({error})")
        });
        let subsec_nanos = instant.subsec_nanos();
        assert_eq!(
            subsec_nanos % 1_000_000,
            0,
            "case {case:?}: expected a stamp kept to the millisecond, got {text:?}"
        );
        Self {
            secs: instant.secs(),
            subsec_nanos,
        }
    }
}

/// The `lastModifiedTime` the summary of `id` carries in `ListCampaigns`, over as many
/// pages as the listing hands out.
async fn listed_stamp(router: &MultiServiceRouter, region: &str, id: &str, case: &str) -> String {
    let mut token = String::new();
    // Bounded, so a listing that kept handing out a cursor would be a failure here
    // rather than a test that never returns.
    for _ in 0..64 {
        let request = if token.is_empty() {
            json!({})
        } else {
            json!({"nextToken": token})
        };
        let (status, body) = call(router, region, "POST", "/v2/campaigns-summary", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListCampaigns expected 200, got {status} {body}"
        );
        let summary = body["campaignSummaryList"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: ListCampaigns returned no list: {body}"))
            .iter()
            .find(|summary| summary["id"].as_str() == Some(id))
            .cloned();
        if let Some(summary) = summary {
            return last_modified_time(&summary, case);
        }
        match body["nextToken"].as_str() {
            Some(next) => token = next.to_string(),
            None => panic!("case {case:?}: ListCampaigns never listed the campaign {id:?}"),
        }
    }
    panic!("case {case:?}: ListCampaigns kept paging past the campaign {id:?}");
}

/// The `lastModifiedTime` the campaign `id` carries in `DescribeCampaign`.
async fn described_stamp(router: &Harness, region: &str, id: &str, case: &str) -> Stamp {
    let described = last_modified_time(&describe_campaign(router, region, id, case).await, case);
    Stamp::parse(&described, case)
}

/// The one `lastModifiedTime` the campaign `id` reports: `DescribeCampaign` and
/// `ListCampaigns` project the same stored instant, so a case that reads one has read
/// the other.
async fn stamp_of(router: &Harness, region: &str, id: &str, case: &str) -> Stamp {
    let described = last_modified_time(&describe_campaign(router, region, id, case).await, case);
    let listed = listed_stamp(router, region, id, case).await;
    assert_eq!(
        described, listed,
        "case {case:?}: expected DescribeCampaign and ListCampaigns to project one stamp, \
         got {described:?} and {listed:?}"
    );
    Stamp::parse(&described, case)
}

/// The POST that puts a removed block back: the path suffix it arrives at, relative to
/// `/v2/campaigns/{id}`, and the body it carries.
type Restore = (&'static str, fn() -> Value);

/// Wait until the clock has moved PAST `stamp`'s millisecond, so a write made after this
/// returns would necessarily leave a later stamp than `stamp`.
///
/// The store keeps a `date-time` to the millisecond, so two writes inside one
/// millisecond leave the same instant — which is what would let a case about a write
/// that must leave the stamp alone pass without asserting anything. The wait is on that
/// CONDITION, looked at again until it holds under a deadline generous enough for a
/// loaded host, never on a span of the clock.
async fn wait_past(stamp: Stamp, case: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let now = ::aws_smithy_types::DateTime::from(SystemTime::now());
        let now = Stamp {
            secs: now.secs(),
            subsec_nanos: now.subsec_nanos() / 1_000_000 * 1_000_000,
        };
        if now > stamp {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the clock never moved past the stamp {stamp:?}"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// One operation that WRITES a campaign's definition or configuration.
///
/// `body` is given the attempt number, so every operation whose write is a write only
/// while the value CHANGES — the rename, and each configuration update, since a write of
/// the value the campaign already holds writes nothing at all — carries a new value each
/// time.
struct Writer {
    operation: &'static str,
    method: &'static str,
    suffix: &'static str,
    body: fn(usize) -> Value,
    /// The POST that puts back what this operation REMOVES, for the operations whose
    /// write is a removal: such a call writes only while the campaign still holds the
    /// block it takes out, so an attempt puts the block back before removing it again.
    restore: Option<Restore>,
}

/// A telephony-and-SMS channel-subtype config, in the minimal form each block's own
/// shape requires: `outboundMode` and `defaultOutboundConfig` on both,
/// `connectContactFlowId` on the telephony block, `connectSourcePhoneNumberArn` with
/// `wisdomTemplateArn` on the SMS one.
fn two_channel_config() -> Value {
    json!({
        "telephony": {
            "outboundMode": {"agentless": {}},
            "defaultOutboundConfig": {"connectContactFlowId": "flow-0001"}
        },
        "sms": {
            "outboundMode": {"agentless": {}},
            "defaultOutboundConfig": {
                "connectSourcePhoneNumberArn":
                    "arn:aws:connect:us-west-2:000000000000:phone-number/p-1",
                "wisdomTemplateArn": "arn:aws:wisdom:us-west-2:000000000000:template/t-1"
            }
        }
    })
}

/// A well-formed `communicationTimeConfig` carrying a telephony window:
/// `localTimeZoneConfig` is the shape's one `@required` member.
fn communication_time_config() -> Value {
    communication_time_config_closing_at(30)
}

/// [`communication_time_config`] whose telephony window closes `minute` minutes past
/// 17:00 — a value of its own per attempt, since restating the config the campaign
/// already holds writes nothing. `Iso8601Time`'s pattern is `^T\d{2}:\d{2}$`, so the
/// minute is taken modulo 60 and two-digit.
fn communication_time_config_closing_at(minute: usize) -> Value {
    let end_time = format!("T17:{:02}", minute % 60);
    json!({
        "localTimeZoneConfig": {"defaultTimeZone": "America/Chicago"},
        "telephony": {"openHours": {
            "dailyHours": {"WEDNESDAY": [{"startTime": "T08:30", "endTime": end_time}]}
        }}
    })
}

/// A well-formed `communicationLimitsOverride`: every member of `CommunicationLimit`
/// is `@required`.
fn communication_limits_override() -> Value {
    json!({"allChannelSubtypes": {
        "communicationLimitsList": [{"maxCountPerRecipient": 2, "frequency": 3, "unit": "DAY"}]
    }})
}

/// A well-formed `entryLimitsConfig`.
fn entry_limits_config() -> Value {
    json!({"entryLimitsConfig": {"maxEntryCount": 6, "minEntryInterval": "PT30M"}})
}

/// [`two_channel_config`] whose telephony block dials contact flow number `flow` — a
/// value of its own per attempt, since restating the config the campaign already holds
/// writes nothing.
fn two_channel_config_on_flow(flow: usize) -> Value {
    let mut config = two_channel_config();
    config["telephony"]["defaultOutboundConfig"]["connectContactFlowId"] =
        json!(format!("flow-{flow:04}"));
    config
}

/// Every operation that writes a campaign's definition or its configuration: the eight
/// the configuration rule above covers, the rename, and the two channel-subtype-config
/// operations, whose model declares no `InvalidCampaignStateException` and which are
/// therefore not in [`configuration_operations`].
///
/// The rows differ along what the rule generalises over: which member of the record the
/// call writes, whether the write is a replacement or a removal, and the method and
/// binding it arrives by.
fn campaign_writers() -> Vec<Writer> {
    vec![
        Writer {
            operation: "UpdateCampaignName",
            method: "POST",
            suffix: "/name",
            // A rename onto the name the campaign already carries writes nothing, so
            // each attempt asks for a name of its own — as every row below asks for a
            // configuration value of its own, for the same reason.
            body: |attempt| json!({"name": format!("stamp-renamed-{attempt}")}),
            restore: None,
        },
        Writer {
            operation: "UpdateCampaignSource",
            method: "POST",
            suffix: "/source",
            body: |attempt| {
                json!({"source": {
                    "customerProfilesSegmentArn":
                        format!("arn:aws:profile:us-west-2:000000000000:segment/stamped-{attempt}")
                }})
            },
            restore: None,
        },
        Writer {
            operation: "UpdateCampaignSchedule",
            method: "POST",
            // A window that is still open, so the campaign stays configurable for the
            // next attempt.
            suffix: "/schedule",
            body: |attempt| {
                json!({"schedule": {
                    "startTime": instant(60.0),
                    "endTime": instant(7_200.0 + attempt as f64)
                }})
            },
            restore: None,
        },
        Writer {
            operation: "UpdateCampaignFlowAssociation",
            method: "POST",
            suffix: "/flow",
            body: |attempt| {
                json!({"connectCampaignFlowArn":
                    format!("arn:aws:connect:us-west-2:000000000000:instance/i-1/flow/f-{attempt}")})
            },
            restore: None,
        },
        Writer {
            operation: "UpdateCampaignEntryLimits",
            method: "POST",
            suffix: "/entry-limits",
            body: |attempt| {
                json!({"entryLimitsConfig": {
                    "maxEntryCount": attempt + 1,
                    "minEntryInterval": "PT30M"
                }})
            },
            restore: None,
        },
        Writer {
            operation: "DeleteCampaignEntryLimits",
            method: "DELETE",
            suffix: "/entry-limits",
            body: |_| Value::Null,
            restore: Some(("/entry-limits", entry_limits_config)),
        },
        Writer {
            operation: "UpdateCampaignCommunicationLimits",
            method: "POST",
            suffix: "/communication-limits",
            body: |attempt| {
                json!({"communicationLimitsOverride": {"allChannelSubtypes": {
                    "communicationLimitsList": [
                        {"maxCountPerRecipient": attempt + 1, "frequency": 3, "unit": "DAY"}
                    ]
                }}})
            },
            restore: None,
        },
        Writer {
            operation: "DeleteCampaignCommunicationLimits",
            method: "DELETE",
            // The one value `CommunicationLimitsConfigType` declares.
            suffix: "/communication-limits?config=ALL_CHANNEL_SUBTYPES",
            body: |_| Value::Null,
            restore: Some(("/communication-limits", || {
                json!({"communicationLimitsOverride": communication_limits_override()})
            })),
        },
        Writer {
            operation: "UpdateCampaignCommunicationTime",
            method: "POST",
            suffix: "/communication-time",
            body: |attempt| {
                json!({"communicationTimeConfig": communication_time_config_closing_at(attempt)})
            },
            restore: None,
        },
        Writer {
            operation: "DeleteCampaignCommunicationTime",
            method: "DELETE",
            suffix: "/communication-time?config=TELEPHONY",
            body: |_| Value::Null,
            restore: Some(("/communication-time", || {
                json!({"communicationTimeConfig": communication_time_config()})
            })),
        },
        Writer {
            operation: "UpdateCampaignChannelSubtypeConfig",
            method: "POST",
            suffix: "/channel-subtype-config",
            body: |attempt| {
                json!({"channelSubtypeConfig": two_channel_config_on_flow(attempt)})
            },
            restore: None,
        },
        Writer {
            operation: "DeleteCampaignChannelSubtypeConfig",
            method: "DELETE",
            // The campaign keeps its telephony block, so this removal is not the one
            // that would leave it configured for no channel at all.
            suffix: "/channel-subtype-config?channelSubtype=SMS",
            body: |_| Value::Null,
            restore: Some(("/channel-subtype-config", || {
                json!({"channelSubtypeConfig": two_channel_config()})
            })),
        },
    ]
}

/// A campaign carrying [`created_configuration`] and both channel blocks, so every
/// writer in [`campaign_writers`] has something to write and something to remove.
async fn stamped_campaign(
    router: &Harness,
    region: &str,
    instance: &str,
    name: &str,
) -> String {
    let mut extra = created_configuration();
    extra["channelSubtypeConfig"] = two_channel_config();
    create_campaign_with(router, region, instance, name, extra).await
}

/// How many times a case repeats a writer's own call while waiting for the stamp it
/// leaves to move.
///
/// The store keeps a `date-time` to the millisecond, so two writes landing inside one
/// millisecond leave the same stamp: the case looks again rather than waiting out a
/// span of the clock, and the bound is on the number of attempts rather than on how
/// fast the host runs them.
const STAMP_ATTEMPTS: usize = 200;

/// Every operation that writes a campaign's definition or configuration moves the
/// campaign's `lastModifiedTime`, and no read of it does.
#[tokio::test]
async fn every_writer_of_a_campaign_moves_its_last_modified_stamp() {
    let region = "us-west-2";
    let instance = "configuration-stamp-writers";
    let router = router();

    for writer in campaign_writers() {
        let case = format!("{} on a configurable campaign", writer.operation);
        let id = stamped_campaign(
            &router,
            region,
            instance,
            &format!("stamp-{}", writer.operation),
        )
        .await;

        // The create stamped the record, and reading it does not move it: a second
        // read — through both projections, which agree — reports the same instant.
        let created = stamp_of(&router, region, &id, &case).await;
        let read_again = stamp_of(&router, region, &id, &case).await;
        assert_eq!(
            read_again, created,
            "case {case:?}: expected reading the campaign to leave the stamp at \
             {created:?}, got {read_again:?}"
        );

        let mut previous = created;
        let mut moved = None;
        for attempt in 0..STAMP_ATTEMPTS {
            if let Some((suffix, restore)) = writer.restore {
                let (status, body) = call(
                    &router,
                    region,
                    "POST",
                    &format!("/v2/campaigns/{id}{suffix}"),
                    &restore(),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: putting the block back expected 200, got {status} {body}"
                );
                // The restore is a write of its own, so the removal below has to move
                // the stamp past the one IT left.
                previous = described_stamp(&router, region, &id, &case).await;
            }
            // The store keeps a `date-time` to the millisecond, so the write below is
            // made only once the clock has moved past the stamp it has to move past
            // ([`wait_past`]) — a wait on that CONDITION, which is what keeps the rule
            // this case asserts decidable however fast the host runs these calls.
            wait_past(previous, &case).await;
            let (status, body) = call(
                &router,
                region,
                writer.method,
                &format!("/v2/campaigns/{id}{}", writer.suffix),
                &(writer.body)(attempt),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 on attempt {attempt}, got {status} {body}"
            );
            // One projection per attempt: both are read and compared before the loop
            // and once the stamp has moved, so an attempt that only waits for the
            // clock costs one read rather than a whole listing.
            let after = described_stamp(&router, region, &id, &case).await;
            assert!(
                after >= previous,
                "case {case:?}: a stamp never moves back, got {after:?} after {previous:?}"
            );
            if after > previous {
                moved = Some(after);
                break;
            }
            previous = after;
        }
        assert!(
            moved.is_some(),
            "case {case:?}: expected the write to move the stamp past {previous:?} \
             within {STAMP_ATTEMPTS} attempts, got {moved:?}"
        );
        // And the moved stamp is the one BOTH projections report, as the one before
        // the loop was.
        let listed = stamp_of(&router, region, &id, &case).await;
        assert_eq!(
            Some(listed),
            moved,
            "case {case:?}: expected both projections to report {moved:?}, got {listed:?}"
        );
    }
}

/// A call that changes no part of the campaign a reader projects leaves its
/// `lastModifiedTime` exactly where it was.
///
/// The rows span what the rule generalises over: a refused configuration change, a
/// removal with nothing left to remove, a rename onto the name the campaign already
/// carries, the reads and the lifecycle moves — the last writing the campaign's STATE,
/// which no member of `Campaign` or `CampaignSummary` projects. The tag calls that
/// write nothing are the rows of
/// [`a_tag_call_that_changes_nothing_leaves_the_last_modified_stamp`], which needs a
/// campaign already holding the tags such a call names.
#[tokio::test]
async fn a_call_that_writes_no_configuration_leaves_the_last_modified_stamp() {
    let region = "eu-west-1";
    let instance = "configuration-stamp-writes-nothing";
    let router = router();

    // A removal, repeated: the first call takes the block out and the second has
    // nothing left to take, so only the first stamps the record.
    for writer in campaign_writers() {
        let Some((restore_suffix, restore)) = writer.restore else {
            continue;
        };
        let case = format!("{} with nothing left to remove", writer.operation);
        let id = stamped_campaign(
            &router,
            region,
            instance,
            &format!("stamp-repeat-{}", writer.operation),
        )
        .await;
        let (status, body) = call(
            &router,
            region,
            "POST",
            &format!("/v2/campaigns/{id}{restore_suffix}"),
            &restore(),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: putting the block in expected 200, got {status} {body}"
        );
        let path = format!("/v2/campaigns/{id}{}", writer.suffix);
        let (status, body) = call(&router, region, writer.method, &path, &Value::Null).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the removal expected 200, got {status} {body}"
        );
        let removed = stamp_of(&router, region, &id, &case).await;
        // The same removal again: there is nothing left to take out, so it writes
        // nothing at all — the stamp included.
        let (status, body) = call(&router, region, writer.method, &path, &Value::Null).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a repeated removal expected 200, got {status} {body}"
        );
        let after = stamp_of(&router, region, &id, &case).await;
        assert_eq!(
            after, removed,
            "case {case:?}: expected the stamp to stay at {removed:?}, got {after:?}"
        );
    }

    // A configuration change the clock-derived state refuses: the campaign was started
    // inside a run window that has since closed, so it is `Completed`.
    for op in configuration_operations() {
        let case = format!("{} refused on a Completed campaign", op.operation);
        let id = configured_campaign(
            &router,
            region,
            instance,
            &format!("stamp-refused-{}", op.operation),
            Some((-7_200.0, -3_600.0)),
            &["start"],
            &case,
        )
        .await;
        let before = stamp_of(&router, region, &id, &case).await;
        let (status, body) = configure(&router, region, &id, &op).await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected HTTP 409, got {status} {body}"
        );
        let after = stamp_of(&router, region, &id, &case).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected the refusal to leave the stamp at {before:?}, \
             got {after:?}"
        );
    }

    // Everything else a caller can do to a campaign without changing its definition or
    // its configuration.
    let case = "the calls that write no configuration";
    let id = stamped_campaign(&router, region, instance, "stamp-untouched").await;
    let described = describe_campaign(&router, region, &id, case).await;
    let name = described["name"]
        .as_str()
        .expect("a campaign projects its name")
        .to_string();
    let arn = described["arn"]
        .as_str()
        .expect("a campaign projects its ARN")
        .to_string();
    let arn_path = tag_path(&arn);
    let before = stamp_of(&router, region, &id, case).await;

    // (what the call is, its method, its path, its body, the status it answers)
    let quiet: Vec<(&str, &str, String, Value, u16)> = vec![
        (
            "a rename onto the name it already carries",
            "POST",
            format!("/v2/campaigns/{id}/name"),
            json!({"name": name}),
            200,
        ),
        (
            "GetCampaignState",
            "GET",
            format!("/v2/campaigns/{id}/state"),
            Value::Null,
            200,
        ),
        (
            "ListTagsForResource",
            "GET",
            arn_path,
            Value::Null,
            200,
        ),
        (
            "StartCampaign",
            "POST",
            format!("/v2/campaigns/{id}/start"),
            Value::Null,
            200,
        ),
        (
            "PauseCampaign",
            "POST",
            format!("/v2/campaigns/{id}/pause"),
            Value::Null,
            200,
        ),
        (
            "ResumeCampaign",
            "POST",
            format!("/v2/campaigns/{id}/resume"),
            Value::Null,
            200,
        ),
        (
            "StopCampaign",
            "POST",
            format!("/v2/campaigns/{id}/stop"),
            Value::Null,
            200,
        ),
    ];

    for (what, method, path, body, expected_status) in &quiet {
        let (status, answer) = call(&router, region, method, path, body).await;
        assert_eq!(
            status, *expected_status,
            "case {case:?}: expected {what} to answer HTTP {expected_status}, \
             got {status} {answer}"
        );
        let after = stamp_of(&router, region, &id, case).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected {what} to leave the stamp at {before:?}, got {after:?}"
        );
    }
}

/// One configuration write a case REPLAYS: the request it arrives by, relative to
/// `/v2/campaigns/{id}`, the value the campaign comes to hold and then has restated to
/// it, a value that DIFFERS on the wire yet normalises to the stored one where the
/// member has such a value at all, and a DIFFERENT value for the same member, so the
/// case can show that a write of something new still moves the stamp.
struct Restatable {
    what: &'static str,
    suffix: &'static str,
    body: Value,
    normalising: Option<Value>,
    changed: Value,
}

/// A whole second well clear of any clock-owed transition, so no row of the table below
/// is about a campaign's state: the window it schedules opens in 2099.
const RESTATED_WINDOW_START: &str = "2099-01-01T00:00:00Z";

/// Every configuration value a request can restate to a campaign.
///
/// The rows span what the rule generalises over: which member of the record the write
/// carries, and the FORM of that value — a bare ARN, each arm of a union, a structure of
/// a number and a duration, a window of timestamps, a nested map of lists, a list of
/// limits, a structure holding no member at all, and a channel-subtype config naming one
/// channel beside one naming two. Every value is fixed text, so a row's `body` is the
/// same bytes however often it is sent.
fn restatable_configuration_writes() -> Vec<Restatable> {
    vec![
        Restatable {
            what: "the campaign flow association",
            suffix: "/flow",
            body: json!({"connectCampaignFlowArn":
                "arn:aws:connect:us-west-2:000000000000:instance/i-7/flow/f-7"}),
            normalising: None,
            changed: json!({"connectCampaignFlowArn":
                "arn:aws:connect:us-west-2:000000000000:instance/i-7/flow/f-8"}),
        },
        Restatable {
            what: "a source naming a customer-profiles segment",
            suffix: "/source",
            body: json!({"source": {"customerProfilesSegmentArn":
                "arn:aws:profile:us-west-2:000000000000:segment/restated"}}),
            normalising: None,
            changed: json!({"source": {"customerProfilesSegmentArn":
                "arn:aws:profile:us-west-2:000000000000:segment/restated-two"}}),
        },
        Restatable {
            what: "a source naming an event trigger",
            suffix: "/source",
            body: json!({"source": {"eventTrigger": {"customerProfilesDomainArn":
                "arn:aws:profile:us-west-2:000000000000:domains/d-1"}}}),
            normalising: None,
            // The same arm of the union with its optional domain left out, which is a
            // trigger naming no domain at all.
            changed: json!({"source": {"eventTrigger": {}}}),
        },
        Restatable {
            what: "a run window",
            suffix: "/schedule",
            body: json!({"schedule": {
                "startTime": RESTATED_WINDOW_START,
                "endTime": "2099-01-01T01:00:00.250Z"
            }}),
            // The record keeps a `date-time` to the millisecond, so a window carrying a
            // finer remainder names the instant the record already holds: a value that
            // differs on the wire and writes nothing at all.
            normalising: Some(json!({"schedule": {
                "startTime": RESTATED_WINDOW_START,
                "endTime": "2099-01-01T01:00:00.250999Z"
            }})),
            changed: json!({"schedule": {
                "startTime": RESTATED_WINDOW_START,
                "endTime": "2099-01-01T02:00:00.250Z"
            }}),
        },
        Restatable {
            what: "an entry-limits config",
            suffix: "/entry-limits",
            body: json!({"entryLimitsConfig": {"maxEntryCount": 6, "minEntryInterval": "PT30M"}}),
            normalising: None,
            changed: json!({"entryLimitsConfig": {"maxEntryCount": 7, "minEntryInterval": "P1D"}}),
        },
        Restatable {
            what: "a communication-time config",
            suffix: "/communication-time",
            body: json!({"communicationTimeConfig": communication_time_config_closing_at(30)}),
            normalising: None,
            changed: json!({"communicationTimeConfig": communication_time_config_closing_at(45)}),
        },
        Restatable {
            what: "a communication-limits override",
            suffix: "/communication-limits",
            body: json!({"communicationLimitsOverride": communication_limits_override()}),
            normalising: None,
            changed: json!({"communicationLimitsOverride": {"allChannelSubtypes": {
                "communicationLimitsList": [
                    {"maxCountPerRecipient": 5, "frequency": 7, "unit": "DAY"}
                ]
            }}}),
        },
        Restatable {
            // An override holding no member overrides nothing, so the record carries no
            // `communicationLimitsOverride` at all — and the campaign of this row holds
            // none to begin with, so this is the write of a value the record already
            // holds reached through the EMPTY structure rather than through the same
            // bytes.
            what: "a communication-limits override overriding nothing",
            suffix: "/communication-limits",
            body: json!({"communicationLimitsOverride": {}}),
            normalising: None,
            changed: json!({"communicationLimitsOverride": communication_limits_override()}),
        },
        Restatable {
            what: "a channel-subtype config naming one channel",
            suffix: "/channel-subtype-config",
            body: json!({"channelSubtypeConfig": {"telephony": {
                "outboundMode": {"agentless": {}},
                "defaultOutboundConfig": {"connectContactFlowId": "flow-0042"}
            }}}),
            normalising: None,
            changed: json!({"channelSubtypeConfig": {"telephony": {
                "outboundMode": {"agentless": {}},
                "defaultOutboundConfig": {"connectContactFlowId": "flow-0043"}
            }}}),
        },
        Restatable {
            what: "a channel-subtype config naming two channels",
            suffix: "/channel-subtype-config",
            body: json!({"channelSubtypeConfig": two_channel_config_on_flow(7)}),
            normalising: None,
            changed: json!({"channelSubtypeConfig": two_channel_config_on_flow(8)}),
        },
    ]
}

/// Restating the configuration value a campaign already holds writes NOTHING: the
/// campaign — its `lastModifiedTime` included — is left exactly as the write that first
/// stored that value left it, which is what makes these updates idempotent as the model
/// declares them. A write of a value the campaign does NOT hold still moves the stamp,
/// so the rule is about what the call changes rather than about which operation it is.
#[tokio::test]
async fn restating_a_configuration_value_leaves_the_last_modified_stamp() {
    let region = "ap-south-1";
    let instance = "configuration-stamp-restated";
    let router = router();

    for (index, row) in restatable_configuration_writes().into_iter().enumerate() {
        let case = format!("restating {}", row.what);
        let id = create_campaign_with(
            &router,
            region,
            instance,
            &format!("stamp-restated-{index}"),
            json!({}),
        )
        .await;
        let path = format!("/v2/campaigns/{id}{}", row.suffix);

        // The value the campaign comes to hold, written once.
        let (status, answer) = call(&router, region, "POST", &path, &row.body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first write expected HTTP 200, got {status} {answer}"
        );
        let stored = describe_campaign(&router, region, &id, &case).await;
        let stamp = stamp_of(&router, region, &id, &case).await;

        // The store keeps the stamp to the millisecond, so the replays below wait for
        // that millisecond to tick FIRST: from here on, a call that stamped the record
        // would necessarily leave an instant later than `stamp`, and the assertions are
        // about what the write did rather than about how fast the host ran it.
        wait_past(stamp, &case).await;

        // The same value again, twice over, and then a value that differs on the wire
        // yet names what the record already holds: each is a write of the value already
        // held, so each leaves the whole campaign — and the stamp beside it — exactly as
        // the first write left it, however often it arrives.
        let mut replays = vec![&row.body, &row.body];
        replays.extend(row.normalising.as_ref());
        for (replay, value) in replays.into_iter().enumerate() {
            let (status, answer) = call(&router, region, "POST", &path, value).await;
            assert_eq!(
                status, 200,
                "case {case:?}: replay {replay} expected HTTP 200, got {status} {answer}"
            );
            let after_stamp = stamp_of(&router, region, &id, &case).await;
            assert_eq!(
                after_stamp, stamp,
                "case {case:?}: expected replay {replay} to leave the stamp at {stamp:?}, \
                 got {after_stamp:?}"
            );
            let after = describe_campaign(&router, region, &id, &case).await;
            assert_eq!(
                after, stored,
                "case {case:?}: expected replay {replay} to leave the campaign at {stored}, \
                 got {after}"
            );
        }

        // ...and the same operation still moves the stamp when what it writes is NEW.
        // The millisecond has already ticked past `stamp`, so one such write is enough:
        // the stamp it leaves must name a later instant.
        let (status, answer) = call(&router, region, "POST", &path, &row.changed).await;
        assert_eq!(
            status, 200,
            "case {case:?}: writing a new value expected HTTP 200, got {status} {answer}"
        );
        let moved = stamp_of(&router, region, &id, &case).await;
        assert!(
            moved > stamp,
            "case {case:?}: expected a write of a value the campaign does not hold to move \
             the stamp past {stamp:?}, got {moved:?}"
        );
    }
}

/// The tags a campaign of the tag cases is created holding, so a case has a key to
/// overwrite, a key to remove and a map to ask for again unchanged.
fn created_tags() -> Value {
    json!({"owner": "campaigns", "env": "test", "tier": "gold"})
}

/// One call on `/v2/tags/{arn}`: the method it arrives by, the query string it carries
/// (`UntagResource` binds its keys there) and the body it sends.
struct TagCall {
    method: &'static str,
    query: &'static str,
    body: Value,
}

impl TagCall {
    /// `TagResource` merging `tags` into the resource's map.
    fn merge(tags: Value) -> Self {
        Self {
            method: "POST",
            query: "",
            body: json!({"tags": tags}),
        }
    }

    /// `UntagResource` removing the keys `query` names, as `?tagKeys=…` repeated once
    /// per key.
    fn remove(query: &'static str) -> Self {
        Self {
            method: "DELETE",
            query,
            body: Value::Null,
        }
    }

    /// `ListTagsForResource`, the read of the same map.
    fn read() -> Self {
        Self {
            method: "GET",
            query: "",
            body: Value::Null,
        }
    }
}

/// One tag write, as the pair of calls a case repeats: `prepare` puts the campaign's map
/// back into the state the write needs (a key the write adds taken out again, a value it
/// overwrites put back), and `write` is the call under test, given the attempt number so
/// a write that is a write only while the VALUE changes can carry a new one each time.
struct TagWriter {
    case: &'static str,
    prepare: fn() -> Vec<TagCall>,
    write: fn(usize) -> TagCall,
}

/// Every form a tag write takes that leaves the map different from the one it found.
///
/// The rows differ along what the rule generalises over: which operation the write
/// arrives through and by which method, whether the map gains a key, loses one or keeps
/// a key under a new value, how many keys one call carries, and whether every key it
/// names is one the campaign holds.
fn tag_writers() -> Vec<TagWriter> {
    vec![
        TagWriter {
            case: "TagResource adding a key the campaign does not hold",
            prepare: || vec![TagCall::remove("?tagKeys=added")],
            write: |_| TagCall::merge(json!({"added": "yes"})),
        },
        TagWriter {
            case: "TagResource adding several keys in one call",
            prepare: || vec![TagCall::remove("?tagKeys=first&tagKeys=second")],
            write: |_| TagCall::merge(json!({"first": "1", "second": "2"})),
        },
        TagWriter {
            case: "TagResource overwriting the value of a key the campaign holds",
            // Back to the value the create gave it, so the write below changes the value
            // whatever the attempt before it left.
            prepare: || vec![TagCall::merge(json!({"owner": "campaigns"}))],
            write: |attempt| TagCall::merge(json!({"owner": format!("owner-{attempt}")})),
        },
        TagWriter {
            case: "UntagResource removing a key the campaign holds",
            prepare: || vec![TagCall::merge(json!({"tier": "gold"}))],
            write: |_| TagCall::remove("?tagKeys=tier"),
        },
        TagWriter {
            case: "UntagResource naming several keys, one of which the campaign holds",
            prepare: || vec![TagCall::merge(json!({"env": "test"}))],
            write: |_| TagCall::remove("?tagKeys=env&tagKeys=never-held"),
        },
    ]
}

/// Drive one [`TagCall`] against `arn`.
async fn tag_request(
    router: &Harness,
    region: &str,
    arn: &str,
    request: &TagCall,
) -> (u16, Value) {
    let path = format!("{}{}", tag_path(arn), request.query);
    call(router, region, request.method, &path, &request.body).await
}

/// A campaign carrying [`created_configuration`] and [`created_tags`], with the ARN the
/// tagging operations address it by.
async fn tagged_campaign(
    router: &Harness,
    region: &str,
    instance: &str,
    name: &str,
    case: &str,
) -> (String, String) {
    let mut extra = created_configuration();
    extra["tags"] = created_tags();
    let id = create_campaign_with(router, region, instance, name, extra).await;
    let arn = describe_campaign(router, region, &id, case).await["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the campaign to project its ARN"))
        .to_string();
    (id, arn)
}

/// A tag write that leaves the campaign's tag map different from the one it found moves
/// the campaign's `lastModifiedTime`.
///
/// `tags` is a member of the `Campaign` shape, projected beside `lastModifiedTime` out of
/// the one record, so a tag a reader comes to see — or stops seeing — is a modification
/// to the campaign, and the stamp is the instant of the most recent one.
#[tokio::test]
async fn every_tag_write_moves_the_last_modified_stamp() {
    let region = "us-west-2";
    let instance = "configuration-stamp-tag-writers";
    let router = router();

    for (index, writer) in tag_writers().into_iter().enumerate() {
        let case = writer.case;
        let (id, arn) = tagged_campaign(
            &router,
            region,
            instance,
            &format!("tag-stamp-{index}"),
            case,
        )
        .await;

        // The create stamped the record, and reading the map does not move it: the read
        // of the tags and both projections of the stamp report the same instant twice.
        let created = stamp_of(&router, region, &id, case).await;
        let (status, listed) = tag_request(&router, region, &arn, &TagCall::read()).await;
        assert_eq!(
            (status, listed["tags"].clone()),
            (200, created_tags()),
            "case {case:?}: expected the tag map the create gave, got {status} {listed}"
        );
        let read_again = stamp_of(&router, region, &id, case).await;
        assert_eq!(
            read_again, created,
            "case {case:?}: expected reading the campaign to leave the stamp at \
             {created:?}, got {read_again:?}"
        );

        let mut previous = created;
        let mut moved = None;
        for attempt in 0..STAMP_ATTEMPTS {
            for step in (writer.prepare)() {
                let (status, body) = tag_request(&router, region, &arn, &step).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: putting the map back expected 200, got {status} {body}"
                );
            }
            // The prepare is a write of its own whenever it changed the map, so the
            // write below has to move the stamp past the one IT left — and is made only
            // once the clock has moved past that stamp ([`wait_past`]), because the store
            // keeps a `date-time` to the millisecond.
            previous = described_stamp(&router, region, &id, case).await;
            wait_past(previous, case).await;
            let step = (writer.write)(attempt);
            let (status, body) = tag_request(&router, region, &arn, &step).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 on attempt {attempt}, got {status} {body}"
            );
            // One projection per attempt, as the configuration writers above: the store
            // keeps a `date-time` to the millisecond, so an attempt landing inside one
            // millisecond of the prepare looks again rather than waiting out the clock.
            let after = described_stamp(&router, region, &id, case).await;
            assert!(
                after >= previous,
                "case {case:?}: a stamp never moves back, got {after:?} after {previous:?}"
            );
            if after > previous {
                moved = Some(after);
                break;
            }
        }
        assert!(
            moved.is_some(),
            "case {case:?}: expected the tag write to move the stamp past {previous:?} \
             within {STAMP_ATTEMPTS} attempts, got {moved:?}"
        );
        // And the moved stamp is the one BOTH projections report, as the one before the
        // loop was.
        let listed = stamp_of(&router, region, &id, case).await;
        assert_eq!(
            Some(listed),
            moved,
            "case {case:?}: expected both projections to report {moved:?}, got {listed:?}"
        );
    }
}

/// A tag call that leaves the campaign's tag map exactly as it found it changes nothing
/// a reader projects, so it leaves the `lastModifiedTime` where it was.
///
/// The rows span the forms such a call takes: the read, a merge of a tag the campaign
/// already holds, a merge of its whole map, a removal naming keys it holds none of, and
/// a merge refused outright — the stamp moves with the write, not with the call.
#[tokio::test]
async fn a_tag_call_that_changes_nothing_leaves_the_last_modified_stamp() {
    let region = "eu-west-1";
    let instance = "configuration-stamp-quiet-tags";
    let router = router();
    let case = "the tag calls that write nothing";
    let (id, arn) = tagged_campaign(&router, region, instance, "tag-stamp-quiet", case).await;
    let before = stamp_of(&router, region, &id, case).await;

    // A key one character past the bound the key shape sets, so the merge is refused
    // before anything is written. Source: `TagKey`'s `@length` 1..128, which this
    // crate's `TAG_KEY_MAX_LENGTH` is.
    let mut refused = serde_json::Map::new();
    refused.insert(
        "k".repeat(TAG_KEY_MAX_LENGTH + 1),
        Value::String("value".to_string()),
    );

    // (what the call is, the call, the status it answers)
    let quiet: Vec<(&str, TagCall, u16)> = vec![
        ("ListTagsForResource", TagCall::read(), 200),
        (
            "TagResource carrying a tag the campaign already holds",
            TagCall::merge(json!({"owner": "campaigns"})),
            200,
        ),
        (
            "TagResource carrying every tag the campaign already holds",
            TagCall::merge(created_tags()),
            200,
        ),
        (
            "UntagResource naming a key the campaign does not hold",
            TagCall::remove("?tagKeys=never-held"),
            200,
        ),
        (
            "UntagResource naming several keys the campaign holds none of",
            TagCall::remove("?tagKeys=never-held&tagKeys=nor-this"),
            200,
        ),
        (
            "TagResource refused for a key past the bound the key shape sets",
            TagCall::merge(Value::Object(refused)),
            400,
        ),
    ];

    for (what, request, expected_status) in &quiet {
        let (status, answer) = tag_request(&router, region, &arn, request).await;
        assert_eq!(
            status, *expected_status,
            "case {case:?}: expected {what} to answer HTTP {expected_status}, \
             got {status} {answer}"
        );
        let after = stamp_of(&router, region, &id, case).await;
        assert_eq!(
            after, before,
            "case {case:?}: expected {what} to leave the stamp at {before:?}, got {after:?}"
        );
    }

    // And those calls left the map itself as the create gave it, so the stamp stayed
    // because nothing changed rather than because the map stopped being projected.
    let (status, listed) = tag_request(&router, region, &arn, &TagCall::read()).await;
    assert_eq!(
        (status, listed["tags"].clone()),
        (200, created_tags()),
        "case {case:?}: expected the tag map the create gave, got {status} {listed}"
    );
}
